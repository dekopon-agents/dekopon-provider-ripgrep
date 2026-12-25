//! The `-g` globs, and the patterns in a `PATH`.

use crate::error::Refusal;
use crate::input::{MAX_GLOB_BYTES, MAX_GLOBS};
use ignore::overrides::{Override, OverrideBuilder};

/// ripgrep's own matcher for `-g`, over paths from the workspace root. Every glob it refuses is added
/// to `refusals`.
pub(crate) fn overrides(globs: &[String], refusals: &mut Vec<Refusal>) -> Override {
    if globs.len() > MAX_GLOBS {
        refusals.push(Refusal::TooManyGlobs { count: globs.len() });
    }
    let mut builder = OverrideBuilder::new("");
    for glob in globs {
        if glob.len() > MAX_GLOB_BYTES {
            refusals.push(Refusal::GlobTooLong { bytes: glob.len() });
        } else if let Err(error) = builder.add(glob) {
            refusals.push(Refusal::Glob(error));
        }
    }
    if !refusals.is_empty() {
        return Override::empty();
    }
    builder.build().unwrap_or_else(|error| {
        refusals.push(Refusal::Glob(error));
        Override::empty()
    })
}

/// One name of a `PATH`, between slashes, with a Bash pattern in it.
#[derive(Debug)]
pub(crate) struct NamePattern(Vec<Part>);

#[derive(Debug)]
enum Part {
    /// `*`
    Any,
    /// `?`
    One,
    /// `[…]`
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
    Char(char),
}

impl NamePattern {
    /// `None` when `text` has no `*`, `?` or `[…]`, so that it names only itself.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            rest = &rest[first.len_utf8()..];
            parts.push(match first {
                '*' => Part::Any,
                '?' => Part::One,
                '[' => match class(rest) {
                    Some((class, after)) => {
                        rest = after;
                        class
                    }
                    None => Part::Char('['),
                },
                other => Part::Char(other),
            });
        }
        parts
            .iter()
            .any(|part| !matches!(part, Part::Char(_)))
            .then_some(Self(parts))
    }

    /// As in Bash, only a pattern that starts with a dot matches a name that does.
    pub(crate) fn matches(&self, name: &str) -> bool {
        let Self(parts) = self;
        if name.starts_with('.') && !matches!(parts.first(), Some(Part::Char('.'))) {
            return false;
        }
        let name = name.chars().collect::<Vec<_>>();
        let (mut part, mut at) = (0, 0);
        // Where to go on when a part does not match: after the last `*`, which takes one more.
        let mut star = None;
        while at < name.len() {
            match parts.get(part) {
                Some(Part::Any) => {
                    part += 1;
                    star = Some((part, at));
                }
                Some(one) if one.takes(name[at]) => {
                    part += 1;
                    at += 1;
                }
                _ => {
                    let Some((after, from)) = star else {
                        return false;
                    };
                    part = after;
                    at = from + 1;
                    star = Some((after, at));
                }
            }
        }
        parts[part..].iter().all(|part| matches!(part, Part::Any))
    }
}

impl Part {
    fn takes(&self, c: char) -> bool {
        match self {
            Self::Any | Self::One => true,
            Self::Class { negated, ranges } => {
                ranges.iter().any(|&(from, to)| (from..=to).contains(&c)) != *negated
            }
            Self::Char(own) => *own == c,
        }
    }
}

/// The class after a `[` and what follows its `]`; `None` when it is not closed.
fn class(text: &str) -> Option<(Part, &str)> {
    let inner = text.strip_prefix(['!', '^']);
    let negated = inner.is_some();
    let inner = inner.unwrap_or(text);
    // A `]` that comes first is one of the characters.
    let first = inner.chars().next()?.len_utf8();
    let end = first + inner[first..].find(']')?;
    let mut ranges = Vec::new();
    let mut chars = inner[..end].chars();
    while let Some(from) = chars.next() {
        let mut ahead = chars.clone();
        let to = match (ahead.next(), ahead.next()) {
            (Some('-'), Some(to)) => {
                chars = ahead;
                to
            }
            _ => from,
        };
        ranges.push((from, to));
    }
    Some((Part::Class { negated, ranges }, &inner[end + 1..]))
}

#[cfg(test)]
mod tests {
    use super::NamePattern;

    const NAMES: [&str; 12] = [
        "1", "[a", "[id]", "]", "a", "a-b", "a]", "ab", "abab.rs", "b", "é", ".a",
    ];

    /// What Bash 5.3 expands each pattern to in a directory of those files.
    #[test]
    fn a_name_matches_as_in_bash() {
        for (pattern, expected) in [
            ("*", &NAMES[..11]),
            ("a*b*", &["a-b", "ab", "abab.rs"]),
            ("*ab.rs", &["abab.rs"]),
            ("a**b", &["a-b", "ab"]),
            ("?", &["1", "]", "a", "b", "é"]),
            ("[ab]", &["a", "b"]),
            ("[!ab]", &["1", "]", "é"]),
            ("[^a-z]", &["1", "]", "é"]),
            ("[]a]", &["]", "a"]),
            ("[!]a]", &["1", "b", "é"]),
            ("a[b-]*", &["a-b", "ab", "abab.rs"]),
            ("[*", &["[a", "[id]"]),
            ("a[]*", &[]),
            ("?a", &["[a"]),
            (".*", &[".a"]),
            ("[.]a", &[]),
        ] {
            let parsed = NamePattern::parse(pattern).expect("a pattern");
            let found = NAMES
                .into_iter()
                .filter(|name| parsed.matches(name))
                .collect::<Vec<_>>();
            assert_eq!(found, expected, "{pattern}");
        }
        for text in ["", "a.rs", "[id", "a]", "{a,b}", "[]", "[!]"] {
            assert!(NamePattern::parse(text).is_none(), "{text}");
        }
    }
}
