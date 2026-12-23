//! The open library: folders, connections and the steps that keep files and
//! rows consistent. See `schema.rs` for the journal.
//!
//! ```text
//! library.sqlite        database
//! library.lock          held while the library is open
//! files/<shard>/<id>.dcm    copies made by the library
//! thumbs/<shard>/<id>-<frame>.png
//! tmp/                  copies in progress, emptied on opening
//! incoming/             watched
//! quarantine/<id>.dcm   files that could not be imported
//! ```

use std::collections::{BTreeSet, HashSet};
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};

use crate::error::{Error, Result, is_disk_full};
use crate::fs::FileSystem;
use crate::import::FileProblem;
use crate::model::*;
use crate::parse::Parsed;
use crate::store::{self, Existing, Touched};
use crate::{parse, schema};

/// Ids written to the journal at once, to save a commit per file.
const RESERVE: usize = 64;

/// A panic elsewhere rolls its transaction back, so the state is sound.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn now() -> UnixTime {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs() as i64)
}

/// Full path with links resolved. On Windows this is the `\\?\` form, which
/// has no length limit and no reserved names.
pub(crate) fn full_path(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            // Some virtual drives on Windows cannot be resolved.
            let path = std::path::absolute(path)?;
            path.metadata()?;
            Ok(path)
        }
        other => other,
    }
}

/// Tells whether a file has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Stamp {
    pub fn of(path: &Path) -> io::Result<Self> {
        let meta = path.metadata()?;
        Ok(Self {
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Copy,
    Index,
    /// Copy, then delete the source.
    Take,
}

/// A file that is parsed and, unless indexed, copied.
pub(crate) struct Prepared {
    pub source: PathBuf,
    stamp: Stamp,
    file: Box<Parsed>,
    id: ImageId,
    /// For files indexed in place.
    path: Option<String>,
}

pub(crate) enum Step {
    Ready(Prepared),
    Duplicate {
        image: ImageId,
        study: StudyId,
        stamp: Stamp,
    },
}

pub(crate) enum Refusal {
    File(FileProblem),
    Stop(Error),
}

impl From<Error> for Refusal {
    fn from(e: Error) -> Self {
        Self::Stop(e)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recorded {
    Imported,
    Duplicate,
    Restored,
}

#[derive(Default)]
struct Ids {
    free: Vec<ImageId>,
    /// In the journal, but not to be cleaned up: free or being imported.
    active: HashSet<ImageId>,
}

pub(crate) struct Inner {
    pub root: PathBuf,
    db: Mutex<Connection>,
    /// Queries do not wait for imports.
    reader: Mutex<Connection>,
    fs: Box<dyn FileSystem>,
    ids: Mutex<Ids>,
    /// Sources being imported, so that the watch and the network receiver do
    /// not take the same file.
    claims: Mutex<HashSet<PathBuf>>,
    /// Last, so that it is released after the database is closed.
    _lock: File,
}

pub(crate) struct Claim<'a> {
    library: &'a Inner,
    path: &'a Path,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        lock(&self.library.claims).remove(self.path);
    }
}

impl Inner {
    pub fn open(root: &Path, fs: Box<dyn FileSystem>) -> Result<Self> {
        let action = "create the library folder";
        fs.create_dir(root).map_err(Error::io(action))?;
        let root = full_path(root).map_err(Error::io(action))?;
        for folder in ["files", "thumbs", "tmp", "incoming", "quarantine"] {
            fs.create_dir(&root.join(folder))
                .map_err(Error::io(action))?;
        }
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("library.lock"))
            .map_err(Error::io("open the lock file"))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Error::InUse),
            Err(TryLockError::Error(e)) => return Err(Error::io("lock the library")(e)),
        }
        let path = root.join("library.sqlite");
        let mut db = Connection::open(&path)?;
        schema::configure(&db)?;
        schema::migrate(&mut db)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let reader = Connection::open_with_flags(&path, flags)?;
        reader.busy_timeout(std::time::Duration::from_secs(5))?;
        reader.set_prepared_statement_cache_capacity(64);
        let library = Self {
            root,
            db: Mutex::new(db),
            reader: Mutex::new(reader),
            fs,
            ids: Mutex::default(),
            claims: Mutex::default(),
            _lock: file,
        };
        library.recover()?;
        Ok(library)
    }

    /// Clean up after a crash. Nobody else uses the library yet.
    fn recover(&self) -> Result<()> {
        // Nothing in here is the only copy of anything.
        if let Ok(files) = self.root.join("tmp").read_dir() {
            for file in files.flatten() {
                let _ = self.fs.remove(&file.path());
            }
        }
        self.sweep()?;
        // Rows whose file never arrived: it is still in the incoming folder.
        let missing: Vec<QuarantineId> = {
            let db = self.read();
            let mut ids = db.prepare("SELECT id FROM quarantine")?;
            let ids = ids.query_map([], |r| r.get(0))?;
            ids.collect::<rusqlite::Result<Vec<_>>>()?
        }
        .into_iter()
        .filter(|id| matches!(self.quarantine_path(*id).try_exists(), Ok(false)))
        .collect();
        self.write(|tx| {
            for id in missing {
                tx.execute("DELETE FROM quarantine WHERE id = ?1", [id])?;
            }
            Ok(())
        })
    }

    pub fn read(&self) -> MutexGuard<'_, Connection> {
        lock(&self.reader)
    }

    /// Run in one transaction, which is undone on an error.
    pub fn write<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut db = lock(&self.db);
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    fn shard(&self, kind: &str, id: ImageId) -> PathBuf {
        self.root.join(kind).join(format!("{:04x}", id.0 >> 10))
    }

    pub fn file_path(&self, id: ImageId) -> PathBuf {
        self.shard("files", id).join(format!("{:010x}.dcm", id.0))
    }

    pub fn thumbnail_path(&self, id: ImageId, frame: u32) -> PathBuf {
        self.shard("thumbs", id)
            .join(format!("{:010x}-{frame}.png", id.0))
    }

    pub fn quarantine_path(&self, id: QuarantineId) -> PathBuf {
        self.root
            .join("quarantine")
            .join(format!("{:08x}.dcm", id.0))
    }

    fn temp_path(&self, name: &str) -> PathBuf {
        self.root.join("tmp").join(name)
    }

    /// A copy in progress.
    fn part_path(&self, id: ImageId) -> PathBuf {
        self.temp_path(&format!("{:010x}.part", id.0))
    }

    /// Write a small file that may be lost, but is never seen half written.
    pub fn write_cache(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = self.temp_path(&format!("cache-{n}"));
        std::fs::write(&temp, bytes)?;
        if let Some(folder) = path.parent() {
            self.fs.create_dir(folder)?;
        }
        self.fs.rename(&temp, path)
    }

    // Journal

    fn take_id(&self) -> Result<ImageId> {
        // `ids` before `db`, here and everywhere.
        let mut ids = lock(&self.ids);
        if ids.free.is_empty() {
            let new = self.write(|tx| {
                let mut insert = tx.prepare_cached("INSERT INTO pending DEFAULT VALUES")?;
                (0..RESERVE)
                    .map(|_| Ok(ImageId(insert.insert([])?)))
                    .collect::<Result<Vec<_>>>()
            })?;
            ids.active.extend(&new);
            ids.free.extend(new.into_iter().rev());
        }
        ids.free.pop().ok_or(Error::NotFound("image id"))
    }

    fn release(&self, id: ImageId) {
        lock(&self.ids).active.remove(&id);
    }

    /// Remove the files of all journal entries that nobody is working on.
    /// Entries whose files are held open elsewhere stay for the next time.
    pub fn sweep(&self) -> Result<Sweep> {
        let mut pending: Vec<ImageId> = {
            let db = lock(&self.db);
            let mut ids = db.prepare_cached("SELECT id FROM pending")?;
            let ids = ids.query_map([], |r| r.get(0))?;
            ids.collect::<rusqlite::Result<_>>()?
        };
        // After reading: ids reserved since then are not in the list.
        {
            let ids = lock(&self.ids);
            pending.retain(|id| !ids.active.contains(id));
        }
        let mut sweep = Sweep::default();
        if pending.is_empty() {
            return Ok(sweep);
        }
        let mut orphans = Vec::new();
        for id in &pending {
            let known: bool = lock(&self.db)
                .prepare_cached("SELECT EXISTS (SELECT 1 FROM image WHERE id = ?1)")?
                .query_row([id], |r| r.get(0))?;
            if !known {
                orphans.push(*id);
            }
        }
        let mut stuck = self.remove_thumbnails(&orphans);
        for id in orphans {
            let _ = self.fs.remove(&self.part_path(id));
            match self.fs.remove(&self.file_path(id)) {
                Ok(()) => sweep.removed += 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {
                    sweep.stuck += 1;
                    stuck.insert(id);
                }
            }
        }
        self.write(|tx| {
            let mut delete = tx.prepare_cached("DELETE FROM pending WHERE id = ?1")?;
            for id in pending.iter().filter(|id| !stuck.contains(id)) {
                delete.execute([id])?;
            }
            Ok(())
        })?;
        Ok(sweep)
    }

    /// Gives the images with thumbnails that could not be removed.
    fn remove_thumbnails(&self, images: &[ImageId]) -> HashSet<ImageId> {
        let names: HashSet<String> = images.iter().map(|i| format!("{:010x}", i.0)).collect();
        let folders: BTreeSet<PathBuf> = images.iter().map(|i| self.shard("thumbs", *i)).collect();
        let mut stuck = HashSet::new();
        for file in folders
            .iter()
            .filter_map(|f| f.read_dir().ok())
            .flat_map(|f| f.flatten())
        {
            let name = file.file_name();
            let Some((id, _)) = name.to_str().and_then(|n| n.split_once('-')) else {
                continue;
            };
            if names.contains(id) && self.fs.remove(&file.path()).is_err() {
                stuck.extend(i64::from_str_radix(id, 16).map(ImageId));
            }
        }
        stuck
    }

    // Import steps

    /// `None` when somebody else is importing the file.
    pub fn claim<'a>(&'a self, path: &'a Path) -> Option<Claim<'a>> {
        // A `Claim` must exist only when it is granted: dropping it takes the
        // lock and gives the path free.
        lock(&self.claims).insert(path.to_owned()).then(|| Claim {
            library: self,
            path,
        })
    }

    fn is_intact(&self, e: &Existing) -> bool {
        let missing = |e: io::Error| e.kind() == io::ErrorKind::NotFound;
        match &e.path {
            Some(path) => !Path::new(path).metadata().is_err_and(missing),
            None => match self.file_path(e.image).metadata() {
                Ok(meta) => meta.len() == e.size,
                Err(e) => !missing(e),
            },
        }
    }

    /// Parse a file and copy it into place. It is not in the database yet,
    /// only in the journal.
    pub fn prepare(&self, source: &Path, mode: Mode, min_free: u64) -> Result<Step, Refusal> {
        let file_error = |e: io::Error| Refusal::File(FileProblem::Io(e.kind()));
        let stamp = Stamp::of(source).map_err(file_error)?;
        let file = Box::new(parse::parse(source).map_err(Refusal::File)?);
        let known = store::find_image(&self.read(), &file)?;
        if let Some(e) = known.filter(|e| self.is_intact(e)) {
            return Ok(Step::Duplicate {
                image: e.image,
                study: e.study,
                stamp,
            });
        }
        let path = match mode {
            Mode::Index => {
                let path = source.to_str().map(ToOwned::to_owned);
                Some(path.ok_or(Refusal::File(FileProblem::PathNotUnicode))?)
            }
            Mode::Copy | Mode::Take => {
                let free = self.fs.available_space(&self.root);
                if free.is_ok_and(|free| free < min_free.saturating_add(stamp.size)) {
                    return Err(Error::DiskFull.into());
                }
                None
            }
        };
        let id = self.take_id()?;
        if path.is_none() {
            self.copy_in(source, stamp, id).inspect_err(|_| {
                // The next sweep removes what is left.
                self.release(id);
            })?;
        }
        Ok(Step::Ready(Prepared {
            source: source.to_owned(),
            stamp,
            file,
            id,
            path,
        }))
    }

    fn copy_in(&self, source: &Path, stamp: Stamp, id: ImageId) -> Result<(), Refusal> {
        let temp = self.part_path(id);
        let size = self.fs.copy(source, &temp).map_err(|e| {
            if is_disk_full(&e) {
                Refusal::Stop(Error::DiskFull)
            } else {
                Refusal::File(FileProblem::Io(e.kind()))
            }
        })?;
        if size != stamp.size || !Stamp::of(source).is_ok_and(|s| s == stamp) {
            let _ = self.fs.remove(&temp);
            return Err(Refusal::File(FileProblem::Changed));
        }
        Ok(self.move_in(&temp, id)?)
    }

    fn move_in(&self, from: &Path, id: ImageId) -> Result<()> {
        let folder = self.shard("files", id);
        let store = |f: &dyn Fn() -> io::Result<()>| f().map_err(Error::io("store a file"));
        if !folder.is_dir() {
            store(&|| self.fs.create_dir(&folder))?;
            store(&|| self.fs.sync_dir(&self.root.join("files")))?;
        }
        store(&|| self.fs.rename(from, &self.file_path(id)))?;
        store(&|| self.fs.sync_dir(&folder))
    }

    /// Write prepared files to the database in one transaction.
    pub fn record(&self, batch: &[Prepared]) -> Result<Vec<(Recorded, ImageId, StudyId)>> {
        let result = self.try_record(batch);
        for item in batch {
            self.release(item.id);
        }
        result
    }

    fn try_record(&self, batch: &[Prepared]) -> Result<Vec<(Recorded, ImageId, StudyId)>> {
        let mut out = Vec::with_capacity(batch.len());
        let mut replace = Vec::new();
        let now = now();
        self.write(|tx| {
            let mut touched = Touched::default();
            for item in batch {
                let size = item.stamp.size;
                // Another import may have been faster.
                let Some(e) = store::find_image(tx, &item.file)? else {
                    let path = item.path.as_deref();
                    let study = store::insert_image(
                        tx,
                        item.id,
                        &item.file,
                        path,
                        size,
                        now,
                        &mut touched,
                    )?;
                    tx.prepare_cached("DELETE FROM pending WHERE id = ?1")?
                        .execute([item.id])?;
                    out.push((Recorded::Imported, item.id, study));
                    continue;
                };
                if self.is_intact(&e) {
                    out.push((Recorded::Duplicate, e.image, e.study));
                    continue;
                }
                tx.execute(
                    "UPDATE image SET path = ?2, size = ?3 WHERE id = ?1",
                    params![e.image, item.path, size as i64],
                )?;
                if item.path.is_none() {
                    replace.push((self.file_path(item.id), e.image));
                }
                out.push((Recorded::Restored, e.image, e.study));
            }
            store::regroup(tx, &touched)
        })?;
        // After a crash here the file is missing as before, and the source is
        // still there to be imported again.
        for (from, image) in replace {
            self.move_in(&from, image)?;
        }
        Ok(out)
    }

    /// Delete a source that is safely recorded, unless it has changed. When
    /// that fails it is found to be a duplicate the next time.
    pub fn remove_source(&self, source: &Path, stamp: Stamp) {
        if Stamp::of(source).is_ok_and(|s| s == stamp) {
            let _ = self.fs.remove(source);
        }
    }

    pub fn finish_source(&self, item: &Prepared) {
        self.remove_source(&item.source, item.stamp);
    }

    /// Move a file out of the way. The row is written first; without its file
    /// it is dropped on the next start.
    pub fn quarantine(&self, source: &Path, problem: FileProblem) -> Result<()> {
        let name = source.file_name().unwrap_or_default().to_string_lossy();
        let id = self.write(|tx| {
            tx.execute(
                "INSERT INTO quarantine (original_name, reason, date) VALUES (?1, ?2, ?3)",
                params![name, problem.to_string(), now()],
            )?;
            Ok(QuarantineId(tx.last_insert_rowid()))
        })?;
        let target = self.quarantine_path(id);
        let moved = match self.fs.rename(source, &target) {
            // Received on another drive.
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                let temp = self.temp_path(&format!("quarantine-{:08x}", id.0));
                self.fs
                    .copy(source, &temp)
                    .and_then(|_| self.fs.rename(&temp, &target))
                    .and_then(|()| self.fs.sync_dir(&self.root.join("quarantine")))
                    .and_then(|()| self.fs.remove(source))
            }
            other => other,
        };
        moved.map_err(|e| {
            if !target.exists() {
                let _ = self.write(|tx| {
                    tx.execute("DELETE FROM quarantine WHERE id = ?1", [id])?;
                    Ok(())
                });
            }
            Error::io("move a file to the quarantine folder")(e)
        })
    }

    pub fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.fs.remove(path)
    }

    pub fn available_space(&self) -> Result<u64> {
        let free = self.fs.available_space(&self.root);
        free.map_err(Error::io("measure the free disk space"))
    }
}

#[cfg(test)]
impl Inner {
    pub fn limit_database_pages(&self, pages: u32) {
        let db = lock(&self.db);
        db.pragma_update_and_check(None, "max_page_count", pages, |_| Ok(()))
            .unwrap();
    }
}

#[derive(Default)]
pub(crate) struct Sweep {
    pub removed: u32,
    pub stuck: u32,
}
