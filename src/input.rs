use crate::error::{Refusal, SearchError};
use crate::glob;
use ignore::overrides::Override;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_PATTERN_BYTES: usize = 4_096;
pub(crate) const MAX_CONTEXT_LINES: usize = 200;
pub(crate) const MAX_RESULTS: usize = 1_000;
pub(crate) const MAX_GLOBS: usize = 64;
pub(crate) const MAX_GLOB_BYTES: usize = 1_024;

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
    /// Stop after this many matches, counted as ripgrep -m counts them: matching lines, or under multiline possibly each occurrence (a match spanning lines counts once). Context lines never count. No limit when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 1000))]
    pub(crate) max_results: Option<usize>,
    /// Prefix each line with its line number, as rg -n does.
    #[serde(default)]
    pub(crate) line_number: bool,
    /// Print `<stdin>` once if anything matches, instead of the lines, as rg -l does.
    #[serde(default)]
    pub(crate) files_with_matches: bool,
    /// Print how many lines match instead of the lines, as rg -c does; nothing when none does. Not with `files_with_matches`.
    #[serde(default)]
    pub(crate) count: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(
    description = "Search or list files and directories in the conversation's workspace by path, read-only. Paths name workspace entries; no file contents or documents are accepted."
)]
pub struct WorkspaceInput {
    /// Workspace paths searched in order: a file is searched, a directory is walked depth-first in byte order of name, skipping names that start with a dot. A path with `*`, `?` or `[…]` that names nothing is expanded as Bash does it, one level for each `/`.
    /// An empty array lists the workspace root with `files`. A search requires at least one path.
    #[schemars(inner(length(min = 1)))]
    pub(crate) paths: Vec<String>,
    /// List paths without reading file contents, as rg --files does. Omit the pattern.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) files: bool,
    /// Required for search. One Rust-regex pattern or fixed literal, 0–4096 UTF-8 bytes. An empty pattern matches every line. PCRE2 look-around and backreferences are unsupported.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "supplied_pattern"
    )]
    #[schemars(with = "String", length(min = 0, max = 4096))]
    pub(crate) pattern: Option<String>,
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
    /// Print how many lines match in each file that has any, instead of the lines, as rg -c does. Not with `files_with_matches`.
    #[serde(default)]
    pub(crate) count: bool,
    /// Which files a directory walk searches, as rg -g does: a glob includes, one after `!` leaves out, and the last that matches wins. Matched from the workspace root; one without `/` matches a name at any depth. At most 64, each up to 1024 bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 64), inner(length(max = 1024)))]
    pub(crate) globs: Vec<String>,
}

// A listing omits the field. A supplied pattern must be a string, even when empty.
fn supplied_pattern<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

/// What is printed for the lines that match.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Output {
    Lines,
    Paths,
    Count,
}

impl Output {
    fn new(files_with_matches: bool, count: bool, refusals: &mut Vec<Refusal>) -> Self {
        match (files_with_matches, count) {
            (false, false) => Self::Lines,
            (true, false) => Self::Paths,
            (false, true) => Self::Count,
            (true, true) => {
                refusals.push(Refusal::Clash {
                    one: "-l (files_with_matches)",
                    other: "-c (count)",
                });
                Self::Count
            }
        }
    }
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
    pub(crate) output: Output,
}

impl SearchInput {
    pub(crate) fn query(&self) -> Result<Query<'_>, SearchError> {
        let mut refusals = Vec::new();
        let output = Output::new(self.files_with_matches, self.count, &mut refusals);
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
            output,
        }
        .validated(refusals)
    }
}

impl WorkspaceInput {
    pub(crate) fn query(&self) -> Result<(Option<Query<'_>>, Override), SearchError> {
        let mut refusals = Vec::new();
        if !self.files && self.paths.is_empty() {
            refusals.push(Refusal::NoPaths);
        }
        if self.paths.iter().any(String::is_empty) {
            refusals.push(Refusal::EmptyPath);
        }
        let output = Output::new(self.files_with_matches, self.count, &mut refusals);
        let globs = glob::overrides(&self.globs, &mut refusals);
        if self.files {
            for (clash, other) in [
                (self.pattern.is_some(), "pattern"),
                (self.files_with_matches, "-l (files_with_matches)"),
                (self.count, "-c (count)"),
            ] {
                if clash {
                    refusals.push(Refusal::Clash {
                        one: "--files",
                        other,
                    });
                }
            }
            return if refusals.is_empty() {
                Ok((None, globs))
            } else {
                Err(SearchError::refused(&refusals))
            };
        }
        let Some(pattern) = &self.pattern else {
            refusals.push(Refusal::NoPattern);
            return Err(SearchError::refused(&refusals));
        };
        let query = Query {
            pattern,
            mode: self.mode,
            case: self.case,
            word: self.word,
            line: self.line,
            multiline: self.multiline,
            invert: self.invert,
            context: self.context,
            max_results: self.max_results,
            line_number: self.line_number,
            output,
        }
        .validated(refusals)?;
        Ok((Some(query), globs))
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
