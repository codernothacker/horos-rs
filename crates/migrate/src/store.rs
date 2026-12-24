//! Copying and hashing, without ever writing to the source.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result, UseSign};

/// The database. Core Data calls it by this name in every version.
const DATABASE: &str = "Database.sql";
/// Needed to read what is not in the main file yet. A `-shm` is only an index of the
/// `-wal`, and SQLite makes a new one for the copy.
const SIDE_FILES: [&str; 2] = ["-wal", "-journal"];

pub(crate) type Hash = [u8; 32];

fn copy_and_hash(from: &mut impl Read, mut to: Option<&mut File>) -> io::Result<Hash> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 18];
    loop {
        let n = match from.read(&mut buffer) {
            Ok(0) => return Ok(hash.finalize().into()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hash.update(&buffer[..n]);
        if let Some(to) = &mut to {
            to.write_all(&buffer[..n])?;
        }
    }
}

pub(crate) fn hash_file(path: &Path) -> io::Result<Hash> {
    copy_and_hash(&mut File::open(path)?, None)
}

/// Copies to a new file and flushes it.
pub(crate) fn copy_file(from: &Path, to: &Path) -> io::Result<Hash> {
    let mut source = File::open(from)?;
    let mut target = OpenOptions::new().write(true).create_new(true).open(to)?;
    let hash = copy_and_hash(&mut source, Some(&mut target))?;
    target.sync_all()?;
    Ok(hash)
}

/// A folder of our own that is removed in the end.
pub(crate) struct TempFolder(PathBuf);

impl TempFolder {
    const NAME: &str = "temp-";

    pub fn new(parent: &Path) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(parent)?;
        let own = format!("{}{}-", Self::NAME, std::process::id());
        // Left by a crash. They hold patient data.
        for entry in parent.read_dir()?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(Self::NAME) && !name.starts_with(&own) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        loop {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{own}{n}"));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                // Of a process that had our number.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn beside(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The files of the database with their hashes. `None` when there is no such file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct State(Vec<Option<Hash>>);

pub(crate) struct DatabaseFile(pub PathBuf);

impl DatabaseFile {
    pub fn file_name() -> &'static str {
        DATABASE
    }

    fn files(&self) -> Vec<PathBuf> {
        let side = SIDE_FILES.iter().map(|s| beside(&self.0, s));
        std::iter::once(self.0.clone()).chain(side).collect()
    }

    pub fn state(&self) -> io::Result<State> {
        let hash = |path: PathBuf| match hash_file(&path) {
            Ok(hash) => Ok(Some(hash)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        };
        self.files()
            .into_iter()
            .map(hash)
            .collect::<io::Result<_>>()
            .map(State)
    }

    /// Why Horos could be using it. A `-wal` can be there without that.
    pub fn signs_of_use(&self) -> Vec<UseSign> {
        let mut signs = Vec::new();
        let exists = |suffix| beside(&self.0, suffix).symlink_metadata().is_ok();
        if exists("-wal") || exists("-shm") || exists("-journal") {
            signs.push(UseSign::OpenJournal);
        }
        if self.0.with_file_name("Loading").symlink_metadata().is_ok() {
            signs.push(UseSign::Loading);
        }
        if is_locked(&self.0) {
            signs.push(UseSign::Locked);
        }
        signs
    }

    /// Copies all files to a folder and gives the path of the copy.
    pub fn copy_to(&self, folder: &Path) -> Result<(PathBuf, State)> {
        let copy = folder.join(DATABASE);
        let mut state = Vec::new();
        let targets = SIDE_FILES.iter().map(|s| beside(&copy, s));
        let targets = std::iter::once(copy.clone()).chain(targets);
        for (from, to) in self.files().iter().zip(targets) {
            state.push(match copy_file(from, &to) {
                Ok(hash) => Some(hash),
                Err(e) if e.kind() == io::ErrorKind::NotFound && !to.exists() => None,
                Err(e) => return Err(Error::io("copy the database")(e)),
            });
        }
        let state = State(state);
        // The files belong together only when none of them changed meanwhile.
        match self.state() {
            Ok(now) if now == state => Ok((copy, state)),
            Ok(_) => Err(Error::Changed),
            Err(e) => Err(Error::io("read the database")(e)),
        }
    }
}

/// Whether another program has the file open for writing.
#[cfg(windows)]
fn is_locked(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let opened = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path);
    matches!(opened, Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
}

#[cfg(not(windows))]
fn is_locked(_: &Path) -> bool {
    false
}
