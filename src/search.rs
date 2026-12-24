use crate::{
    error::{self, SearchError},
    input::{CaseMode, Query, SearchMode},
};
use grep_matcher::LineTerminator;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{
    BinaryDetection, LineIter, MmapChoice, Searcher, SearcherBuilder, Sink, SinkContext,
    SinkFinish, SinkMatch,
};
use std::io::{self, Read, Write};

pub(crate) const REGEX_PROGRAM_BYTES: usize = 4 * 1024 * 1024;
const DFA_CACHE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const REGEX_NEST_LIMIT: u32 = 64;
/// The most one line, the lines kept for context, or a `-U` input may take. Past 15552 KiB the
/// searcher's line buffer grows once more, to about 31 MiB, and a large pattern then runs out of the
/// host's default 64 MiB of memory. The README, SECURITY.md and both refusals name this number.
const SEARCH_LIMIT_BYTES: usize = 15 * 1024 * 1024;
/// The size the searcher's line buffer starts at.
const KEPT_BYTES: usize = 64 * 1024;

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
            .search_reader(&self.matcher, reader, &mut sink)?;
        Ok(sink.matched)
    }
}

/// Piped text. The searcher rescans the lines it keeps for `-B` after every read, so once those
/// outgrow [`KEPT_BYTES`], a pipe's small reads would spend the host's fuel on them, and a read waits
/// to fill the buffer. Any other read returns what has arrived, so a match prints while the writer is
/// still open.
struct Piped<R> {
    reader: R,
    before: usize,
    /// Bytes in the last whole run of `before` lines, and in the run being read: together, at least
    /// the lines kept.
    previous: usize,
    current: usize,
    /// Lines in the run being read.
    lines: usize,
}

impl<R> Piped<R> {
    fn keep(&mut self, bytes: &[u8]) {
        for line in LineIter::new(b'\n', bytes) {
            self.current += line.len();
            self.lines += usize::from(line.ends_with(b"\n"));
            if self.lines == self.before {
                self.previous = std::mem::take(&mut self.current);
                self.lines = 0;
            }
        }
    }
}

impl<R: Read> Read for Piped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.before == 0 {
            return self.reader.read(buf);
        }
        let mut filled = 0;
        loop {
            let n = self.reader.read(&mut buf[filled..])?;
            self.keep(&buf[filled..filled + n]);
            filled += n;
            if n == 0 || filled == buf.len() || self.previous + self.current <= KEPT_BYTES {
                return Ok(filled);
            }
        }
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
    let mut engine = Engine::new(query, out)?;
    let piped = Piped {
        reader,
        before: engine.searcher.before_context(),
        previous: 0,
        current: 0,
        lines: 0,
    };
    engine
        .search("<stdin>", false, BinaryDetection::none(), piped)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::SearchInput;
    use std::collections::VecDeque;

    /// A pipe whose writer stays open: a read past what has arrived would wait for ever.
    struct Open(VecDeque<Vec<u8>>);

    impl Read for Open {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(chunk) = self.0.front_mut() else {
                return Err(io::Error::other("waited for the writer"));
            };
            let n = buf.len().min(chunk.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            chunk.drain(..n);
            if chunk.is_empty() {
                self.0.pop_front();
            }
            Ok(n)
        }
    }

    /// What prints before `rg` waits for the writer, and whether it finished without waiting.
    fn early(input: serde_json::Value, chunks: &[&[u8]]) -> (String, bool) {
        let input: SearchInput = serde_json::from_value(input).expect("valid input");
        let query = input.query().expect("valid query");
        let mut out = Vec::new();
        let pipe = Open(chunks.iter().map(|chunk| chunk.to_vec()).collect());
        let finished = run(&query, pipe, &mut out).is_ok();
        (String::from_utf8(out).expect("text"), finished)
    }

    #[test]
    fn a_match_prints_while_the_writer_is_still_open() {
        use serde_json::json;
        let text: &[&[u8]] = &[b"one\n", b"needle\nother\n"];
        for (input, printed, finished) in [
            (json!({"pattern":"needle"}), "needle\n", false),
            (
                json!({"pattern":"needle","max_results":1}),
                "needle\n",
                true,
            ),
            (
                json!({"pattern":"needle","files_with_matches":true}),
                "<stdin>\n",
                true,
            ),
            (
                json!({"pattern":"needle","max_results":1,"context":{"before":0,"after":1}}),
                "needle\nother\n",
                true,
            ),
            (
                json!({"pattern":"needle","context":{"before":200,"after":200}}),
                "one\nneedle\nother\n",
                false,
            ),
        ] {
            let shown = input.to_string();
            assert_eq!(
                early(input, text),
                (printed.to_owned(), finished),
                "{shown}"
            );
        }
    }

    #[test]
    fn long_lines_already_passed_do_not_hold_a_match_back() {
        let long = [vec![b'x'; KEPT_BYTES * 2], b"\n".to_vec()].concat();
        let input = serde_json::json!({"pattern":"needle","context":{"before":1,"after":0}});
        let (printed, _) = early(input, &[&long, b"a\n", b"b\n", b"needle\n"]);
        assert_eq!(printed, "b\nneedle\n");
    }
}
