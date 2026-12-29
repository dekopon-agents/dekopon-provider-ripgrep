use dekopon_provider_sdk::provider::{NativeStdio, invoke_native};
use dekopon_ripgrep_provider::RipgrepProvider;
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex, MutexGuard},
};

struct Chunks {
    bytes: Vec<u8>,
    at: usize,
}
impl Read for Chunks {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at == self.bytes.len() {
            return Ok(0);
        }
        let n = buf.len().min(3).min(self.bytes.len() - self.at);
        buf[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}
#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Capture {
    fn bytes(&self) -> io::Result<MutexGuard<'_, Vec<u8>>> {
        self.0
            .lock()
            .map_err(|error| io::Error::other(format!("stdout capture: {error}")))
    }
}
impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes()?.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn chunked_reader_preserves_line_order_without_a_value_result() {
    let capture = Capture(Arc::new(Mutex::new(Vec::new())));
    let mut bytes = b"noise\n".repeat(25_000);
    bytes.extend_from_slice(b"needle 1\nnoise\nneedle 2\n");
    let exit = invoke_native::<RipgrepProvider>(
        "ripgrep.search",
        &json!({"pattern":"needle"}).to_string(),
        NativeStdio {
            stdin: Some(Box::new(Chunks { bytes, at: 0 })),
            stdout: Box::new(capture.clone()),
        },
    );
    assert_eq!(exit.status, 0);
    assert_eq!(*capture.0.lock().unwrap(), b"needle 1\nneedle 2\n");
}

#[test]
fn an_empty_reader_is_a_miss_and_no_reader_is_a_usage_error() {
    for (stdin, status) in [(Some(Box::new(io::empty()) as Box<dyn Read>), 1), (None, 2)] {
        let exit = invoke_native::<RipgrepProvider>(
            "ripgrep.search",
            &json!({"pattern":"needle"}).to_string(),
            NativeStdio {
                stdin,
                stdout: Box::new(io::sink()),
            },
        );
        assert_eq!(exit.status, status);
    }
}

#[test]
fn no_match_is_a_guest_exit_one() {
    let exit = invoke_native::<RipgrepProvider>(
        "ripgrep.search",
        &json!({"pattern":"needle"}).to_string(),
        NativeStdio {
            stdin: Some(Box::new(&b"miss\n"[..])),
            stdout: Box::new(io::sink()),
        },
    );
    assert_eq!(exit.status, 1);
}

#[test]
fn head_closing_after_five_lines_exits_141_upstream() {
    struct Head {
        lines: usize,
        captured: Vec<u8>,
    }
    impl Write for Head {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.lines == 5 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.lines += bytes.iter().filter(|&&b| b == b'\n').count();
            self.captured.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let exit = invoke_native::<RipgrepProvider>(
        "ripgrep.search",
        &json!({"pattern":"needle"}).to_string(),
        NativeStdio {
            stdin: Some(Box::new(Chunks {
                bytes: b"needle\n".repeat(100),
                at: 0,
            })),
            stdout: Box::new(Head {
                lines: 0,
                captured: Vec::new(),
            }),
        },
    );
    assert_eq!(exit.status, 141);
    assert!(exit.stderr.is_empty());
}

#[test]
fn maximum_selected_lines_keeps_trailing_context_but_not_a_second_match() {
    let capture = Capture(Arc::new(Mutex::new(Vec::new())));
    let exit = invoke_native::<RipgrepProvider>(
        "ripgrep.search",
        &json!({"pattern":"needle","max_results":1,"context":{"before":1,"after":1}}).to_string(),
        NativeStdio {
            stdin: Some(Box::new(
                &b"before\nneedle one\nafter\ngap\nneedle two\n"[..],
            )),
            stdout: Box::new(capture.clone()),
        },
    );
    assert_eq!(exit.status, 0);
    assert_eq!(*capture.0.lock().unwrap(), b"before\nneedle one\nafter\n");
}

fn search(input: Value, stdin: &'static [u8]) -> io::Result<(u8, Vec<u8>)> {
    let capture = Capture(Arc::new(Mutex::new(Vec::new())));
    let exit = invoke_native::<RipgrepProvider>(
        "ripgrep.search",
        &input.to_string(),
        NativeStdio {
            stdin: Some(Box::new(stdin)),
            stdout: Box::new(capture.clone()),
        },
    );
    let out = capture.bytes()?.clone();
    Ok((exit.status, out))
}

#[test]
fn context_groups_are_separated_by_a_dash_dash_line() -> io::Result<()> {
    let (_, out) = search(
        json!({"pattern":"needle","context":{"before":1,"after":1}}),
        b"a\nneedle 1\nb\nc\nd\ne\nneedle 2\nf\n",
    )?;
    assert_eq!(out, b"a\nneedle 1\nb\n--\ne\nneedle 2\nf\n");
    let (_, out) = search(
        json!({"pattern":"needle","context":{"before":0,"after":0}}),
        b"needle\nx\nneedle\n",
    )?;
    assert_eq!(out, b"needle\nneedle\n");
    let (_, out) = search(
        json!({"pattern":"foo\\nbar","multiline":true,"context":{"before":1,"after":1}}),
        b"x\nfoo\nbar\ny\nz\nw\nfoo\nbar\nq\n",
    )?;
    assert_eq!(out, b"x\nfoo\nbar\ny\n--\nw\nfoo\nbar\nq\n");
    Ok(())
}

#[test]
fn a_match_inside_the_last_trailing_context_still_prints_with_it() -> io::Result<()> {
    let (status, out) = search(
        json!({"pattern":"needle","max_results":1,"context":{"before":0,"after":2}}),
        b"needle one\nneedle two\nafter\nlater\n",
    )?;
    assert_eq!(status, 0);
    assert_eq!(out, b"needle one\nneedle two\nafter\n");
    Ok(())
}

#[test]
fn multiline_limit_counts_matches_as_native_rg_does() -> io::Result<()> {
    for (max_results, stdin, expected) in [
        (2, &b"x x\ngap\nx\n"[..], &b"x x\n"[..]),
        (1, b"a\ny\nz\nx\nx\nb\n", b"y\nz\n"),
        (2, b"a\ny\nz\nx\nx\nb\n", b"y\nz\nx\n"),
    ] {
        let (status, out) = search(
            json!({"pattern":"x|y\\nz","multiline":true,"max_results":max_results}),
            stdin,
        )?;
        assert_eq!(status, 0);
        assert_eq!(out, expected, "-U -m {max_results}");
    }
    Ok(())
}

#[test]
fn multiline_limit_keeps_the_whole_trailing_context() -> io::Result<()> {
    for (input, stdin, expected) in [
        (
            json!({"pattern":"needle","multiline":true,"max_results":1,"context":{"before":0,"after":2}}),
            &b"needle one\nneedle two\nafter\nlater\n"[..],
            &b"needle one\nneedle two\nafter\n"[..],
        ),
        (
            json!({"pattern":"needle|x\\ny","multiline":true,"max_results":1,"context":{"before":1,"after":3}}),
            b"needle one\nafter\nneedle two\nlater\nmore\nneedle three\n",
            b"needle one\nafter\nneedle two\nlater\n",
        ),
        (
            json!({"pattern":"needle|a\\nb","multiline":true,"max_results":1,"context":{"before":0,"after":2}}),
            b"needle\nx\na\nb\nc\n",
            b"needle\nx\na\n",
        ),
    ] {
        let (status, out) = search(input, stdin)?;
        assert_eq!(status, 0);
        assert_eq!(out, expected);
    }
    Ok(())
}

#[test]
fn files_with_matches_under_invert_prints_stdin_once() -> io::Result<()> {
    let (status, out) = search(
        json!({"pattern":"needle","invert":true,"files_with_matches":true}),
        b"{\nfoo\nneedle\nbar\n",
    )?;
    assert_eq!((status, out.as_slice()), (0, &b"<stdin>\n"[..]));
    Ok(())
}
