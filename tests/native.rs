use dekopon_provider_sdk_testkit::{Native, NativeOutput};
use dekopon_ripgrep_provider::RipgrepProvider;
use serde_json::{Value, json};

fn run(input: Value, bytes: &[u8]) -> NativeOutput {
    Native::<RipgrepProvider>::new()
        .stdin(bytes.to_vec())
        .call("ripgrep.search", &input.to_string())
}
#[test]
fn matching_lines_preserve_order_and_original_bytes() {
    let result = run(
        json!({"pattern":"needle"}),
        b"other\nneedle one\nneedle two\n",
    );
    assert_eq!(result.status, 0);
    assert_eq!(result.stdout, b"needle one\nneedle two\n");
    assert!(result.stderr.is_empty());
}
#[test]
fn no_match_is_guest_status_one_not_an_empty_success() {
    let result = run(json!({"pattern":"needle"}), b"other\n");
    assert_eq!(result.status, 1);
    assert!(result.stdout.is_empty());
}
#[test]
fn an_empty_pipe_is_a_miss_but_a_missing_pipe_is_a_usage_error() {
    for input in [
        json!({"pattern":"a"}),
        json!({"pattern":"a","invert":true}),
        json!({"pattern":"a","count":true}),
        json!({"pattern":"a","files_with_matches":true}),
        json!({"pattern":"a\\nb","multiline":true}),
    ] {
        let result = run(input.clone(), b"");
        assert_eq!((result.status, result.stderr.trim()), (1, ""), "{input}");
        assert!(result.stdout.is_empty());
    }
    let result = Native::<RipgrepProvider>::new().call("ripgrep.search", r#"{"pattern":"a"}"#);
    assert_eq!(result.status, 2);
    assert_eq!(result.stderr.trim_end(), "rg requires piped stdin");
    assert!(result.stdout.is_empty());
}
#[test]
fn context_invert_and_fixed_match_stream_text() {
    let result = run(
        json!({"pattern":"needle","context":{"before":1,"after":1}}),
        b"before\nneedle\nafter\n",
    );
    assert_eq!(result.status, 0);
    assert_eq!(result.stdout, b"before\nneedle\nafter\n");
    let result = run(
        json!({"pattern":"x","mode":"fixed","invert":true}),
        b"x\ny\n",
    );
    assert_eq!(result.stdout, b"y\n");
}
#[test]
fn closed_schema_and_invalid_options_exit_without_search() {
    for input in [
        json!({"pattern":"x","documents":[]}),
        json!({"pattern":"x","word":true,"line":true}),
    ] {
        let result = run(input, b"x\n");
        assert_ne!(result.status, 0);
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn multiline_input_over_the_search_limit_fails_cleanly() {
    let result = run(
        serde_json::json!({"pattern":"(?s)a.*z","multiline":true}),
        &b"a\n".repeat(8_000_000),
    );
    assert_eq!(result.status, 2);
    assert!(result.stdout.is_empty());
    assert!(
        result.stderr.contains(
            "15 MiB search limit, or a reader failed; the rest of the input was not searched"
        ),
        "{}",
        result.stderr
    );
}

#[test]
fn a_search_failure_exits_two_not_the_no_match_status() {
    let result = run(
        json!({"pattern":"needle"}),
        &[b"x".repeat(15_800_000), b"\n".to_vec()].concat(),
    );
    assert_eq!(result.status, 2);
    assert!(result.stdout.is_empty());
    assert!(
        result.stderr.contains(
            "15 MiB search limit, or a reader failed; the rest of the input was not searched"
        ),
        "{}",
        result.stderr
    );
}

#[test]
fn the_search_limit_counts_a_newline_and_leaves_room_to_see_the_end() {
    const LIMIT: usize = 15 * 1024 * 1024;
    let line = |length: usize| [b"needle ".to_vec(), vec![b'x'; length - 7]].concat();
    let ended = [line(LIMIT - 1), b"\n".to_vec()].concat();
    let across = json!({"pattern":"needle(?s:.)","multiline":true});
    for (input, bytes, status) in [
        (json!({"pattern":"needle"}), &ended, 0),
        (json!({"pattern":"needle"}), &line(LIMIT - 1), 0),
        (json!({"pattern":"needle"}), &line(LIMIT), 2),
        (across.clone(), &line(LIMIT - 1), 0),
        (across, &line(LIMIT), 2),
    ] {
        let shown = format!("{input}, {} bytes", bytes.len());
        assert_eq!(run(input, bytes).status, status, "{shown}");
    }
}

#[test]
fn a_long_line_is_searched_like_any_other() {
    let long = [b"y needle ".to_vec(), b"y".repeat(1_400_000)].concat();
    let input = [b"needle 1\n", long.as_slice(), b"\nneedle 3\n"].concat();
    let result = run(json!({"pattern":"needle"}), &input);
    assert_eq!((result.status, result.stderr.as_str()), (0, ""));
    assert!(result.stdout == input);
    let result = run(json!({"pattern":"absent"}), &input);
    assert_eq!((result.status, result.stderr.trim()), (1, ""));
}

#[test]
fn downstream_closed_stdout_exits_141_without_error_text() {
    use dekopon_provider_sdk::provider::{NativeStdio, invoke_native};
    use std::io::{self, Write};
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let exit = invoke_native::<RipgrepProvider>(
        "ripgrep.search",
        &json!({"pattern":"needle"}).to_string(),
        NativeStdio {
            stdin: Some(Box::new(&b"needle\nmore\n"[..])),
            stdout: Box::new(Closed),
        },
    );
    assert_eq!(exit.status, 141);
    assert!(exit.stderr.is_empty());
}

#[test]
fn an_inverted_empty_pattern_matches_nothing() {
    let result = run(json!({"pattern":"","invert":true}), b"alpha\n\nbeta");
    assert_eq!((result.status, result.stdout.as_slice()), (1, &b""[..]));
}

#[test]
fn each_refused_part_of_typed_input_is_named_with_its_value_and_limit() {
    // Two-byte letters: the limit counts bytes.
    let long = "\u{e9}".repeat(2_049);
    for (input, expected) in [
        (
            json!({"pattern":long}),
            "rg: the pattern is 4098 bytes; the most allowed is 4096",
        ),
        (
            json!({"pattern":"x","context":{"before":201,"after":0}}),
            "rg: context.before is 201; it takes 0 to 200",
        ),
        (
            json!({"pattern":"x","context":{"before":0,"after":999}}),
            "rg: context.after is 999; it takes 0 to 200",
        ),
        (
            json!({"pattern":"x","max_results":0}),
            "rg: max_results is 0; it takes 1 to 1000",
        ),
        (
            json!({"pattern":"x","max_results":1001}),
            "rg: max_results is 1001; it takes 1 to 1000",
        ),
        (
            json!({"pattern":"x","word":true,"line":true}),
            "rg: -w (word) and -x (line) cannot be used together",
        ),
        (
            json!({"pattern":"x","multiline":true,"line":true}),
            "rg: -U (multiline) and -x (line) cannot be used together",
        ),
        (
            json!({"pattern":"x","multiline":true,"invert":true}),
            "rg: -U (multiline) and -v (invert) cannot be used together",
        ),
        (
            json!({"pattern":"x","max_results":0,"word":true,"line":true}),
            "rg: max_results is 0; it takes 1 to 1000\nrg: -w (word) and -x (line) cannot be used together",
        ),
    ] {
        let result = run(input, b"x\n");
        assert_eq!((result.status, result.stdout.as_slice()), (2, &b""[..]));
        assert_eq!(result.stderr.trim_end(), expected);
    }
}

#[test]
fn the_longest_pattern_and_the_largest_counts_are_searched() {
    let longest = "x".repeat(4_096);
    let result = run(
        json!({"pattern":longest,"context":{"before":200,"after":200},"max_results":1000}),
        format!("{longest}\n").as_bytes(),
    );
    assert_eq!((result.status, result.stderr.as_str()), (0, ""));
}

#[test]
fn a_pattern_that_does_not_build_is_told_every_cause_and_never_echoed() {
    for pattern in [
        "secret(".to_owned(),
        "secret\nsecret".to_owned(),
        format!("{}secret{}", "(".repeat(65), ")".repeat(65)),
        r"secret\w{1000}".to_owned(),
    ] {
        let result = run(json!({"pattern":pattern}), b"");
        assert_eq!((result.status, result.stdout.as_slice()), (2, &b""[..]));
        assert_eq!(
            result.stderr.trim_end(),
            "rg: the pattern is not valid Rust regex syntax, matches a newline without -U, nests deeper than 64 levels, or compiles to more than 4 MiB"
        );
    }
}

#[test]
fn piped_lines_and_counts_are_limited_only_by_explicit_max_results() {
    let text = b"needle\n".repeat(1_500);
    for (input, expected) in [
        (json!({"pattern":"needle"}), text.clone()),
        (
            json!({"pattern":"needle","max_results":100}),
            b"needle\n".repeat(100),
        ),
        (json!({"pattern":"needle","count":true}), b"1500\n".to_vec()),
        (
            json!({"pattern":"needle","count":true,"max_results":100}),
            b"100\n".to_vec(),
        ),
    ] {
        let result = run(input, &text);
        assert_eq!((result.status, result.stdout), (0, expected));
    }
}
