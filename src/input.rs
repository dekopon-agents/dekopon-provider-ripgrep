use crate::error::{Refusal, SearchError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_PATTERN_BYTES: usize = 4_096;
pub(crate) const MAX_CONTEXT_LINES: usize = 200;
pub(crate) const DEFAULT_MAX_RESULTS: usize = 100;
pub(crate) const MAX_RESULTS: usize = 1_000;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SearchMode {
    #[default]
    Regex,
    Fixed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CaseMode {
    #[default]
    Sensitive,
    Insensitive,
    Smart,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
/// Both counts are required when context is supplied; defaults to zero lines on both sides.
pub(crate) struct Context {
    #[schemars(range(min = 0, max = 200))]
    pub(crate) before: usize,
    #[schemars(range(min = 0, max = 200))]
    pub(crate) after: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(
    description = "Search only piped stdin. No filesystem path or document input is accepted."
)]
pub struct SearchInput {
    /// One Rust-regex pattern or fixed literal, 0–4096 UTF-8 bytes. An empty pattern matches every line. PCRE2 look-around and backreferences are unsupported.
    #[schemars(length(min = 0, max = 4096))]
    pub(crate) pattern: String,
    #[serde(default)]
    pub(crate) mode: SearchMode,
    #[serde(default)]
    pub(crate) case: CaseMode,
    #[serde(default)]
    pub(crate) word: bool,
    #[serde(default)]
    pub(crate) line: bool,
    #[serde(default)]
    pub(crate) multiline: bool,
    #[serde(default)]
    pub(crate) invert: bool,
    #[serde(default)]
    pub(crate) context: Context,
    /// Stop after this many matches, counted as ripgrep -m counts them: matching lines, or under multiline possibly each occurrence (a match spanning lines counts once). Context lines never count.
    #[serde(default = "default_max_results")]
    #[schemars(range(min = 1, max = 1000))]
    pub(crate) max_results: usize,
    /// Prefix each line with its line number, as rg -n does.
    #[serde(default)]
    pub(crate) line_number: bool,
    /// Print `<stdin>` once if anything matches, instead of the lines, as rg -l does.
    #[serde(default)]
    pub(crate) files_with_matches: bool,
}
const fn default_max_results() -> usize {
    DEFAULT_MAX_RESULTS
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(
    description = "Search files and directories in the conversation's workspace by path, read-only. Paths name workspace entries; no file contents or documents are accepted."
)]
pub struct WorkspaceInput {
    /// Workspace paths searched in order: a file is searched, a directory is walked depth-first in byte order of name, skipping names that start with a dot.
    #[schemars(length(min = 1), inner(length(min = 1)))]
    pub(crate) paths: Vec<String>,
    /// One Rust-regex pattern or fixed literal, 0–4096 UTF-8 bytes. An empty pattern matches every line. PCRE2 look-around and backreferences are unsupported.
    #[schemars(length(min = 0, max = 4096))]
    pub(crate) pattern: String,
    #[serde(default)]
    pub(crate) mode: SearchMode,
    #[serde(default)]
    pub(crate) case: CaseMode,
    #[serde(default)]
    pub(crate) word: bool,
    #[serde(default)]
    pub(crate) line: bool,
    #[serde(default)]
    pub(crate) multiline: bool,
    #[serde(default)]
    pub(crate) invert: bool,
    #[serde(default)]
    pub(crate) context: Context,
    /// Stop each file after this many matches, counted as ripgrep -m counts them. No limit when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 1000))]
    pub(crate) max_results: Option<usize>,
    /// Prefix each line with its line number, as rg -n does.
    #[serde(default)]
    pub(crate) line_number: bool,
    /// Print each matching file's path once instead of its lines, as rg -l does.
    #[serde(default)]
    pub(crate) files_with_matches: bool,
}

pub(crate) struct Query<'a> {
    pub(crate) pattern: &'a str,
    pub(crate) mode: SearchMode,
    pub(crate) case: CaseMode,
    pub(crate) word: bool,
    pub(crate) line: bool,
    pub(crate) multiline: bool,
    pub(crate) invert: bool,
    pub(crate) context: Context,
    pub(crate) max_results: Option<usize>,
    pub(crate) line_number: bool,
    pub(crate) files_with_matches: bool,
}

impl SearchInput {
    pub(crate) fn query(&self) -> Result<Query<'_>, SearchError> {
        Query {
            pattern: &self.pattern,
            mode: self.mode,
            case: self.case,
            word: self.word,
            line: self.line,
            multiline: self.multiline,
            invert: self.invert,
            context: self.context,
            max_results: Some(self.max_results),
            line_number: self.line_number,
            files_with_matches: self.files_with_matches,
        }
        .validated(Vec::new())
    }
}

impl WorkspaceInput {
    pub(crate) fn query(&self) -> Result<Query<'_>, SearchError> {
        let mut refusals = Vec::new();
        if self.paths.is_empty() {
            refusals.push(Refusal::NoPaths);
        }
        if self.paths.iter().any(String::is_empty) {
            refusals.push(Refusal::EmptyPath);
        }
        Query {
            pattern: &self.pattern,
            mode: self.mode,
            case: self.case,
            word: self.word,
            line: self.line,
            multiline: self.multiline,
            invert: self.invert,
            context: self.context,
            max_results: self.max_results,
            line_number: self.line_number,
            files_with_matches: self.files_with_matches,
        }
        .validated(refusals)
    }
}

impl Query<'_> {
    fn validated(self, mut refusals: Vec<Refusal>) -> Result<Self, SearchError> {
        if self.pattern.len() > MAX_PATTERN_BYTES {
            refusals.push(Refusal::PatternTooLong {
                bytes: self.pattern.len(),
            });
        }
        for (side, lines) in [
            ("before", self.context.before),
            ("after", self.context.after),
        ] {
            if lines > MAX_CONTEXT_LINES {
                refusals.push(Refusal::Context { side, lines });
            }
        }
        if let Some(count) = self.max_results
            && !(1..=MAX_RESULTS).contains(&count)
        {
            refusals.push(Refusal::MaxResults { count });
        }
        for (clash, one, other) in [
            (self.word && self.line, "-w (word)", "-x (line)"),
            (self.multiline && self.line, "-U (multiline)", "-x (line)"),
            (
                self.multiline && self.invert,
                "-U (multiline)",
                "-v (invert)",
            ),
        ] {
            if clash {
                refusals.push(Refusal::Clash { one, other });
            }
        }
        if refusals.is_empty() {
            Ok(self)
        } else {
            Err(SearchError::refused(&refusals))
        }
    }
}
