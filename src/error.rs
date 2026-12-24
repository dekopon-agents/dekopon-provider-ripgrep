use std::borrow::Cow;
use std::fmt;

use dekopon_provider_sdk::provider::{Code, Failure};

/// Local search failure; no sensitive input is included in its diagnostics.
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

pub(crate) fn invalid_input() -> SearchError {
    SearchError {
        code: Code::INVALID_INPUT,
        message: Cow::Borrowed("input does not match the closed schema or option limits"),
    }
}

pub(crate) fn invalid_options() -> SearchError {
    SearchError {
        code: Code::USAGE,
        message: Cow::Borrowed("the requested search option combination is not supported"),
    }
}

pub(crate) fn invalid_pattern() -> SearchError {
    SearchError {
        code: Code::USAGE,
        message: Cow::Borrowed(
            "pattern is invalid or exceeds the configured regex complexity limits",
        ),
    }
}

pub(crate) fn no_input() -> SearchError {
    SearchError {
        code: Code::USAGE,
        message: Cow::Borrowed("rg requires nonempty piped stdin"),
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

pub(crate) fn paths_failed(errors: Vec<String>) -> SearchError {
    SearchError {
        code: Code::new("search-failed").exiting(2),
        message: Cow::Owned(errors.join("\n")),
    }
}
