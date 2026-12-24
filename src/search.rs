use crate::{
    error::{self, SearchError},
    input::{CaseMode, Query, SearchMode},
};
use grep_matcher::LineTerminator;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{
    BinaryDetection, MmapChoice, Searcher, SearcherBuilder, Sink, SinkContext, SinkFinish,
    SinkMatch,
};
use std::io::{self, Read, Write};

const REGEX_PROGRAM_BYTES: usize = 4 * 1024 * 1024;
const DFA_CACHE_BYTES: usize = 2 * 1024 * 1024;
const REGEX_NEST_LIMIT: u32 = 64;
/// The most one line, the lines kept for context, or a `-U` input may take. Past 15552 KiB the
/// searcher's line buffer grows once more, to about 31 MiB, and a large pattern then runs out of the
/// host's default 64 MiB of memory. The README and both refusals name this number.
const SEARCH_LIMIT_BYTES: usize = 15 * 1024 * 1024;

pub(crate) struct Engine<W> {
    matcher: RegexMatcher,
    searcher: Searcher,
    printer: Printer<W>,
}

struct Printer<W> {
    out: W,
    files_with_matches: bool,
    separate_files: bool,
    printed: bool,
}

impl<W: Write> Engine<W> {
    pub(crate) fn new(query: &Query<'_>, out: W) -> Result<Self, SearchError> {
        Ok(Self {
            matcher: build_matcher(query)?,
            searcher: build_searcher(query),
            printer: Printer {
                out,
                files_with_matches: query.files_with_matches,
                separate_files: !query.files_with_matches
                    && (query.context.before > 0 || query.context.after > 0),
                printed: false,
            },
        })
    }

    pub(crate) fn search<R: Read>(
        &mut self,
        name: &str,
        prefix: bool,
        binary: BinaryDetection,
        reader: R,
    ) -> io::Result<bool> {
        self.searcher.set_binary_detection(binary);
        let mut sink = FileSink {
            printer: &mut self.printer,
            name,
            prefix,
            matched: false,
            binary: false,
            started: false,
        };
        self.searcher
            .search_reader(&self.matcher, Full(reader), &mut sink)?;
        Ok(sink.matched)
    }
}

/// Fills the buffer on every read. The searcher rescans the lines kept for `-B` after each read, so
/// a pipe's small reads would spend the host's fuel on them.
struct Full<R>(R);

impl<R: Read> Read for Full<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            match self.0.read(&mut buf[filled..])? {
                0 => break,
                n => filled += n,
            }
        }
        Ok(filled)
    }
}

struct FileSink<'a, W> {
    printer: &'a mut Printer<W>,
    name: &'a str,
    prefix: bool,
    matched: bool,
    binary: bool,
    started: bool,
}

impl<W: Write> FileSink<'_, W> {
    fn line(&mut self, separator: u8, number: Option<u64>, bytes: &[u8]) -> io::Result<()> {
        let printer = &mut *self.printer;
        if printer.separate_files && printer.printed && !self.started {
            printer.out.write_all(b"--\n")?;
        }
        self.started = true;
        printer.printed = true;
        let out = &mut printer.out;
        if self.prefix {
            out.write_all(self.name.as_bytes())?;
            out.write_all(&[separator])?;
        }
        if let Some(number) = number {
            write!(out, "{number}")?;
            out.write_all(&[separator])?;
        }
        out.write_all(bytes)?;
        if !bytes.ends_with(b"\n") {
            out.write_all(b"\n")?;
        }
        Ok(())
    }
}

impl<W: Write> Sink for FileSink<'_, W> {
    type Error = io::Error;
    fn matched(&mut self, _: &Searcher, mat: &SinkMatch<'_>) -> io::Result<bool> {
        self.matched = true;
        if self.printer.files_with_matches {
            self.printer.out.write_all(self.name.as_bytes())?;
            self.printer.out.write_all(b"\n")?;
            return Ok(false);
        }
        if self.binary {
            return Ok(false);
        }
        let first = mat.line_number();
        for (index, line) in (0..).zip(mat.lines()) {
            self.line(b':', first.map(|number| number + index), line)?;
        }
        Ok(true)
    }
    fn context(&mut self, _: &Searcher, context: &SinkContext<'_>) -> io::Result<bool> {
        if self.binary {
            return Ok(false);
        }
        self.line(b'-', context.line_number(), context.bytes())?;
        Ok(true)
    }
    fn context_break(&mut self, _: &Searcher) -> io::Result<bool> {
        self.printer.out.write_all(b"--\n")?;
        Ok(true)
    }
    fn binary_data(&mut self, _: &Searcher, _: u64) -> io::Result<bool> {
        self.binary = true;
        Ok(true)
    }
    fn finish(&mut self, searcher: &Searcher, finish: &SinkFinish) -> io::Result<()> {
        let Some(offset) = finish.binary_byte_offset() else {
            return Ok(());
        };
        if !self.matched || self.printer.files_with_matches {
            return Ok(());
        }
        let out = &mut self.printer.out;
        if self.prefix {
            out.write_all(self.name.as_bytes())?;
            out.write_all(b": ")?;
        }
        let what = if searcher.binary_detection().quit_byte().is_some() {
            "WARNING: stopped searching binary file after match"
        } else {
            "binary file matches"
        };
        writeln!(out, "{what} (found \"\\0\" byte around offset {offset})")?;
        self.printer.printed = true;
        Ok(())
    }
}

pub(crate) fn run<R: Read, W: Write>(
    query: &Query<'_>,
    reader: R,
    out: &mut W,
) -> Result<bool, SearchError> {
    Engine::new(query, out)?
        .search("<stdin>", false, BinaryDetection::none(), reader)
        .map_err(|_| error::search_failed())
}

fn build_matcher(query: &Query<'_>) -> Result<RegexMatcher, SearchError> {
    let mut builder = RegexMatcherBuilder::new();
    builder
        .case_insensitive(query.case == CaseMode::Insensitive)
        .case_smart(query.case == CaseMode::Smart)
        .multi_line(true)
        .dot_matches_new_line(false)
        .unicode(true)
        .octal(false)
        .crlf(false)
        .word(query.word)
        .fixed_strings(query.mode == SearchMode::Fixed)
        .whole_line(query.line)
        .line_terminator(if query.multiline { None } else { Some(b'\n') })
        .size_limit(REGEX_PROGRAM_BYTES)
        .dfa_size_limit(DFA_CACHE_BYTES)
        .nest_limit(REGEX_NEST_LIMIT);
    builder
        .build(query.pattern)
        .map_err(|_| error::invalid_pattern())
}
fn build_searcher(query: &Query<'_>) -> Searcher {
    let (context, max_matches) = if query.files_with_matches {
        (Default::default(), Some(1))
    } else {
        (query.context, query.max_results.map(|max| max as u64))
    };
    SearcherBuilder::new()
        .line_terminator(LineTerminator::byte(b'\n'))
        .multi_line(query.multiline)
        .invert_match(query.invert)
        .before_context(context.before)
        .after_context(context.after)
        .passthru(false)
        .line_number(query.line_number)
        .max_matches(max_matches)
        .heap_limit(Some(SEARCH_LIMIT_BYTES))
        .memory_map(MmapChoice::never())
        .binary_detection(BinaryDetection::none())
        .encoding(None)
        .bom_sniffing(false)
        .build()
}
