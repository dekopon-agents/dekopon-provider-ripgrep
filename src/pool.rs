use crate::error::{self, SearchError};
use crate::glob::NamePattern;
use crate::input::WorkspaceInput;
use crate::search::Engine;
use dekopon_provider_sdk::provider::workspace::{EntryKind, Failure, File, Listing, StorageError};
use dekopon_provider_sdk::provider::{Storage, Workspace};
use grep_searcher::BinaryDetection;
use ignore::Match;
use ignore::overrides::Override;
use std::io::{self, Read, Write};

const READ_BYTES: u32 = 256 * 1024;
const LIST_ENTRIES: u32 = 1_024;

pub trait Pool {
    type File;
    fn kind(&self, path: &str) -> Result<EntryKind, StorageError>;
    fn open(&self, path: &str) -> Result<Self::File, StorageError>;
    fn read_at(
        &self,
        file: &Self::File,
        offset: u64,
        max_bytes: u32,
    ) -> Result<Vec<u8>, StorageError>;
    fn list(&self, dir: &str, cursor: Option<&str>) -> Result<Listing, StorageError>;
}

impl Pool for Storage<Workspace> {
    type File = File;
    fn kind(&self, path: &str) -> Result<EntryKind, StorageError> {
        self.stat(path)?
            .map(|stat| stat.kind)
            .ok_or_else(|| StorageError {
                path: path.to_owned(),
                failure: Failure::NotFound,
            })
    }
    fn open(&self, path: &str) -> Result<File, StorageError> {
        Self::open(self, path)
    }
    fn read_at(&self, file: &File, offset: u64, max_bytes: u32) -> Result<Vec<u8>, StorageError> {
        file.read_at(offset, max_bytes)
    }
    fn list(&self, dir: &str, cursor: Option<&str>) -> Result<Listing, StorageError> {
        Self::list(self, dir, cursor, LIST_ENTRIES)
    }
}

pub fn search<P: Pool, W: Write>(
    input: &WorkspaceInput,
    pool: &P,
    out: W,
) -> Result<(), SearchError> {
    let (query, globs) = input.query()?;
    let action = match query {
        Some(query) => Action::Search(Box::new(Engine::new(&query, out)?)),
        None => Action::Files(out),
    };
    let mut walk = Walk {
        pool,
        action,
        globs,
        many: false,
        matched: false,
        errors: Vec::new(),
    };
    if input.paths.is_empty() {
        walk.directory("", "").map_err(error::write_failed)?;
    }
    let mut paths = Vec::new();
    for path in &input.paths {
        paths.extend(walk.expand(path));
    }
    walk.many = paths.len() > 1;
    for path in &paths {
        walk.operand(path).map_err(error::write_failed)?;
    }
    if !walk.errors.is_empty() {
        Err(error::paths_failed(walk.errors))
    } else if walk.matched {
        Ok(())
    } else {
        Err(error::no_match())
    }
}

enum Action<W> {
    Search(Box<Engine<W>>),
    Files(W),
}

struct Walk<'a, P, W> {
    pool: &'a P,
    action: Action<W>,
    globs: Override,
    many: bool,
    matched: bool,
    errors: Vec<String>,
}

/// The workspace path that `shown` names.
fn lookup(shown: &str) -> String {
    shown
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect::<Vec<_>>()
        .join("/")
}

impl<P: Pool, W: Write> Walk<'_, P, W> {
    /// The paths Bash would pass for `path`: itself, or, when it names nothing and has a pattern in it,
    /// every path the pattern matches, in byte order.
    fn expand(&mut self, path: &str) -> Vec<String> {
        let as_typed = vec![path.to_owned()];
        let parts = path
            .split_inclusive('/')
            .map(|part| (part, NamePattern::parse(part.trim_end_matches('/'))))
            .collect::<Vec<_>>();
        if parts.iter().all(|(_, pattern)| pattern.is_none()) {
            return as_typed;
        }
        let Err(StorageError {
            failure: Failure::NotFound | Failure::NotADirectory | Failure::NameTooLong,
            ..
        }) = self.pool.kind(&lookup(path))
        else {
            return as_typed;
        };
        let mut found = vec![String::new()];
        let mut listed = false;
        for (part, pattern) in &parts {
            listed = pattern.is_some();
            if let Some(pattern) = pattern {
                let mut deeper = Vec::new();
                for dir in &found {
                    self.names(dir, pattern, part.ends_with('/'), &mut deeper);
                }
                found = deeper;
            } else {
                for path in &mut found {
                    path.push_str(part);
                }
            }
        }
        if !listed {
            found.retain(|path| self.exists(path));
        }
        found.sort_unstable();
        if found.is_empty() { as_typed } else { found }
    }

    /// Adds each name in `dir` that `pattern` matches; before a `/`, only the directories.
    fn names(&mut self, dir: &str, pattern: &NamePattern, slash: bool, found: &mut Vec<String>) {
        let lookup = lookup(dir);
        let mut cursor = None;
        loop {
            let page = match self.pool.list(&lookup, cursor.as_deref()) {
                Ok(page) => page,
                Err(error) => {
                    self.unless_absent(if dir.is_empty() { "." } else { dir }, &error.failure);
                    return;
                }
            };
            found.extend(
                page.entries
                    .iter()
                    .filter(|entry| !slash || entry.stat.kind == EntryKind::Directory)
                    .filter(|entry| pattern.matches(&entry.name))
                    .map(|entry| format!("{dir}{}{}", entry.name, if slash { "/" } else { "" })),
            );
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return,
            }
        }
    }

    fn exists(&mut self, path: &str) -> bool {
        match self.pool.kind(&lookup(path)) {
            Ok(EntryKind::File) => !path.ends_with('/'),
            Ok(EntryKind::Directory) => true,
            Err(error) => {
                self.unless_absent(path, &error.failure);
                false
            }
        }
    }

    /// While a pattern is expanded, a path that is not there is no match; any other failure is told.
    fn unless_absent(&mut self, shown: &str, failure: &Failure) {
        if !matches!(failure, Failure::NotFound | Failure::NotADirectory) {
            self.fail(shown, failure);
        }
    }

    fn operand(&mut self, shown: &str) -> io::Result<()> {
        let lookup = lookup(shown);
        if matches!(self.action, Action::Files(_)) {
            if shown == "-" {
                return self.file("<stdin>", &lookup, true);
            }
            match self.pool.kind(&lookup) {
                Ok(EntryKind::Directory) => return self.directory(shown, &lookup),
                Ok(EntryKind::File) => {}
                Err(error) => {
                    self.fail(shown, &error.failure);
                    return Ok(());
                }
            }
        }
        self.file(shown, &lookup, true)
    }

    fn directory(&mut self, shown: &str, lookup: &str) -> io::Result<()> {
        let mut cursor = None;
        loop {
            let page = match self.pool.list(lookup, cursor.as_deref()) {
                Ok(page) => page,
                Err(error) => {
                    self.fail(shown, &error.failure);
                    return Ok(());
                }
            };
            for entry in page.entries {
                let child_lookup = if lookup.is_empty() {
                    entry.name.clone()
                } else {
                    format!("{lookup}/{}", entry.name)
                };
                let is_dir = entry.stat.kind == EntryKind::Directory;
                match self.globs.matched(&child_lookup, is_dir) {
                    Match::Ignore(_) => continue,
                    Match::None if entry.name.starts_with('.') => continue,
                    Match::None | Match::Whitelist(_) => {}
                }
                let child = if shown.is_empty() || shown.ends_with('/') {
                    format!("{shown}{}", entry.name)
                } else {
                    format!("{shown}/{}", entry.name)
                };
                match entry.stat.kind {
                    EntryKind::Directory => self.directory(&child, &child_lookup)?,
                    EntryKind::File => self.file(&child, &child_lookup, false)?,
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(()),
            }
        }
    }

    fn file(&mut self, shown: &str, lookup: &str, operand: bool) -> io::Result<()> {
        let engine = match &mut self.action {
            Action::Files(out) => {
                writeln!(out, "{shown}")?;
                self.matched = true;
                return Ok(());
            }
            Action::Search(engine) => engine,
        };
        let file = match self.pool.open(lookup) {
            Ok(file) => file,
            Err(StorageError {
                failure: Failure::IsADirectory,
                ..
            }) if operand => {
                return self.directory(shown, lookup);
            }
            Err(error) => {
                self.fail(shown, &error.failure);
                return Ok(());
            }
        };
        let prefix = self.many || !operand;
        let binary = if operand {
            BinaryDetection::convert(0)
        } else {
            BinaryDetection::quit(0)
        };
        let reader = Reader {
            pool: self.pool,
            file,
            offset: 0,
            chunk: Vec::new(),
            at: 0,
            end: false,
        };
        match engine.search(shown, prefix, binary, reader) {
            Ok(matched) => self.matched |= matched,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Err(error),
            Err(error) => match error.get_ref().and_then(|inner| inner.downcast_ref()) {
                Some(StorageError { failure, .. }) => self.fail(shown, failure),
                None => self.errors.push(format!(
                    "rg: {shown}: a line, the lines kept for -B or -C, or a -U file, exceeds the 15 MiB search limit; the rest of this file was not searched"
                )),
            },
        }
        Ok(())
    }

    fn fail(&mut self, shown: &str, failure: &Failure) {
        let failure = match failure {
            Failure::NotFound => "not-found",
            Failure::AlreadyExists => "already-exists",
            Failure::InvalidPath => "invalid-path",
            Failure::NameTooLong => "name-too-long",
            Failure::NotADirectory => "not-a-directory",
            Failure::IsADirectory => "is-a-directory",
            Failure::NotEmpty => "not-empty",
            Failure::PermissionDenied => "permission-denied",
            Failure::QuotaExceeded(_) => "quota-exceeded",
            Failure::Closed => "closed",
            Failure::Changed => "changed",
            Failure::Io => "io",
        };
        let shown = if shown.is_empty() { "." } else { shown };
        self.errors.push(format!("rg: {shown}: {failure}"));
    }
}

struct Reader<'a, P: Pool> {
    pool: &'a P,
    file: P::File,
    offset: u64,
    chunk: Vec<u8>,
    at: usize,
    end: bool,
}

impl<P: Pool> Read for Reader<'_, P> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() && !self.end {
            if self.at == self.chunk.len() {
                self.chunk = self
                    .pool
                    .read_at(&self.file, self.offset, READ_BYTES)
                    .map_err(io::Error::other)?;
                self.at = 0;
                self.offset += self.chunk.len() as u64;
                self.end = self.chunk.is_empty();
                continue;
            }
            let n = (buf.len() - filled).min(self.chunk.len() - self.at);
            buf[filled..filled + n].copy_from_slice(&self.chunk[self.at..self.at + n]);
            filled += n;
            self.at += n;
        }
        Ok(filled)
    }
}
