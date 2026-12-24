use crate::error::{self, SearchError};
use crate::input::WorkspaceInput;
use crate::search::Engine;
use dekopon_provider_sdk::provider::workspace::{EntryKind, Failure, File, Listing, StorageError};
use dekopon_provider_sdk::provider::{Storage, Workspace};
use grep_searcher::BinaryDetection;
use std::io::{self, Read, Write};

const READ_BYTES: u32 = 256 * 1024;
const LIST_ENTRIES: u32 = 1_024;

pub trait Pool {
    type File;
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
    let query = input.query()?;
    let mut walk = Walk {
        pool,
        engine: Engine::new(&query, out)?,
        many: input.paths.len() > 1,
        matched: false,
        errors: Vec::new(),
    };
    for path in &input.paths {
        walk.operand(path).map_err(|_| error::search_failed())?;
    }
    if !walk.errors.is_empty() {
        Err(error::paths_failed(walk.errors))
    } else if walk.matched {
        Ok(())
    } else {
        Err(error::no_match())
    }
}

struct Walk<'a, P, W> {
    pool: &'a P,
    engine: Engine<W>,
    many: bool,
    matched: bool,
    errors: Vec<String>,
}

impl<P: Pool, W: Write> Walk<'_, P, W> {
    fn operand(&mut self, shown: &str) -> io::Result<()> {
        let lookup = shown
            .split('/')
            .filter(|part| !matches!(*part, "" | "."))
            .collect::<Vec<_>>()
            .join("/");
        match self.pool.open(&lookup) {
            Ok(file) => self.file(shown, self.many, BinaryDetection::convert(0), file),
            Err(StorageError {
                failure: Failure::IsADirectory,
                ..
            }) => self.directory(shown, &lookup),
            Err(error) => {
                self.fail(shown, &error.failure);
                Ok(())
            }
        }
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
                if entry.name.starts_with('.') {
                    continue;
                }
                let child = if shown.ends_with('/') {
                    format!("{shown}{}", entry.name)
                } else {
                    format!("{shown}/{}", entry.name)
                };
                let child_lookup = if lookup.is_empty() {
                    entry.name
                } else {
                    format!("{lookup}/{}", entry.name)
                };
                match entry.stat.kind {
                    EntryKind::Directory => self.directory(&child, &child_lookup)?,
                    EntryKind::File => match self.pool.open(&child_lookup) {
                        Ok(file) => self.file(&child, true, BinaryDetection::quit(0), file)?,
                        Err(error) => self.fail(&child, &error.failure),
                    },
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(()),
            }
        }
    }

    fn file(
        &mut self,
        shown: &str,
        prefix: bool,
        binary: BinaryDetection,
        file: P::File,
    ) -> io::Result<()> {
        let reader = Reader {
            pool: self.pool,
            file,
            offset: 0,
            chunk: Vec::new(),
            at: 0,
            end: false,
        };
        match self.engine.search(shown, prefix, binary, reader) {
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
