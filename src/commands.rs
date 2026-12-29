use crate::error::{Refusal, SearchError};
use crate::glob;
use crate::input::{
    CaseMode, Context, MAX_CONTEXT_LINES, MAX_RESULTS, SearchInput, SearchMode, WorkspaceInput,
};
use crate::{RipgrepProvider, Search, SearchWorkspace};
use clap::Parser;
use clap::builder::RangedU64ValueParser;
use dekopon_provider_sdk::provider::{Proposal, Usage};

#[derive(Parser)]
#[command(
    name = "rg",
    version,
    about = "Search piped text, or files and directories in the workspace, with ripgrep's matchers",
    override_usage = "rg [OPTIONS] <PATTERN> [PATH]...\n       rg --files [OPTIONS] [PATH]...",
    after_help = "With a PATTERN and no PATH, or PATH -, rg searches the text piped into it, as in `cat notes | rg -i todo`; to search the workspace, add a dot, as in `rg PATTERN .`.\nEach other PATH is a file or directory in the conversation's workspace, as in `rg -n todo src/`,\nor a pattern for some in one directory, as in `rg -n todo src/*.rs`.\n-g picks files at any depth, as in `rg -c todo src -g '*.rs' -g '!tests'`; a directory it leaves out is not read.\nWith --files, every positional argument is a PATH, as in `rg --files src -g '*.rs'`. With no PATH, it lists the workspace even with piped text.",
    args_override_self = true
)]
pub struct Rg {
    /// A Rust regex, or a literal string with -F, up to 4096 bytes; '' matches every line
    #[arg(value_name = "PATTERN", required_unless_present = "files")]
    pattern: Option<String>,
    /// A workspace file or directory to search, or a pattern with *, ? or [...]; - is the piped text
    #[arg(value_name = "PATH")]
    paths: Vec<String>,
    /// Treat the pattern as a literal string instead of a regex
    #[arg(short = 'F', long)]
    fixed_strings: bool,
    /// Search case insensitively
    #[arg(short = 'i', long, overrides_with_all = ["smart_case", "case_sensitive"])]
    ignore_case: bool,
    /// Search case insensitively when the pattern is all lowercase
    #[arg(short = 'S', long, overrides_with_all = ["ignore_case", "case_sensitive"])]
    smart_case: bool,
    /// Search case sensitively (the default)
    #[arg(short = 's', long, overrides_with_all = ["ignore_case", "smart_case"])]
    case_sensitive: bool,
    /// Only match whole words
    #[arg(short = 'w', long)]
    word_regexp: bool,
    /// Only match whole lines
    #[arg(short = 'x', long)]
    line_regexp: bool,
    /// Let a match span lines
    #[arg(short = 'U', long)]
    multiline: bool,
    /// Select the lines that do not match
    #[arg(short = 'v', long)]
    invert_match: bool,
    /// Show NUM lines after each match, 0-200
    #[arg(short = 'A', long, value_name = "NUM", value_parser = context_lines())]
    after_context: Option<usize>,
    /// Show NUM lines before each match, 0-200
    #[arg(short = 'B', long, value_name = "NUM", value_parser = context_lines())]
    before_context: Option<usize>,
    /// Show NUM lines before and after each match, 0-200
    #[arg(short = 'C', long, value_name = "NUM", value_parser = context_lines())]
    context: Option<usize>,
    /// Stop after NUM matches in piped text or in each file, 1-1000
    #[arg(short = 'm', long, value_name = "NUM", value_parser = max_count())]
    max_count: Option<usize>,
    /// Show line numbers
    #[arg(short = 'n', long)]
    line_number: bool,
    /// List file paths without reading file contents or taking a pattern
    #[arg(long)]
    files: bool,
    /// Print only the paths with at least one match
    #[arg(short = 'l', long, overrides_with = "count")]
    files_with_matches: bool,
    /// Print only how many lines match, as PATH:N for each file with a match
    #[arg(short = 'c', long, overrides_with = "files_with_matches")]
    count: bool,
    /// Search only files that match GLOB, or with !GLOB leave them out; repeatable, the last match wins
    #[arg(short = 'g', long, value_name = "GLOB")]
    glob: Vec<String>,
    /// Accepted for rg compatibility; results are always in path order
    #[arg(long, value_name = "SORTBY", value_parser = ["path"])]
    sort: Option<String>,
}
fn context_lines() -> RangedU64ValueParser<usize> {
    RangedU64ValueParser::new().range(0..=MAX_CONTEXT_LINES as u64)
}
fn max_count() -> RangedU64ValueParser<usize> {
    RangedU64ValueParser::new().range(1..=MAX_RESULTS as u64)
}

pub(crate) fn propose(mut rg: Rg, stdin_piped: bool) -> Result<Proposal<RipgrepProvider>, Usage> {
    if rg.files {
        if let Some(first) = rg.pattern.take() {
            rg.paths.insert(0, first);
        }
    } else if rg.paths == ["-"] {
        rg.paths.clear();
    } else if rg.paths.iter().any(|path| path == "-") {
        return Err(Usage::new(
            "rg: - (the piped text) cannot be searched together with workspace paths",
        ));
    }
    let mode = if rg.fixed_strings {
        SearchMode::Fixed
    } else {
        SearchMode::Regex
    };
    let case = if rg.ignore_case {
        CaseMode::Insensitive
    } else if rg.smart_case {
        CaseMode::Smart
    } else {
        CaseMode::Sensitive
    };
    let context = Context {
        before: rg.before_context.or(rg.context).unwrap_or(0),
        after: rg.after_context.or(rg.context).unwrap_or(0),
    };
    if rg.files || !rg.paths.is_empty() {
        return Ok(Proposal::to::<SearchWorkspace>(WorkspaceInput {
            paths: rg.paths,
            files: rg.files,
            pattern: rg.pattern,
            mode,
            case,
            word: rg.word_regexp,
            line: rg.line_regexp,
            multiline: rg.multiline,
            invert: rg.invert_match,
            context,
            max_results: rg.max_count,
            line_number: rg.line_number,
            files_with_matches: rg.files_with_matches,
            count: rg.count,
            globs: rg.glob,
        }));
    }
    if !stdin_piped {
        return Err(Usage::new(
            "rg: nothing was piped in; with no PATH, rg searches the text piped into it; to search the workspace, add a dot, as in `rg PATTERN .`",
        ));
    }
    // Piped text has no path to match, so the globs change nothing; ripgrep still refuses a bad one.
    let mut refusals = Vec::new();
    glob::overrides(&rg.glob, &mut refusals);
    if !refusals.is_empty() {
        return Err(Usage::new(SearchError::refused(&refusals).to_string()));
    }
    Ok(Proposal::to::<Search>(SearchInput {
        pattern: rg
            .pattern
            .ok_or_else(|| Usage::new(Refusal::NoPattern.to_string()))?,
        mode,
        case,
        word: rg.word_regexp,
        line: rg.line_regexp,
        multiline: rg.multiline,
        invert: rg.invert_match,
        context,
        max_results: rg.max_count,
        line_number: rg.line_number,
        files_with_matches: rg.files_with_matches,
        count: rg.count,
    }))
}

#[cfg(test)]
mod tests {
    use super::RipgrepProvider;
    use dekopon_provider_sdk::{CommandRunOutcome, provider};
    use serde_json::{Value, json};

    const AFTER_HELP: &str = "\
With a PATTERN and no PATH, or PATH -, rg searches the text piped into it, as in `cat notes | rg -i todo`; to search the workspace, add a dot, as in `rg PATTERN .`.
Each other PATH is a file or directory in the conversation's workspace, as in `rg -n todo src/`,
or a pattern for some in one directory, as in `rg -n todo src/*.rs`.
-g picks files at any depth, as in `rg -c todo src -g '*.rs' -g '!tests'`; a directory it leaves out is not read.
With --files, every positional argument is a PATH, as in `rg --files src -g '*.rs'`. With no PATH, it lists the workspace even with piped text.
";
    const HELP: &str = "\
Search piped text, or files and directories in the workspace, with ripgrep's matchers

Usage: rg [OPTIONS] <PATTERN> [PATH]...
       rg --files [OPTIONS] [PATH]...

Arguments:
  [PATTERN]  A Rust regex, or a literal string with -F, up to 4096 bytes; '' matches every line
  [PATH]...  A workspace file or directory to search, or a pattern with *, ? or [...]; - is the piped text

Options:
  -F, --fixed-strings         Treat the pattern as a literal string instead of a regex
  -i, --ignore-case           Search case insensitively
  -S, --smart-case            Search case insensitively when the pattern is all lowercase
  -s, --case-sensitive        Search case sensitively (the default)
  -w, --word-regexp           Only match whole words
  -x, --line-regexp           Only match whole lines
  -U, --multiline             Let a match span lines
  -v, --invert-match          Select the lines that do not match
  -A, --after-context <NUM>   Show NUM lines after each match, 0-200
  -B, --before-context <NUM>  Show NUM lines before each match, 0-200
  -C, --context <NUM>         Show NUM lines before and after each match, 0-200
  -m, --max-count <NUM>       Stop after NUM matches in piped text or in each file, 1-1000
  -n, --line-number           Show line numbers
      --files                 List file paths without reading file contents or taking a pattern
  -l, --files-with-matches    Print only the paths with at least one match
  -c, --count                 Print only how many lines match, as PATH:N for each file with a match
  -g, --glob <GLOB>           Search only files that match GLOB, or with !GLOB leave them out; repeatable, the last match wins
      --sort <SORTBY>         Accepted for rg compatibility; results are always in path order [possible values: path]
  -h, --help                  Print help
  -V, --version               Print version

";
    fn command(words: &[&str], piped: bool) -> CommandRunOutcome {
        provider::command::<RipgrepProvider>(
            &words.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            piped,
        )
    }
    fn proposed(words: &[&str], piped: bool) -> (String, Value) {
        let CommandRunOutcome::Proposed {
            capability,
            input,
            secret_use,
        } = command(words, piped)
        else {
            panic!("{words:?}: expected proposal")
        };
        assert!(secret_use.is_none());
        (capability.as_str().to_owned(), input)
    }
    fn proposal(words: &[&str]) -> Value {
        let (capability, input) = proposed(words, true);
        assert_eq!(capability, "ripgrep.search");
        input
    }
    fn search(members: Value) -> Value {
        let mut expected = json!({"pattern":"alpha","mode":"regex","case":"sensitive",
            "word":false,"line":false,"multiline":false,"invert":false,
            "context":{"before":0,"after":0},
            "line_number":false,"files_with_matches":false,"count":false});
        expected
            .as_object_mut()
            .unwrap()
            .extend(members.as_object().unwrap().clone());
        expected
    }
    #[test]
    fn help_is_byte_pinned_on_stdout_at_status_zero() {
        for flag in ["--help", "-h"] {
            let CommandRunOutcome::Rendered {
                stdout,
                stderr,
                status,
            } = command(&[flag], false)
            else {
                panic!("help")
            };
            assert_eq!(
                (status, stderr.as_str(), stdout),
                (0, "", format!("{HELP}{AFTER_HELP}")),
                "{flag}"
            );
        }
    }
    #[test]
    fn version_is_the_crate_version_on_stdout_at_status_zero() {
        for flag in ["--version", "-V"] {
            let CommandRunOutcome::Rendered {
                stdout,
                stderr,
                status,
            } = command(&[flag], false)
            else {
                panic!("version")
            };
            assert_eq!(
                (status, stderr.as_str(), stdout.as_str()),
                (0, "", concat!("rg ", env!("CARGO_PKG_VERSION"), "\n"))
            );
        }
    }
    #[test]
    fn missing_pattern_is_exact_usage_two() {
        let CommandRunOutcome::Rendered {
            stdout,
            stderr,
            status,
        } = command(&[], false)
        else {
            panic!("usage")
        };
        assert_eq!(status, 2);
        assert_eq!(stdout, "");
        assert!(stderr.starts_with(
            "error: the following required arguments were not provided:\n  <PATTERN>\n\n\
             Usage: rg [OPTIONS] <PATTERN> [PATH]...\n       rg --files [OPTIONS] [PATH]...\n\nFor more information, try '--help'.\n\n"
        ));
        assert!(stderr.contains("Usage: rg [OPTIONS] <PATTERN> [PATH]..."));
        assert!(stderr.contains("-m, --max-count <NUM>"));
        assert!(stderr.ends_with(AFTER_HELP));
    }
    #[test]
    fn unsupported_flags_and_out_of_range_counts_are_usage_two() {
        for (words, named) in [
            (&["-t", "rust", "alpha", "src"][..], "-t"),
            (&["--files", "--hidden"], "--hidden"),
            (&["alpha", "src", "-g"], "--glob <GLOB>"),
            (&["--iglob", "*.rs", "alpha"], "--iglob"),
            (&["--count-matches", "alpha"], "--count-matches"),
            (&["-.", "alpha", "src"], "-."),
            (&["--hidden", "alpha", "src"], "--hidden"),
            (&["-u", "alpha", "src"], "-u"),
            (&["--no-ignore", "alpha", "src"], "--no-ignore"),
            (&["-H", "alpha", "src"], "-H"),
            (&["-I", "alpha", "src"], "-I"),
            (&["-N", "alpha", "src"], "-N"),
            (&["--sort", "modified", "alpha", "src"], "modified"),
            (&["--sort=none", "alpha", "src"], "none"),
            (&["--max-filesize", "1M", "alpha"], "--max-filesize"),
            (&["-e", "alpha"], "-e"),
            (&["--json", "alpha"], "--json"),
            (&["-r", "omega", "alpha"], "-r"),
            (&["-foo"], "-f"),
            (&["-C", "many", "alpha"], "many"),
            (&["-C", "201", "alpha"], "201 is not in 0..=200"),
            (&["-A", "201", "alpha", "src"], "201 is not in 0..=200"),
            (&["-B", "201", "alpha", "src"], "201 is not in 0..=200"),
            (&["-A", "-1", "alpha"], "-1"),
            (&["-m", "0", "alpha"], "0"),
            (&["-m", "1001", "alpha", "src"], "1001"),
        ] {
            let CommandRunOutcome::Rendered {
                stdout,
                stderr,
                status,
            } = command(words, true)
            else {
                panic!("{words:?}")
            };
            assert_eq!(status, 2, "{words:?}");
            assert_eq!(stdout, "");
            assert!(
                stderr.starts_with("error: ") && stderr.contains(named),
                "{words:?}: {stderr}"
            );
            assert!(stderr.contains("\nFor more information, try '--help'.\n"));
            assert!(
                stderr.contains("Usage: rg [OPTIONS] <PATTERN> [PATH]..."),
                "{words:?}: {stderr}"
            );
            assert!(stderr.ends_with(AFTER_HELP), "{words:?}: {stderr}");
            assert!(!stderr.contains('\u{1b}'));
        }
    }
    #[test]
    fn every_supported_flag_and_override_sets_exact_proposal_members() {
        for (words, members) in [
            (&["alpha"][..], json!({})),
            (&["alpha", "-"], json!({})),
            (&["-F", "alpha"], json!({"mode":"fixed"})),
            (&["--fixed-strings", "alpha"], json!({"mode":"fixed"})),
            (&["-i", "alpha"], json!({"case":"insensitive"})),
            (&["--ignore-case", "alpha"], json!({"case":"insensitive"})),
            (&["-S", "alpha"], json!({"case":"smart"})),
            (&["--smart-case", "alpha"], json!({"case":"smart"})),
            (&["-s", "alpha"], json!({"case":"sensitive"})),
            (&["--case-sensitive", "alpha"], json!({"case":"sensitive"})),
            (&["-i", "-s", "alpha"], json!({"case":"sensitive"})),
            (&["-s", "-S", "alpha"], json!({"case":"smart"})),
            (&["-w", "alpha"], json!({"word":true})),
            (&["--word-regexp", "alpha"], json!({"word":true})),
            (&["-x", "alpha"], json!({"line":true})),
            (&["--line-regexp", "alpha"], json!({"line":true})),
            (&["-U", "alpha"], json!({"multiline":true})),
            (&["--multiline", "alpha"], json!({"multiline":true})),
            (&["-v", "alpha"], json!({"invert":true})),
            (&["--invert-match", "alpha"], json!({"invert":true})),
            (
                &["-A", "2", "alpha"],
                json!({"context":{"before":0,"after":2}}),
            ),
            (
                &["--after-context=2", "alpha"],
                json!({"context":{"before":0,"after":2}}),
            ),
            (
                &["-B", "3", "alpha"],
                json!({"context":{"before":3,"after":0}}),
            ),
            (
                &["--before-context", "3", "alpha"],
                json!({"context":{"before":3,"after":0}}),
            ),
            (
                &["-C", "200", "alpha"],
                json!({"context":{"before":200,"after":200}}),
            ),
            (
                &["--context", "0", "alpha"],
                json!({"context":{"before":0,"after":0}}),
            ),
            (
                &["-C", "4", "-A", "1", "alpha"],
                json!({"context":{"before":4,"after":1}}),
            ),
            (
                &["-B", "1", "-C", "4", "alpha"],
                json!({"context":{"before":1,"after":4}}),
            ),
            (&["-m", "7", "alpha"], json!({"max_results":7})),
            (
                &["--max-count", "1000", "alpha"],
                json!({"max_results":1000}),
            ),
            (&["-m", "1", "-m", "5", "alpha"], json!({"max_results":5})),
            (&["alpha", "-iw"], json!({"case":"insensitive","word":true})),
            (&["-n", "alpha"], json!({"line_number":true})),
            (&["--line-number", "alpha"], json!({"line_number":true})),
            (&["-l", "alpha"], json!({"files_with_matches":true})),
            (
                &["--files-with-matches", "alpha"],
                json!({"files_with_matches":true}),
            ),
            (&["-c", "alpha"], json!({"count":true})),
            (&["--count", "alpha"], json!({"count":true})),
            (&["-l", "-c", "alpha"], json!({"count":true})),
            (&["-c", "-l", "alpha"], json!({"files_with_matches":true})),
            (
                &["-c", "-m", "7", "alpha"],
                json!({"count":true,"max_results":7}),
            ),
            (&["-g", "*.rs", "alpha"], json!({})),
            (&["--sort", "path", "alpha"], json!({})),
        ] {
            assert_eq!(proposal(words), search(members), "{words:?}");
        }
        assert_eq!(proposal(&["--", "-foo"]), search(json!({"pattern":"-foo"})));
    }
    #[test]
    fn a_path_proposes_the_workspace_search_and_wins_over_piped_text() {
        for piped in [false, true] {
            for (words, expected) in [
                (
                    &["needle", "src/"][..],
                    json!({"paths":["src/"],"pattern":"needle"}),
                ),
                (
                    &["-n", "-l", "--sort=path", "needle", ".", "./src", "a.rs"],
                    json!({"paths":[".","./src","a.rs"],"pattern":"needle",
                        "line_number":true,"files_with_matches":true}),
                ),
                (
                    &["-m", "1", "-C", "2", "e", "src"],
                    json!({"paths":["src"],"pattern":"e","max_results":1,
                        "context":{"before":2,"after":2}}),
                ),
                (
                    &["--", "-foo", "src"],
                    json!({"paths":["src"],"pattern":"-foo"}),
                ),
                (
                    &[
                        "-c",
                        "-g",
                        "*.rs",
                        "e",
                        "src/*.rs",
                        "--glob=!b",
                        "--glob",
                        "c/",
                    ],
                    json!({"paths":["src/*.rs"],"pattern":"e","count":true,
                        "globs":["*.rs","!b","c/"]}),
                ),
            ] {
                let (capability, input) = proposed(words, piped);
                assert_eq!(capability, "ripgrep.search-workspace", "{words:?}");
                let mut full = json!({"mode":"regex","case":"sensitive","word":false,
                    "line":false,"multiline":false,"invert":false,
                    "context":{"before":0,"after":0},
                    "line_number":false,"files_with_matches":false,"count":false});
                full.as_object_mut()
                    .unwrap()
                    .extend(expected.as_object().unwrap().clone());
                assert_eq!(input, full, "{words:?}");
            }
        }
    }
    #[test]
    fn files_proposes_only_workspace_paths_even_with_a_pipe() {
        for piped in [false, true] {
            for (words, paths) in [
                (&["--files"][..], json!([])),
                (&["src", "--files", "docs"], json!(["src", "docs"])),
                (
                    &["--files", "--", "--files", "-g"],
                    json!(["--files", "-g"]),
                ),
            ] {
                let (capability, input) = proposed(words, piped);
                assert_eq!(capability, "ripgrep.search-workspace");
                assert_eq!(input["paths"], paths);
                assert_eq!(input["files"], true);
                assert!(input.get("pattern").is_none());
            }
        }
    }
    #[test]
    fn nothing_piped_is_a_decline_and_dash_does_not_mix_with_paths() {
        for words in [
            &["alpha"][..],
            &["alpha", "-"],
            &["-i", "needle", "-g", "*.rs"],
        ] {
            let CommandRunOutcome::Failed { error } = command(words, false) else {
                panic!("missing pipe")
            };
            assert_eq!(error.code, "usage");
            assert_eq!(
                error.message,
                "rg: nothing was piped in; with no PATH, rg searches the text piped into it; \
                 to search the workspace, add a dot, as in `rg PATTERN .`",
                "{words:?}"
            );
        }
        let CommandRunOutcome::Failed { error } = command(&["alpha", "-", "src"], true) else {
            panic!("mixed")
        };
        assert_eq!(error.code, "usage");
        assert!(error.message.contains("cannot be searched together"));
        let capabilities = provider::manifest::<RipgrepProvider>()
            .unwrap()
            .capabilities;
        assert_eq!(
            capabilities
                .iter()
                .map(|capability| capability.id.as_str())
                .collect::<Vec<_>>(),
            ["ripgrep.search", "ripgrep.search-workspace"]
        );
    }
    #[test]
    fn the_dot_the_refusal_advises_asks_for_the_workspace_search() {
        let typed = ["-i", "needle", "-g", "*.rs"];
        let CommandRunOutcome::Failed { error } = command(&typed, false) else {
            panic!("missing pipe")
        };
        let advised = error.message.split('`').nth(1).unwrap();
        let example = advised.split(' ').skip(1).collect::<Vec<_>>();
        let (capability, input) = proposed(&example, false);
        assert_eq!(capability, "ripgrep.search-workspace", "{advised}");
        assert_eq!(input["paths"], json!(["."]), "{advised}");

        let (capability, input) = proposed(&[&typed[..], &["."]].concat(), false);
        assert_eq!(capability, "ripgrep.search-workspace");
        assert_eq!(
            (&input["paths"], &input["pattern"], &input["globs"]),
            (&json!(["."]), &json!("needle"), &json!(["*.rs"]))
        );
        assert_eq!(input["case"], "insensitive");
    }
    #[test]
    fn proposals_are_accepted_by_native_stdin_search() {
        use dekopon_provider_sdk_testkit::Native;
        for (words, text, expected) in [
            (&["alpha"][..], "alpha\nbeta\nALPHA\n", "alpha\n"),
            (
                &["-F", "-i", "-w", "-C", "200", "-m", "1000", "ALPHA"],
                "alpha\nbeta\nALPHA\n",
                "alpha\nbeta\nALPHA\n",
            ),
            (
                &["-S", "-x", "-A", "0", "-B", "200", "alpha"],
                "alpha\nbeta\nALPHA\n",
                "alpha\nbeta\nALPHA\n",
            ),
            (
                &["-s", "-U", "-m", "1", "alpha\\nbeta"],
                "alpha\nbeta\n",
                "alpha\nbeta\n",
            ),
            (&["-v", "alpha"], "alpha\nbeta\nALPHA\n", "beta\nALPHA\n"),
            (&["-n", "beta", "-"], "alpha\nbeta\n", "2:beta\n"),
            (&["-n", "-C1", "beta"], "alpha\nbeta\n", "1-alpha\n2:beta\n"),
            (&["-n", "-U", "a\\nb"], "x\na\nb\n", "2:a\n3:b\n"),
            (&["-l", "beta"], "alpha\nbeta\nbeta\n", "<stdin>\n"),
            (&["-n", ""], "alpha\n\nbeta", "1:alpha\n2:\n3:beta\n"),
            (&["-F", ""], "alpha\n\nbeta", "alpha\n\nbeta\n"),
            (&["-l", ""], "alpha\n\nbeta", "<stdin>\n"),
            (&["-w", ""], "alpha\n\nbeta", "\n"),
            (&["-x", ""], "alpha\n\nbeta", "\n"),
            (&["-U", "-n", ""], "alpha\n\nbeta", "1:alpha\n2:\n3:beta\n"),
            (&["-m1", "-C1", ""], "alpha\n\nbeta", "alpha\n\n"),
        ] {
            let output = Native::<RipgrepProvider>::new()
                .stdin(text.as_bytes().to_vec())
                .call("ripgrep.search", &proposal(words).to_string());
            assert_eq!(output.status, 0, "{words:?}: {}", output.stderr);
            assert_eq!(output.stdout, expected.as_bytes(), "{words:?}");
        }
    }
}
