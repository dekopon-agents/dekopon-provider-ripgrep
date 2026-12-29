use std::borrow::Cow;
use std::fmt;

use dekopon_provider_sdk::provider::{Code, Failure};

use crate::input::{MAX_CONTEXT_LINES, MAX_GLOB_BYTES, MAX_GLOBS, MAX_PATTERN_BYTES, MAX_RESULTS};
use crate::search::{REGEX_NEST_LIMIT, REGEX_PROGRAM_BYTES};

/// Local search failure. Its message may name a path or a glob, never the pattern or searched text.
#[derive(Debug)]
pub struct SearchError {
    code: Code,
    message: Cow<'static, str>,
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Failure for SearchError {
    fn code(&self) -> Code {
        self.code
    }
}

/// One part of the input that is refused. It carries sizes and names, and a glob that does not parse,
/// never the pattern or a path.
pub(crate) enum Refusal {
    PatternTooLong {
        bytes: usize,
    },
    NoPattern,
    NoPaths,
    EmptyPath,
    Context {
        side: &'static str,
        lines: usize,
    },
    MaxResults {
        count: usize,
    },
    TooManyGlobs {
        count: usize,
    },
    GlobTooLong {
        bytes: usize,
    },
    Glob(ignore::Error),
    Clash {
        one: &'static str,
        other: &'static str,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PatternTooLong { bytes } => write!(
                f,
                "rg: the pattern is {bytes} bytes; the most allowed is {MAX_PATTERN_BYTES}"
            ),
            Self::NoPattern => {
                f.write_str("rg: supply a pattern to search or set files to true to list paths")
            }
            Self::NoPaths => f.write_str("rg: paths is empty; it takes at least 1 path"),
            Self::EmptyPath => {
                f.write_str("rg: a PATH is empty; name a file or directory, or . for the workspace")
            }
            Self::Context { side, lines } => write!(
                f,
                "rg: context.{side} is {lines}; it takes 0 to {MAX_CONTEXT_LINES}"
            ),
            Self::MaxResults { count } => {
                write!(f, "rg: max_results is {count}; it takes 1 to {MAX_RESULTS}")
            }
            Self::TooManyGlobs { count } => write!(
                f,
                "rg: -g is given {count} times; the most allowed is {MAX_GLOBS}"
            ),
            Self::GlobTooLong { bytes } => write!(
                f,
                "rg: a -g GLOB is {bytes} bytes; the most allowed is {MAX_GLOB_BYTES}"
            ),
            Self::Glob(error) => write!(f, "rg: {error}"),
            Self::Clash { one, other } => {
                write!(f, "rg: {one} and {other} cannot be used together")
            }
        }
    }
}

impl SearchError {
    /// Every refused part, one sentence a line.
    pub(crate) fn refused(refusals: &[Refusal]) -> Self {
        let only_clashes = refusals
            .iter()
            .all(|refusal| matches!(refusal, Refusal::Clash { .. }));
        Self {
            code: if only_clashes {
                Code::USAGE
            } else {
                Code::INVALID_INPUT
            },
            message: Cow::Owned(
                refusals
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        }
    }
}

pub(crate) fn invalid_pattern() -> SearchError {
    SearchError {
        code: Code::USAGE,
        message: Cow::Owned(format!(
            "rg: the pattern is not valid Rust regex syntax, matches a newline without -U, nests deeper than {REGEX_NEST_LIMIT} levels, or compiles to more than {} MiB",
            REGEX_PROGRAM_BYTES / (1024 * 1024)
        )),
    }
}

pub(crate) fn no_input() -> SearchError {
    SearchError {
        code: Code::USAGE,
        message: Cow::Borrowed("rg requires piped stdin"),
    }
}

pub(crate) fn no_match() -> SearchError {
    SearchError {
        code: Code::new("no-match"),
        message: Cow::Borrowed(""),
    }
}

pub(crate) fn search_failed() -> SearchError {
    SearchError {
        code: Code::new("search-failed").exiting(2),
        message: Cow::Borrowed(
            "search failed: a line, the lines kept for -B or -C, or -U input, exceeds the 15 MiB search limit, or a reader failed; the rest of the input was not searched",
        ),
    }
}

pub(crate) fn write_failed(error: std::io::Error) -> SearchError {
    SearchError {
        code: Code::new("search-failed").exiting(2),
        message: Cow::Owned(format!("rg: cannot write output: {error}")),
    }
}

pub(crate) fn paths_failed(errors: Vec<String>) -> SearchError {
    SearchError {
        code: Code::new("search-failed").exiting(2),
        message: Cow::Owned(errors.join("\n")),
    }
}
