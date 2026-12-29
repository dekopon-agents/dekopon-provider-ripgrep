use dekopon_provider_sdk::CommandRunOutcome;
use dekopon_provider_sdk::provider::workspace::{
    DirEntry, EntryKind, EntryStat, Failure, Listing, StorageError,
};
use dekopon_provider_sdk::provider::{self, Code, Failure as _};
use dekopon_provider_sdk_testkit::Native;
use dekopon_ripgrep_provider::{Pool, RipgrepProvider, WorkspaceInput, search};
use std::cell::RefCell;
use std::collections::BTreeMap;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PAGE: usize = 2;

struct Tree(BTreeMap<String, Vec<u8>>);

impl Tree {
    fn new(files: &[(&str, &[u8])]) -> Self {
        Self(
            files
                .iter()
                .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec()))
                .collect(),
        )
    }
    fn reference() -> TestResult<Self> {
        Self::of(&serde_json::from_str(REFERENCE)?)
    }
    fn of(table: &serde_json::Value) -> TestResult<Self> {
        let files = table["files"]
            .as_object()
            .ok_or("fixture files must be an object")?;
        let mut tree = BTreeMap::new();
        for (path, text) in files {
            let text = text
                .as_str()
                .ok_or_else(|| format!("fixture file {path} must be a string"))?;
            tree.insert(path.clone(), text.as_bytes().to_vec());
        }
        Ok(Self(tree))
    }
    fn key(raw: &str) -> Result<String, StorageError> {
        let trimmed = raw.strip_prefix('/').unwrap_or(raw);
        let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
        if !trimmed.is_empty()
            && trimmed
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(failed(raw, Failure::InvalidPath));
        }
        Ok(trimmed.to_owned())
    }
    fn missing(&self, key: &str) -> Failure {
        let through_a_file = key
            .match_indices('/')
            .any(|(slash, _)| self.0.contains_key(&key[..slash]));
        if through_a_file {
            Failure::NotADirectory
        } else {
            Failure::NotFound
        }
    }
    fn is_dir(&self, key: &str) -> bool {
        key.is_empty()
            || self
                .0
                .keys()
                .any(|path| path.starts_with(&format!("{key}/")))
    }
}

fn failed(path: &str, failure: Failure) -> StorageError {
    StorageError {
        path: path.to_owned(),
        failure,
    }
}

impl Pool for Tree {
    type File = Vec<u8>;
    fn kind(&self, path: &str) -> Result<EntryKind, StorageError> {
        let key = Self::key(path)?;
        if self.0.contains_key(&key) {
            Ok(EntryKind::File)
        } else if self.is_dir(&key) {
            Ok(EntryKind::Directory)
        } else {
            Err(failed(path, self.missing(&key)))
        }
    }
    fn open(&self, path: &str) -> Result<Vec<u8>, StorageError> {
        let key = Self::key(path)?;
        match self.0.get(&key) {
            Some(bytes) => Ok(bytes.clone()),
            None if self.is_dir(&key) => Err(failed(path, Failure::IsADirectory)),
            None => Err(failed(path, self.missing(&key))),
        }
    }
    fn read_at(&self, file: &Vec<u8>, offset: u64, max: u32) -> Result<Vec<u8>, StorageError> {
        let len = file.len() as u64;
        let start = offset.min(len) as usize;
        let end = offset.saturating_add(u64::from(max)).min(len) as usize;
        Ok(file[start..end].to_vec())
    }
    fn list(&self, dir: &str, cursor: Option<&str>) -> Result<Listing, StorageError> {
        let key = Self::key(dir)?;
        if self.0.contains_key(&key) {
            return Err(failed(dir, Failure::NotADirectory));
        }
        if !self.is_dir(&key) {
            return Err(failed(dir, self.missing(&key)));
        }
        let prefix = if key.is_empty() {
            String::new()
        } else {
            format!("{key}/")
        };
        let mut children = BTreeMap::new();
        for path in self.0.keys() {
            if let Some(rest) = path.strip_prefix(&prefix) {
                let (name, kind) = match rest.split_once('/') {
                    Some((name, _)) => (name, EntryKind::Directory),
                    None => (rest, EntryKind::File),
                };
                children.insert(name.to_owned(), kind);
            }
        }
        let mut entries = children
            .into_iter()
            .filter(|(name, _)| cursor.is_none_or(|after| name.as_str() > after))
            .map(|(name, kind)| DirEntry {
                name,
                stat: EntryStat {
                    kind,
                    size: 0,
                    modified_ms: 0,
                },
            })
            .take(PAGE + 1)
            .collect::<Vec<_>>();
        let more = entries.len() > PAGE;
        entries.truncate(PAGE);
        Ok(Listing {
            next_cursor: more.then(|| entries[PAGE - 1].name.clone()),
            entries,
        })
    }
}

/// A tree that records metadata lookups, directory listings, file opens and reads.
struct Counting(Tree, RefCell<Vec<String>>);

impl Pool for Counting {
    type File = Vec<u8>;
    fn kind(&self, path: &str) -> Result<EntryKind, StorageError> {
        self.1.borrow_mut().push(format!("kind {path}"));
        self.0.kind(path)
    }
    fn open(&self, path: &str) -> Result<Vec<u8>, StorageError> {
        self.1.borrow_mut().push(format!("open {path}"));
        self.0.open(path)
    }
    fn read_at(&self, file: &Vec<u8>, offset: u64, max: u32) -> Result<Vec<u8>, StorageError> {
        self.1.borrow_mut().push("read".to_owned());
        self.0.read_at(file, offset, max)
    }
    fn list(&self, dir: &str, cursor: Option<&str>) -> Result<Listing, StorageError> {
        self.1.borrow_mut().push(format!("list {dir}"));
        self.0.list(dir, cursor)
    }
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn rg<P: Pool>(tree: &P, words: &[&str]) -> TestResult<(String, String, u8)> {
    let outcome = provider::command::<RipgrepProvider>(&argv(words), false);
    let CommandRunOutcome::Proposed {
        capability, input, ..
    } = outcome
    else {
        return Err(format!("{words:?}: expected a proposal, got {outcome:?}").into());
    };
    assert_eq!(capability.as_str(), "ripgrep.search-workspace", "{words:?}");
    let input: WorkspaceInput = serde_json::from_value(input)?;
    let mut out = Vec::new();
    let (stderr, status) = match search(&input, tree, &mut out) {
        Ok(()) => (String::new(), 0),
        Err(error) => (format!("{error}\n"), error.code().status().get()),
    };
    Ok((String::from_utf8(out)?, stderr, status))
}

/// `rg` over piped text.
fn piped(text: &str, words: &[&str]) -> TestResult<(String, String, u8)> {
    let outcome = provider::command::<RipgrepProvider>(&argv(words), true);
    let CommandRunOutcome::Proposed {
        capability, input, ..
    } = outcome
    else {
        return Err(format!("{words:?}: expected a proposal, got {outcome:?}").into());
    };
    assert_eq!(capability.as_str(), "ripgrep.search", "{words:?}");
    let output = Native::<RipgrepProvider>::new()
        .stdin(text.as_bytes().to_vec())
        .call("ripgrep.search", &input.to_string());
    Ok((
        String::from_utf8(output.stdout)?,
        output.stderr,
        output.status,
    ))
}

const REFERENCE: &str = include_str!("fixtures/reference-tree.json");
const GLOBS_AND_COUNTS: &str = include_str!("fixtures/globs-and-counts.json");

#[test]
fn a_command_refusal_is_a_setup_error_in_both_search_helpers() {
    let words = ["--unknown-option"];
    for result in [rg(&Tree::new(&[]), &words), piped("needle", &words)] {
        let error = result.unwrap_err().to_string();
        assert!(error.contains("expected a proposal"), "{error}");
        assert!(error.contains("--unknown-option"), "{error}");
    }
}

#[test]
fn every_native_reference_row_matches_byte_for_byte() -> TestResult {
    for table in [REFERENCE, GLOBS_AND_COUNTS] {
        every_row_matches(&serde_json::from_str(table)?)?;
    }
    Ok(())
}

fn every_row_matches(table: &serde_json::Value) -> TestResult {
    let tree = Tree::of(table)?;
    for row in table["rows"]
        .as_array()
        .ok_or("fixture rows must be an array")?
    {
        let words = row["argv"]
            .as_array()
            .ok_or("fixture argv must be an array")?
            .iter()
            .map(|word| word.as_str().ok_or("fixture argument must be a string"))
            .collect::<Result<Vec<_>, _>>()?;
        let (out, stderr, code) = match row.get("stdin") {
            Some(text) => piped(
                text.as_str().ok_or("fixture stdin must be a string")?,
                &words,
            ),
            None => rg(&tree, &words),
        }?;
        assert_eq!(
            (out.as_str(), u64::from(code)),
            (
                row["stdout"]
                    .as_str()
                    .ok_or("fixture stdout must be a string")?,
                row["status"]
                    .as_u64()
                    .ok_or("fixture status must be an unsigned integer")?
            ),
            "rg {words:?}: {stderr}"
        );
        if let Some(expected) = row.get("stderr") {
            assert_eq!(
                stderr,
                expected.as_str().ok_or("fixture stderr must be a string")?,
                "rg {words:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn files_lists_walked_named_and_expanded_paths_without_opening_or_reading() -> TestResult {
    let tree = Counting(
        Tree::new(&[
            ("src/é.rs", b"one\r\ntwo"),
            ("src/sub/data", b"\0"),
            ("--files", b""),
        ]),
        RefCell::default(),
    );
    for (words, expected) in [
        (&["--files"][..], "--files\nsrc/sub/data\nsrc/é.rs\n"),
        (&["--files", "src/é.rs"], "src/é.rs\n"),
        (&["--files", "src/*/data"], "src/sub/data\n"),
        (&["--files", "--", "--files"], "--files\n"),
    ] {
        assert_eq!(rg(&tree, words)?, (expected.to_owned(), String::new(), 0));
    }
    let calls = tree.1.into_inner();
    assert!(
        calls
            .iter()
            .all(|call| !call.starts_with("open ") && call != "read"),
        "{calls:?}"
    );
    Ok(())
}

#[test]
fn files_stops_when_output_closes() -> TestResult {
    let tree = Counting(Tree::reference()?, RefCell::default());
    let input =
        serde_json::from_value(serde_json::json!({"files": true, "paths": ["docs", "src"]}))?;
    let error = search(&input, &tree, &mut [][..]).unwrap_err();
    assert!(error.to_string().contains("cannot write output"), "{error}");
    assert!(!tree.1.into_inner().iter().any(|call| call.contains("src")));
    Ok(())
}

#[test]
fn files_refuses_match_output_flags_and_invalid_paths_and_globs() -> TestResult {
    for (words, expected) in [
        (
            &["--files", "-l"][..],
            "rg: --files and -l (files_with_matches) cannot be used together\n",
        ),
        (
            &["-c", "--files", "src"],
            "rg: --files and -c (count) cannot be used together\n",
        ),
        (
            &["--files", "", "-g", "["],
            "rg: a PATH is empty; name a file or directory, or . for the workspace\nrg: error parsing glob '[': unclosed character class; missing ']'\n",
        ),
    ] {
        assert_eq!(
            rg(&Tree::reference()?, words)?,
            (String::new(), expected.to_owned(), 2)
        );
    }
    Ok(())
}

#[test]
fn typed_workspace_requires_either_a_pattern_or_files() -> TestResult {
    for (extra, named) in [
        (
            serde_json::json!({"paths": [], "files": true, "pattern": null}),
            "string",
        ),
        (
            serde_json::json!({"paths": [], "files": true, "hidden": true}),
            "hidden",
        ),
    ] {
        let error = serde_json::from_value::<WorkspaceInput>(extra).unwrap_err();
        assert!(error.to_string().contains(named), "{error}");
    }
    for (input, message) in [
        (
            serde_json::json!({"paths": ["src"]}),
            "rg: supply a pattern to search or set files to true to list paths",
        ),
        (
            serde_json::json!({"paths": [], "pattern": "", "files": true}),
            "rg: --files and pattern cannot be used together",
        ),
    ] {
        let input: WorkspaceInput = serde_json::from_value(input)?;
        let error = search(&input, &Tree::reference()?, Vec::new()).unwrap_err();
        assert_eq!(error.code().status().get(), 2);
        assert_eq!(error.to_string(), message);
    }
    Ok(())
}

#[test]
fn no_ignore_file_is_read() -> TestResult {
    let (out, _, status) = rg(&Tree::reference()?, &["needle", "."])?;
    assert_eq!(status, 0);
    assert!(out.starts_with("./docs/noeol.md:needle noeol\n"), "{out}");
    Ok(())
}

#[test]
fn a_late_nul_in_a_walked_file_prints_rg_warning_line_and_an_early_one_skips_it() -> TestResult {
    let mut late = b"needle first\n".to_vec();
    late.extend_from_slice(&[b'x'; 79]);
    late.push(b'\n');
    while late.len() < 70_014 {
        late.extend_from_slice(&[b'y'; 99]);
        late.push(b'\n');
    }
    late.truncate(70_014);
    late.extend_from_slice(b"\0needle after\n");
    let tree = Tree::new(&[
        ("w/early.txt", b"a\0b\nneedle early\n"),
        ("w/late.txt", &late),
        ("w/ok.txt", b"needle ok\n"),
    ]);
    let warning = "(found \"\\0\" byte around offset 70014)\n";
    assert_eq!(
        rg(&tree, &["needle", "w"])?,
        (
            format!(
                "w/late.txt:needle first\nw/late.txt: WARNING: stopped searching binary file after match {warning}w/ok.txt:needle ok\n"
            ),
            String::new(),
            0
        )
    );
    assert_eq!(
        rg(&tree, &["needle", "w/late.txt"])?,
        (
            format!("needle first\nbinary file matches {warning}"),
            String::new(),
            0
        )
    );
    assert_eq!(
        rg(&tree, &["needle", "w/early.txt"])?.0,
        "binary file matches (found \"\\0\" byte around offset 1)\n"
    );
    // ripgrep gives a walked file no count when it stops at a NUL byte, and a named file its whole one.
    for (words, expected, code) in [
        (&["-c", "needle", "w"][..], "w/ok.txt:1\n", 0),
        (&["-c", "needle", "w", "-g", "late.txt"], "", 1),
        (&["-c", "needle", "w/late.txt"], "2\n", 0),
    ] {
        let (out, _, status) = rg(&tree, words)?;
        assert_eq!((out.as_str(), status), (expected, code), "{words:?}");
    }
    Ok(())
}

#[test]
fn a_path_outside_the_pool_is_refused_with_status_two() -> TestResult {
    let (out, stderr, status) = rg(&Tree::reference()?, &["needle", "../x"])?;
    assert_eq!((out.as_str(), status), ("", 2));
    assert_eq!(stderr, "rg: ../x: invalid-path\n");
    Ok(())
}

#[test]
fn reads_stitch_across_host_slices() -> TestResult {
    let mut big = Vec::new();
    while big.len() < 262_100 {
        big.extend_from_slice(&[b'y'; 99]);
        big.push(b'\n');
    }
    let line = big.iter().filter(|&&byte| byte == b'\n').count() + 1;
    let needle = format!("some needle across the 256 KiB read {}", "q".repeat(60));
    assert!(big.len() < 262_144 && big.len() + needle.len() > 262_144);
    big.extend_from_slice(needle.as_bytes());
    big.extend_from_slice(b"\nz");
    let tree = Tree::new(&[("big/x.txt", &big)]);
    let (out, _, status) = rg(&tree, &["-n", "needle", "big"])?;
    assert_eq!(status, 0);
    assert_eq!(out, format!("big/x.txt:{line}:{needle}\n"));
    Ok(())
}

#[test]
fn a_long_line_is_searched_like_any_other() -> TestResult {
    let long = format!("y needle {}", "y".repeat(1_400_000));
    let file = format!("needle 1\n{long}\nneedle 3\n");
    let tree = Tree::new(&[("src/a.rb", b"needle a\n"), ("src/m.yml", file.as_bytes())]);
    let (out, stderr, status) = rg(&tree, &["-n", "needle", "src"])?;
    assert_eq!((stderr.as_str(), status), ("", 0));
    assert!(
        out == format!(
            "src/a.rb:1:needle a\nsrc/m.yml:1:needle 1\nsrc/m.yml:2:{long}\nsrc/m.yml:3:needle 3\n"
        )
    );
    assert_eq!(
        rg(&tree, &["absent", "src"])?,
        (String::new(), "\n".to_owned(), 1)
    );
    Ok(())
}

#[test]
fn a_file_over_the_search_limit_is_an_error_naming_it_and_the_walk_goes_on() -> TestResult {
    let mut long = vec![b'x'; 15_800_000];
    long.push(b'\n');
    let tree = Tree::new(&[("h/a.txt", &long), ("h/b.txt", b"needle\n")]);
    let (out, stderr, status) = rg(&tree, &["needle", "h"])?;
    assert_eq!((out.as_str(), status), ("h/b.txt:needle\n", 2));
    assert_eq!(
        stderr,
        "rg: h/a.txt: a line, the lines kept for -B or -C, or a -U file, exceeds the 15 MiB search limit; the rest of this file was not searched\n"
    );
    Ok(())
}

#[test]
fn context_prints_as_many_lines_each_side_as_asked() -> TestResult {
    let mut file = String::new();
    for number in 1..=601 {
        file.push_str(if number == 301 { "needle\n" } else { "other\n" });
    }
    let tree = Tree::new(&[("a.txt", file.as_bytes())]);
    for (flag, before, after) in [
        (["-C", "12"], 12, 12),
        (["-C", "200"], 200, 200),
        (["-B", "200"], 200, 0),
        (["-A", "200"], 0, 200),
    ] {
        let expected = (301 - before..=301 + after)
            .map(|number| match number {
                301 => "301:needle\n".to_owned(),
                _ => format!("{number}-other\n"),
            })
            .collect::<String>();
        assert_eq!(
            rg(&tree, &["-n", flag[0], flag[1], "needle", "a.txt"])?,
            (expected, String::new(), 0),
            "{flag:?}"
        );
    }
    Ok(())
}

#[test]
fn context_lines_over_the_search_limit_are_an_error_naming_them_and_the_walk_goes_on() -> TestResult
{
    let near = [vec![b'x'; 6_000_000], b"\n".to_vec()].concat();
    let tree = Tree::new(&[
        ("h/a.txt", &[near.repeat(3), b"needle\n".to_vec()].concat()),
        ("h/b.txt", b"needle\n"),
    ]);
    let (out, stderr, status) = rg(&tree, &["-C", "200", "needle", "h"])?;
    assert_eq!((out.as_str(), status), ("h/b.txt:needle\n", 2));
    assert_eq!(
        stderr,
        "rg: h/a.txt: a line, the lines kept for -B or -C, or a -U file, exceeds the 15 MiB search limit; the rest of this file was not searched\n"
    );
    Ok(())
}

#[test]
fn files_with_matches_under_invert_prints_each_path_once() -> TestResult {
    let mut big = b"{\n".to_vec();
    while big.len() < 200_000 {
        big.extend_from_slice(b"other line\n");
    }
    let tree = Tree::new(&[
        ("m/a.txt", b"{\nfoo\n"),
        ("m/b.txt", b"needle\n"),
        ("m/big.txt", &big),
    ]);
    for (words, expected) in [
        (&["-l", "-v", "needle", "m/a.txt"][..], "m/a.txt\n"),
        (&["-l", "-v", "needle", "m/big.txt"], "m/big.txt\n"),
        (&["-v", "-l", "needle", "m"], "m/a.txt\nm/big.txt\n"),
    ] {
        assert_eq!(
            rg(&tree, words)?,
            (expected.to_owned(), String::new(), 0),
            "{words:?}"
        );
    }
    Ok(())
}

#[test]
fn a_pattern_too_long_and_an_empty_path_are_each_named_with_status_two() -> TestResult {
    let long = "x".repeat(5_000);
    let too_long = "rg: the pattern is 5000 bytes; the most allowed is 4096\n";
    let empty_path = "rg: a PATH is empty; name a file or directory, or . for the workspace\n";
    for (words, expected) in [
        (&[long.as_str(), "src"][..], too_long.to_owned()),
        (&["needle", ""], empty_path.to_owned()),
        (&["needle", "src", ""], empty_path.to_owned()),
        (&[&long, ""], format!("{empty_path}{too_long}")),
    ] {
        assert_eq!(
            rg(&Tree::reference()?, words)?,
            (String::new(), expected, 2),
            "{words:?}"
        );
    }
    Ok(())
}

#[test]
fn typed_workspace_input_names_an_empty_path_list_and_counts_out_of_range() -> TestResult {
    let input: WorkspaceInput = serde_json::from_value(serde_json::json!({
        "paths": [], "pattern": "", "context": {"before": 0, "after": 201}, "max_results": 0,
    }))
    .unwrap();
    let mut out = Vec::new();
    let error = search(&input, &Tree::reference()?, &mut out).unwrap_err();
    assert!(out.is_empty());
    assert_eq!(error.code(), Code::INVALID_INPUT);
    assert_eq!(
        error.to_string(),
        "rg: paths is empty; it takes at least 1 path\nrg: context.after is 201; it takes 0 to 200\nrg: max_results is 0; it takes 1 to 1000"
    );
    Ok(())
}

#[test]
fn options_that_cannot_combine_are_a_usage_refusal_naming_both() -> TestResult {
    for (words, expected) in [
        (["-w", "-x"], "-w (word) and -x (line)"),
        (["-U", "-x"], "-U (multiline) and -x (line)"),
        (["-U", "-v"], "-U (multiline) and -v (invert)"),
    ] {
        assert_eq!(
            rg(&Tree::reference()?, &[words[0], words[1], "", "src"])?,
            (
                String::new(),
                format!("rg: {expected} cannot be used together\n"),
                2
            )
        );
    }
    Ok(())
}

#[test]
fn a_directory_or_file_a_glob_leaves_out_costs_no_workspace_call() -> TestResult {
    for (globs, left_out) in [
        (&["-g", "!node_modules"][..], "node_modules"),
        (&["-g", "!node_modules/"], "node_modules"),
        (&["-g", "*.rs", "-g", "!crates"], "crates"),
        (&["-g", "*.rs"], "src/notes.md"),
    ] {
        let tree = Counting(
            Tree::of(&serde_json::from_str(GLOBS_AND_COUNTS)?)?,
            RefCell::default(),
        );
        let (_, stderr, status) = rg(&tree, &[&["needle", "."], globs].concat())?;
        assert_eq!((stderr.as_str(), status), ("", 0));
        let calls = tree.1.into_inner();
        assert!(calls.contains(&"open src/a.rs".to_owned()), "{calls:?}");
        assert!(
            !calls.iter().any(|call| call.contains(left_out)),
            "{globs:?}: {calls:?}"
        );
    }
    Ok(())
}

#[test]
fn a_path_that_names_something_is_not_expanded() -> TestResult {
    let tree = Tree::new(&[
        ("[ab]", b"needle own\n"),
        ("a", b"needle a\n"),
        ("b*/x", b"needle own dir\n"),
        ("bc/x", b"needle bc\n"),
    ]);
    for (path, expected) in [
        ("[ab]", "needle own\n"),
        ("b*", "b*/x:needle own dir\n"),
        ("b?/x", "b*/x:needle own dir\nbc/x:needle bc\n"),
    ] {
        assert_eq!(
            rg(&tree, &["needle", path])?,
            (expected.to_owned(), String::new(), 0),
            "{path}"
        );
    }
    Ok(())
}

#[test]
fn a_failure_while_a_pattern_is_expanded_is_told() -> TestResult {
    struct Refusing(Tree);
    impl Pool for Refusing {
        type File = Vec<u8>;
        fn kind(&self, path: &str) -> Result<EntryKind, StorageError> {
            match path {
                "crates/c/README.md" => Err(failed(path, Failure::PermissionDenied)),
                _ => self.0.kind(path),
            }
        }
        fn open(&self, path: &str) -> Result<Vec<u8>, StorageError> {
            self.0.open(path)
        }
        fn read_at(&self, file: &Vec<u8>, offset: u64, max: u32) -> Result<Vec<u8>, StorageError> {
            self.0.read_at(file, offset, max)
        }
        fn list(&self, dir: &str, cursor: Option<&str>) -> Result<Listing, StorageError> {
            match dir {
                "src" => Err(failed(dir, Failure::Io)),
                _ => self.0.list(dir, cursor),
            }
        }
    }
    let tree = Refusing(Tree::of(&serde_json::from_str(GLOBS_AND_COUNTS)?)?);
    assert_eq!(
        rg(&tree, &["needle", "crates/*/README.md", "src/*.rs"])?,
        (
            "crates/a/README.md:needle crate\n".to_owned(),
            "rg: crates/c/README.md: permission-denied\nrg: src/: io\nrg: src/*.rs: not-found\n"
                .to_owned(),
            2
        )
    );
    Ok(())
}

#[test]
fn globs_past_a_limit_and_every_bad_glob_are_named_with_status_two() -> TestResult {
    let long = "x".repeat(1_025);
    let many = [["-g", "*.rs"]; 65].concat();
    for (globs, expected) in [
        (
            &["-g", &long][..],
            "rg: a -g GLOB is 1025 bytes; the most allowed is 1024\n",
        ),
        (&many, "rg: -g is given 65 times; the most allowed is 64\n"),
        (
            &["-g", "[", "-g", "*.rs", "-g", "{a"],
            "rg: error parsing glob '[': unclosed character class; missing ']'\nrg: error parsing glob '{a': unclosed alternate group; missing '}' (maybe escape '{' with '[{]'?)\n",
        ),
    ] {
        let words = [&["needle", "src"], globs].concat();
        assert_eq!(
            rg(&Tree::reference()?, &words)?,
            (String::new(), expected.to_owned(), 2)
        );
        // Piped text has no path to match, and a bad glob is still refused, as ripgrep does.
        let words = [&["needle"], globs].concat();
        let CommandRunOutcome::Failed { error } =
            provider::command::<RipgrepProvider>(&argv(&words), true)
        else {
            panic!("expected a refusal")
        };
        assert_eq!(
            (error.code.as_str(), format!("{}\n", error.message).as_str()),
            ("usage", expected)
        );
    }
    let most = [["-g", "*.rs"]; 64].concat();
    let longest = "x".repeat(1_024);
    for globs in [&most[..], &["-g", "*.rs", "-g", &longest]] {
        let words = [&["-l", "needle", "src"], globs].concat();
        assert_eq!(
            rg(&Tree::reference()?, &words)?.0,
            "src/B.rs\nsrc/a.rs\nsrc/sub/b.rs\n"
        );
    }
    Ok(())
}

#[test]
fn typed_input_that_asks_for_paths_and_a_count_is_refused_naming_both() -> TestResult {
    let input: WorkspaceInput = serde_json::from_value(serde_json::json!({
        "paths": ["src"], "pattern": "needle", "files_with_matches": true, "count": true,
    }))
    .unwrap();
    let error = search(&input, &Tree::reference()?, Vec::new()).unwrap_err();
    assert_eq!(error.code(), Code::USAGE);
    assert_eq!(
        error.to_string(),
        "rg: -l (files_with_matches) and -c (count) cannot be used together"
    );
    Ok(())
}
