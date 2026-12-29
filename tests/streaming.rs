mod common;

use common::{TestResult, component};
use dekopon_provider_sdk::{CommandRunOutcome, provider};
use dekopon_provider_sdk_testkit::{Harness, conformance};
use dekopon_ripgrep_provider::RipgrepProvider;
use serde_json::json;

#[test]
fn real_component_streams_stdin_lines_and_exits_by_guest_status() -> TestResult {
    let path = component()?;
    conformance::<RipgrepProvider>(&path).unwrap();
    let output = Harness::<RipgrepProvider>::get(&path)
        .stdin(b"miss\nneedle one\nmiss\nneedle two\n".to_vec())
        .call("ripgrep.search", json!({"pattern":"needle"}))
        .unwrap();
    assert_eq!(output.status, 0);
    assert_eq!(output.stdout, b"needle one\nneedle two\n");
    assert_eq!(output.stderr, "");
    Ok(())
}

#[test]
fn real_component_no_match_is_a_guest_exit_not_a_host_failure() -> TestResult {
    let output = Harness::<RipgrepProvider>::get(component()?)
        .stdin(b"other\n".to_vec())
        .call("ripgrep.search", json!({"pattern":"needle"}))
        .expect("no match must not be a host error");
    assert_eq!(output.status, 1);
    assert!(output.stdout.is_empty());
    Ok(())
}

#[test]
fn real_component_distinguishes_empty_missing_and_invalid_input() -> TestResult {
    let path = component()?;
    for input in [
        json!({"pattern":"needle"}),
        json!({"pattern":"needle","invert":true}),
        json!({"pattern":"needle","count":true}),
        json!({"pattern":"needle","files_with_matches":true}),
        json!({"pattern":"a\\nb","multiline":true}),
    ] {
        let output = Harness::<RipgrepProvider>::get(&path)
            .stdin(Vec::new())
            .call("ripgrep.search", input)?;
        assert_eq!((output.status, output.stderr.trim()), (1, ""));
        assert!(output.stdout.is_empty());
    }
    let invalid = Harness::<RipgrepProvider>::get(&path)
        .stdin(Vec::new())
        .call("ripgrep.search", json!({"pattern":"("}))?;
    assert_eq!(invalid.status, 2);
    assert!(
        invalid
            .stderr
            .starts_with("rg: the pattern is not valid Rust regex syntax")
    );
    assert!(invalid.stdout.is_empty());
    let missing = Harness::<RipgrepProvider>::get(&path)
        .call("ripgrep.search", json!({"pattern":"needle"}))?;
    assert_eq!(missing.status, 2);
    assert_eq!(missing.stderr.trim_end(), "rg requires piped stdin");
    assert!(missing.stdout.is_empty());
    Ok(())
}

#[test]
fn real_component_prints_all_piped_matches_unless_limited_by_max_count() -> TestResult {
    let path = component()?;
    for (words, lines) in [
        (&["needle"][..], 1_500),
        (&["-m", "100", "needle", "-"], 100),
    ] {
        let argv = words
            .iter()
            .map(|word| word.to_string())
            .collect::<Vec<_>>();
        let CommandRunOutcome::Proposed {
            capability, input, ..
        } = provider::command::<RipgrepProvider>(&argv, true)
        else {
            panic!("{words:?}: expected proposal")
        };
        let output = Harness::<RipgrepProvider>::get(&path)
            .stdin(b"needle\n".repeat(1_500))
            .call(capability.as_str(), input)?;
        assert_eq!((output.status, output.stderr.as_str()), (0, ""));
        assert_eq!(output.stdout, b"needle\n".repeat(lines));
    }
    Ok(())
}

#[test]
fn real_component_large_input_is_searched_without_documents() -> TestResult {
    let mut bytes = b"other\n".repeat(25_000);
    bytes.extend_from_slice(b"needle\n");
    let output = Harness::<RipgrepProvider>::get(component()?)
        .stdin(bytes)
        .call("ripgrep.search", json!({"pattern":"needle"}))
        .unwrap();
    assert_eq!(output.status, 0);
    assert_eq!(output.stdout, b"needle\n");
    Ok(())
}

#[test]
fn real_component_context_over_the_search_limit_is_a_guest_refusal_not_a_trap() -> TestResult {
    let near = [vec![b'x'; 6_000_000], b"\n".to_vec()].concat();
    let output = Harness::<RipgrepProvider>::get(component()?)
        .stdin([near.repeat(3), b"needle\n".to_vec()].concat())
        .call(
            "ripgrep.search",
            json!({"pattern":"needle","context":{"before":200,"after":200}}),
        )
        .expect("context over the limit must not be a host error");
    assert_eq!(output.status, 2);
    assert!(output.stdout.is_empty());
    assert!(
        output.stderr.contains("the lines kept for -B or -C"),
        "{}",
        output.stderr
    );
    Ok(())
}

#[test]
fn real_component_keeps_long_context_lines_from_a_pipe_within_the_host_fuel() -> TestResult {
    let line = [vec![b'x'; 19_999], b"\n".to_vec()].concat();
    let output = Harness::<RipgrepProvider>::get(component()?)
        .stdin([line.repeat(750), b"needle\n".to_vec()].concat())
        .call(
            "ripgrep.search",
            json!({"pattern":"needle","context":{"before":200,"after":0}}),
        )
        .expect("long context lines must not spend the host's fuel");
    assert_eq!((output.status, output.stderr.as_str()), (0, ""));
    assert!(output.stdout == [line.repeat(200), b"needle\n".to_vec()].concat());
    Ok(())
}
