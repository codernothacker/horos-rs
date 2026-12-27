//! The open library: folders, connections and the steps that keep files and
//! rows consistent. See `schema.rs` for the journal.
//!
//! ```text
//! library.sqlite        database
//! library.lock          held while the library is open
//! library.state         number of changes, see health.rs
//! library.merges        which studies are merged, see merge.rs
//! library.patients      which patients are one person, see person.rs
//! replaced/             databases that were made again, see rebuild.rs
//! files/<shard>/<id>.dcm    copies made by the library
//! thumbs/<shard>/<id>-<frame>.v2.png
//! thumbs/<shard>/<id>-<frame>.v2.none  could not be decoded
//! thumbs/<shard>/<id>-large-<content>.png  large picture of a series, see thumbs.rs
//! tmp/                  copies in progress, emptied on opening
//! incoming/             watched
//! conflicts/<shard>/<id>.dcm  files that differ from the image in use
//! attachments/<shard>/<id>.bin  files that belong to a study
//! quarantine/<id>.dcm   files that could not be imported
//! ```

use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};

use crate::backup::{self, Upgraded};
use crate::comment::CommentRule;
use crate::error::{Error, Result, is_disk_full};
use crate::fs::{FileSystem, ReadOnly};
use crate::health::{self, DATABASE, Loss, Record};
use crate::import::FileProblem;
use crate::model::*;
use crate::parse::Parsed;
use crate::store::{self, Existing, Stored, Touched};
use crate::text::file_name;
use crate::{compare, conflict, content, merge, parse, person, rebuild, schema, sound};

/// Ids written to the journal at once, to save a commit per file.
const RESERVE: usize = 64;
/// The kind of thumbnails. A new number when the same file gets another picture.
const THUMBNAILS: &str = "v3";
/// How often a file is looked at again because others change the same image.
const TRIES: usize = 5;

/// Folders with a file for each id.
pub(crate) const IMAGES: &str = "files";
pub(crate) const CONFLICTS: &str = "conflicts";
pub(crate) const ATTACHMENTS: &str = "attachments";
pub(crate) const QUARANTINE: &str = "quarantine";

fn shard(root: &Path, kind: &str, id: FileId) -> PathBuf {
    root.join(kind).join(format!("{:04x}", id.0 >> 10))
}

pub(crate) fn stored_path(root: &Path, kind: &str, id: FileId) -> PathBuf {
    let ending = if kind == ATTACHMENTS { "bin" } else { "dcm" };
    shard(root, kind, id).join(format!("{:010x}.{ending}", id.0))
}

thread_local! {
    static QUESTIONS: Cell<u64> = const { Cell::new(0) };
}

/// How often this thread has asked a database, or waited for its turn. A window that asks stands
/// still while many files are imported, so its thread should not.
pub fn questions_of_this_thread() -> u64 {
    QUESTIONS.get()
}

fn count_question() {
    QUESTIONS.set(QUESTIONS.get() + 1);
}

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

    fn micros(&self) -> Option<i64> {
        let since = self.modified?.duration_since(UNIX_EPOCH).ok()?;
        i64::try_from(since.as_micros()).ok()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Copy,
    Index,
    /// Copy, then delete the source.
    Take,
}

/// What becomes of a file.
enum Target {
    New,
    /// The file of a known image is gone, damaged, or indexed in place and
    /// changed. Holds the row as it was.
    Replace(Existing),
    Conflict {
        image: ImageId,
        kind: ConflictKind,
        /// A row about the same file that is out of date.
        instead_of: Option<ConflictId>,
    },
}

impl Target {
    fn folder(&self) -> &'static str {
        match self {
            Self::Conflict { .. } => CONFLICTS,
            Self::New | Self::Replace(_) => IMAGES,
        }
    }
}

/// A file that is parsed and, unless indexed, copied. The copy is not durable and not in its
/// place yet, see `Inner::settle`.
pub(crate) struct Prepared {
    pub source: PathBuf,
    pub stamp: Stamp,
    file: Box<Parsed>,
    target: Target,
    mode: Mode,
    min_free: u64,
    id: FileId,
    /// For files indexed in place.
    path: Option<String>,
    hash: Option<Vec<u8>>,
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
    Conflict(ConflictId),
}

/// Unless refused, the file is safely kept and its source may be deleted.
pub(crate) type Outcome = Result<Done, Refusal>;
type Done = (Recorded, ImageId, StudyId);

pub(crate) fn expect_study(db: &Connection, study: StudyId) -> Result<()> {
    let known: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM study WHERE id = ?1)",
        [study],
        |r| r.get(0),
    )?;
    known.then_some(()).ok_or(Error::NotFound("study"))
}

/// A folder of `Inner::copy_attachment`. One that is open elsewhere stays for the next time.
fn remove_copy(folder: &Path) {
    for file in folder.read_dir().into_iter().flatten().flatten() {
        // Windows does not delete read-only files.
        #[cfg(windows)]
        if let Ok(meta) = file.metadata() {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(file.path(), permissions);
        }
        let _ = std::fs::remove_file(file.path());
    }
    let _ = std::fs::remove_dir(folder);
}

#[derive(Default)]
struct Ids {
    free: Vec<FileId>,
    /// In the journal, but not to be cleaned up: free or being imported.
    active: HashSet<FileId>,
}

pub(crate) struct Inner {
    pub root: PathBuf,
    /// Queries do not wait for imports. Before `db`, so that it is closed first: the last
    /// one to close writes the log to the database, and this one may only read.
    reader: Mutex<Connection>,
    db: Mutex<Connection>,
    /// Written while `db` is locked.
    record: Mutex<Record>,
    /// If the database is not complete. It is a copy then, and nothing is changed.
    pub loss: Option<Loss>,
    pub upgraded: Option<Upgraded>,
    pub fs: Box<dyn FileSystem>,
    ids: Mutex<Ids>,
    /// Folders of files that were made, but whose names may not be durable yet.
    new_shards: Mutex<BTreeSet<PathBuf>>,
    /// Sources being imported, so that the watch and the network receiver do
    /// not take the same file.
    claims: Mutex<HashSet<PathBuf>>,
    held: Mutex<Held>,
    comments: Mutex<Arc<CommentRule>>,
    /// Last, so that it is released after the database is closed.
    _lock: Lock,
}

/// Files that got another encoding, and who may still read the old ones.
#[derive(Default)]
struct Held {
    readers: usize,
    replaced: HashSet<FileId>,
}

/// While this lives, a file whose place was read from the library stays there, also when it
/// gets another encoding meanwhile. Take it before the places are read. Files that are deleted
/// go all the same.
#[must_use]
pub struct FilesHeld(Arc<Inner>);

impl FilesHeld {
    pub(crate) fn new(library: &Arc<Inner>) -> Self {
        lock(&library.held).readers += 1;
        Self(Arc::clone(library))
    }
}

impl Drop for FilesHeld {
    fn drop(&mut self) {
        let waiting = {
            let mut held = lock(&self.0.held);
            held.readers -= 1;
            held.readers == 0 && !held.replaced.is_empty()
        };
        if waiting {
            // Not on the thread of a window. Without one they go with the next sweep.
            let library = Arc::clone(&self.0);
            let thread = std::thread::Builder::new().name("old-files".into());
            let _ = thread.spawn(move || library.sweep().map(drop));
        }
    }
}

/// The lock on the library folder.
pub(crate) struct Lock(File);

impl Lock {
    /// Wait up to `limit` while another process has it.
    pub fn take(root: &Path, limit: Duration) -> Result<Self> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("library.lock"))
            .map_err(Error::io("open the lock file"))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self(file)),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(e)) => return Err(Error::io("lock the library")(e)),
            }
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(Error::InUse);
            }
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
    }
}

impl Drop for Lock {
    /// Closing the file is not enough: a process that is being started has a
    /// copy of it for a moment, and the lock would last as long as the copy.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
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
    pub fn open(
        root: &Path,
        fs: Box<dyn FileSystem>,
        wait: Duration,
        copy_first: bool,
    ) -> Result<Self> {
        let action = "create the library folder";
        fs.create_dir(root).map_err(Error::io(action))?;
        let root = full_path(root).map_err(Error::io(action))?;
        for folder in [
            IMAGES,
            CONFLICTS,
            ATTACHMENTS,
            "thumbs",
            "tmp",
            "incoming",
            QUARANTINE,
        ] {
            fs.create_dir(&root.join(folder))
                .map_err(Error::io(action))?;
        }
        let held = Lock::take(&root, wait)?;
        rebuild::finish_switch(&root, &*fs)?;
        let loss = health::examine(&root)?;
        let mut upgraded = None;
        let (path, db, fs) = if loss.is_some() {
            // A copy, brought to this version. It is removed when the library is well again.
            let n = (0..).find(|n| !root.join(format!("tmp/view-{n}")).exists());
            let path = root.join(format!("tmp/view-{}", n.unwrap_or(0)));
            let (db, _) = health::copy_database(&root, &path, &*fs)?;
            (path, db, Box::new(ReadOnly(fs)) as Box<dyn FileSystem>)
        } else {
            let path = root.join(DATABASE);
            let mut db = Connection::open(&path)?;
            schema::configure(&db)?;
            if let Some(from) = schema::older(&db)? {
                let copy = copy_first.then(|| {
                    let copy = backup::before_upgrade(&db, from, &root, &*fs);
                    copy.map_err(|e| match e {
                        Error::NoRoomForCopy { .. } => e,
                        e => Error::NoCopy(Box::new(e)),
                    })
                });
                upgraded = Some(Upgraded {
                    from,
                    to: schema::MIGRATIONS.len() as i64,
                    copy: copy.transpose()?,
                });
            }
            schema::migrate(&mut db)?;
            if let Some(copy) = upgraded.as_ref().and_then(|u| u.copy.as_ref()) {
                backup::keep_only(&root, &*fs, copy, |_| true);
            }
            (path, db, fs)
        };
        sound::register(&db)?;
        let changes = health::changes(&db)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let reader = Connection::open_with_flags(&path, flags)?;
        reader.busy_timeout(std::time::Duration::from_secs(5))?;
        reader.set_prepared_statement_cache_capacity(64);
        sound::register(&reader)?;
        let record = if loss.is_none() {
            Record::open(&root)
        } else {
            Record::none()
        };
        let library = Self {
            root,
            reader: Mutex::new(reader),
            db: Mutex::new(db),
            record: Mutex::new(record),
            loss,
            upgraded,
            fs,
            ids: Mutex::default(),
            new_shards: Mutex::default(),
            claims: Mutex::default(),
            held: Mutex::default(),
            comments: Mutex::default(),
            _lock: held,
        };
        if library.loss.is_none() {
            lock(&library.record).write(changes);
            library.recover()?;
            merge::note(&library);
            person::note(&library);
            // So that a database that is new or was upgraded does not depend on its log.
            library.checkpoint();
        }
        Ok(library)
    }

    pub fn comments(&self) -> Arc<CommentRule> {
        Arc::clone(&lock(&self.comments))
    }

    pub fn set_comments(&self, rule: CommentRule) {
        *lock(&self.comments) = Arc::new(rule);
    }

    /// Clean up after a crash. Nobody else uses the library yet.
    fn recover(&self) -> Result<()> {
        // Nothing in here is the only copy of anything.
        if let Ok(files) = self.root.join("tmp").read_dir() {
            for file in files.flatten() {
                // Copies of attachments have a folder, and are read-only.
                if file.path().is_dir() {
                    remove_copy(&file.path());
                } else {
                    let _ = self.fs.remove(&file.path());
                }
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
        count_question();
        lock(&self.reader)
    }

    /// Run in one transaction, which is undone on an error.
    pub fn write<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        if self.loss.is_some() {
            return Err(Error::ReadOnly);
        }
        count_question();
        let mut db = lock(&self.db);
        let before = db.total_changes();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        if tx.total_changes() == before {
            tx.commit()?;
            return Ok(out);
        }
        let changes = tx
            .prepare_cached("UPDATE state SET changes = changes + 1 RETURNING changes")?
            .query_row([], |r| r.get(0))?;
        tx.commit()?;
        lock(&self.record).write(changes);
        Ok(out)
    }

    /// Write what is in the log to the database, as far as nobody reads it. The log keeps
    /// it as well until it is used again.
    pub fn checkpoint(&self) {
        let db = lock(&self.db);
        let _ = db.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    }

    fn shard(&self, kind: &str, id: FileId) -> PathBuf {
        shard(&self.root, kind, id)
    }

    fn stored_path(&self, kind: &str, id: FileId) -> PathBuf {
        stored_path(&self.root, kind, id)
    }

    /// Of an image.
    pub fn file_path(&self, id: FileId) -> PathBuf {
        self.stored_path(IMAGES, id)
    }

    pub fn conflict_path(&self, id: ConflictId) -> PathBuf {
        self.stored_path(CONFLICTS, FileId(id.0))
    }

    pub fn attachment_path(&self, id: AttachmentId) -> PathBuf {
        self.stored_path(ATTACHMENTS, FileId(id.0))
    }

    pub fn thumbnail_path(&self, id: FileId, frame: u32) -> PathBuf {
        self.shard("thumbs", id)
            .join(format!("{:010x}-{frame}.{THUMBNAILS}.png", id.0))
    }

    /// Those of the versions before, which are not used any more.
    pub fn old_thumbnail_paths(&self, id: FileId, frame: u32) -> [PathBuf; 4] {
        let name = format!("{:010x}-{frame}", id.0);
        ["png", "none", "v2.png", "v2.none"]
            .map(|e| self.shard("thumbs", id).join(format!("{name}.{e}")))
    }

    /// Where the large pictures of a series are, and how their names begin. `first` is the
    /// smallest id of its files, so that they go with the files.
    pub fn large_picture_place(&self, first: FileId) -> (PathBuf, String) {
        (
            self.shard("thumbs", first),
            format!("{:010x}-large-", first.0),
        )
    }

    /// Notes that a frame could not be decoded. Goes with the thumbnails.
    pub fn no_thumbnail_path(&self, id: FileId, frame: u32) -> PathBuf {
        self.thumbnail_path(id, frame).with_extension("none")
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
    pub fn part_path(&self, id: FileId) -> PathBuf {
        self.temp_path(&format!("{:010x}.part", id.0))
    }

    /// Write a small file that may be lost, but is never seen half written.
    pub fn write_cache(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if self.loss.is_some() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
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

    pub fn take_id(&self) -> Result<FileId> {
        // `ids` before `db`, here and everywhere.
        let mut ids = lock(&self.ids);
        if ids.free.is_empty() {
            let new = self.write(|tx| {
                let mut insert = tx.prepare_cached("INSERT INTO pending DEFAULT VALUES")?;
                (0..RESERVE)
                    .map(|_| Ok(FileId(insert.insert([])?)))
                    .collect::<Result<Vec<_>>>()
            })?;
            ids.active.extend(&new);
            ids.free.extend(new.into_iter().rev());
        }
        ids.free.pop().ok_or(Error::NotFound("file id"))
    }

    pub fn release(&self, id: FileId) {
        lock(&self.ids).active.remove(&id);
    }

    /// Before this file is replaced by one with another encoding. See [`FilesHeld`].
    pub fn will_replace(&self, file: FileId) {
        lock(&self.held).replaced.insert(file);
    }

    pub fn was_not_replaced(&self, file: FileId) {
        lock(&self.held).replaced.remove(&file);
    }

    /// Remove the files of all journal entries that nobody is working on.
    /// Entries whose files are held open elsewhere stay for the next time.
    pub fn sweep(&self) -> Result<Sweep> {
        let mut pending: Vec<FileId> = {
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
        // Also after reading: who comes later finds the new places.
        {
            let mut held = lock(&self.held);
            if held.readers > 0 {
                pending.retain(|id| !held.replaced.contains(id));
            } else {
                // Others are being replaced just now.
                pending.iter().for_each(|id| _ = held.replaced.remove(id));
            }
        }
        let mut sweep = Sweep::default();
        if pending.is_empty() {
            return Ok(sweep);
        }
        let mut orphans = Vec::new();
        for id in &pending {
            let known: bool = lock(&self.db)
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM image WHERE id = ?1 AND file IS NULL)
                        OR EXISTS (SELECT 1 FROM image WHERE file = ?1)
                        OR EXISTS (SELECT 1 FROM conflict WHERE id = ?1)
                        OR EXISTS (SELECT 1 FROM attachment WHERE id = ?1)",
                )?
                .query_row([id], |r| r.get(0))?;
            if !known {
                orphans.push(*id);
            }
        }
        let mut stuck = self.remove_thumbnails(&orphans);
        for id in orphans {
            let _ = self.fs.remove(&self.part_path(id));
            for kind in [IMAGES, CONFLICTS, ATTACHMENTS] {
                let path = self.stored_path(kind, id);
                if let Ok(false) = path.try_exists() {
                    continue;
                }
                match self.fs.remove(&path) {
                    Ok(()) => sweep.removed += 1,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => {
                        sweep.stuck += 1;
                        stuck.insert(id);
                    }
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

    /// Gives those with thumbnails that could not be removed.
    fn remove_thumbnails(&self, files: &[FileId]) -> HashSet<FileId> {
        let names: HashSet<String> = files.iter().map(|i| format!("{:010x}", i.0)).collect();
        let folders: BTreeSet<PathBuf> = files.iter().map(|i| self.shard("thumbs", *i)).collect();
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
                stuck.extend(i64::from_str_radix(id, 16).map(FileId));
            }
        }
        stuck
    }

    // Attachments

    /// Keep a copy of a file with a study. `false` when the study has it already.
    pub fn attach(&self, study: StudyId, source: &Path, name: &str) -> Result<bool> {
        let id = self.take_id()?;
        let result = self.attach_as(id, study, source, name);
        self.release(id);
        if !matches!(result, Ok(true)) {
            // The copy is not wanted. If this fails, a later sweep removes it.
            let _ = self.sweep();
        }
        result
    }

    fn attach_as(&self, id: FileId, study: StudyId, source: &Path, name: &str) -> Result<bool> {
        let (size, hash) = self.duplicate(source, ATTACHMENTS, id)?;
        self.write(|tx| {
            expect_study(tx, study)?;
            let new = tx.execute(
                "INSERT OR IGNORE INTO attachment (id, study, name, size, hash, date)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, study, file_name(name), size as i64, hash, now()],
            )?;
            if new > 0 {
                tx.execute("DELETE FROM pending WHERE id = ?1", [id])?;
            }
            Ok(new > 0)
        })
    }

    /// A copy in `tmp` with its real name, that nobody saves into by mistake. It is there
    /// until the library is opened again.
    pub fn copy_attachment(&self, attachment: &Attachment) -> Result<PathBuf> {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        // One can be left from before when a program had it open, which Windows respects.
        let folder = loop {
            let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let folder = self.temp_path(&format!("attachment-{n}"));
            if !folder.exists() {
                break folder;
            }
        };
        let action = "copy an attachment";
        self.fs.create_dir(&folder).map_err(Error::io(action))?;
        let copy = folder.join(&attachment.name);
        let copied = self.fs.copy(&attachment.path, &copy);
        copied.map_err(Error::io(action))?;
        let mut permissions = copy.metadata().map_err(Error::io(action))?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&copy, permissions).map_err(Error::io(action))?;
        Ok(copy)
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

    pub fn existing_path(&self, e: &Existing) -> PathBuf {
        match &e.path {
            Some(path) => path.into(),
            None => self.file_path(e.file),
        }
    }

    /// Whether the file is there and, for a copy, still has its size.
    fn is_intact(&self, e: &Existing) -> bool {
        match self.existing_path(e).metadata() {
            Ok(meta) => e.path.is_some() || meta.len() == e.size,
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        }
    }

    /// Whether a known image has the data of the source already. `None` means
    /// yes. The source may be deleted after that, so the stored file is read
    /// to its end, not only looked up.
    fn compare(
        &self,
        e: Existing,
        source: &Path,
        stamp: Stamp,
        mode: Mode,
    ) -> Result<Option<Target>, Refusal> {
        let file_error = |e: io::Error| Refusal::File(FileProblem::Io(e.kind()));
        let own = |path: &Option<String>| path.as_deref().is_some_and(|p| Path::new(p) == source);
        if own(&e.path) {
            // Nothing to compare with, but the row may be out of date. When
            // the source is to be taken, the library needs its own copy.
            let current = e.size == stamp.size && e.modified.is_some();
            let current = current && e.modified == stamp.micros() && mode != Mode::Take;
            return Ok((!current).then_some(Target::Replace(e)));
        }
        let stored = self.existing_path(&e);
        let intact = self.is_intact(&e);
        if intact && content::same(&stored, source).unwrap_or(false) {
            return Ok(None);
        }
        let hash = content::hash(source).map_err(file_error)?;
        let as_recorded = e.hash.as_ref() == Some(&hash);
        if as_recorded || (!intact && e.hash.is_none()) {
            return Ok(Some(Target::Replace(e)));
        }
        let kind = if intact {
            match compare::difference(&stored, source) {
                None => return Ok(None),
                Some(kind) => kind,
            }
        } else {
            ConflictKind::Unknown
        };
        // The sender may repeat itself.
        let known = conflict::find(&self.read(), e.image, &hash, source)?;
        if let Some((id, path, known_hash)) = &known {
            let stored = match path {
                Some(path) => path.into(),
                None => self.conflict_path(*id),
            };
            let lost = own(path) && mode == Mode::Take;
            if !lost && *known_hash == hash && content::same(&stored, source).unwrap_or(false) {
                return Ok(None);
            }
        }
        Ok(Some(Target::Conflict {
            image: e.image,
            kind,
            instead_of: known.map(|k| k.0),
        }))
    }

    /// Parse a file and copy it. It is not in the database yet, only in the journal.
    pub fn prepare(&self, source: &Path, mode: Mode, min_free: u64) -> Result<Step, Refusal> {
        let file_error = |e: io::Error| Refusal::File(FileProblem::Io(e.kind()));
        let stamp = Stamp::of(source).map_err(file_error)?;
        let file = Box::new(parse::parse_with(source, &self.comments()).map_err(Refusal::File)?);
        let known = store::find_image(&self.read(), &file)?;
        let mut in_place = mode == Mode::Index;
        let target = match known {
            None => Target::New,
            Some(e) => {
                let (image, study) = (e.image, e.study);
                match self.compare(e, source, stamp, mode)? {
                    None => {
                        return Ok(Step::Duplicate {
                            image,
                            study,
                            stamp,
                        });
                    }
                    Some(target) => target,
                }
            }
        };
        if let Target::Replace(e) = &target {
            let own = e.path.as_deref().is_some_and(|p| Path::new(p) == source);
            in_place |= own && mode != Mode::Take;
        }
        let path = if in_place {
            let path = source.to_str().map(ToOwned::to_owned);
            Some(path.ok_or(Refusal::File(FileProblem::PathNotUnicode))?)
        } else {
            let free = self.fs.available_space(&self.root);
            if free.is_ok_and(|free| free < min_free.saturating_add(stamp.size)) {
                return Err(Error::DiskFull.into());
            }
            None
        };
        let id = self.take_id()?;
        let hash = match (&path, &target) {
            (None, _) => self.copy_in(source, stamp, id).map(Some),
            // Indexing reads no more than the header, unless it has to.
            (Some(_), Target::Conflict { .. }) => {
                content::hash(source).map(Some).map_err(file_error)
            }
            (Some(_), _) => Ok(None),
        };
        // The next sweep removes what is left.
        let hash = hash.inspect_err(|_| self.release(id))?;
        Ok(Step::Ready(Prepared {
            source: source.to_owned(),
            stamp,
            file,
            target,
            mode,
            min_free,
            id,
            path,
            hash,
        }))
    }

    /// Gives the hash.
    fn copy_in(&self, source: &Path, stamp: Stamp, id: FileId) -> Result<Vec<u8>, Refusal> {
        let temp = self.part_path(id);
        let (size, hash) = self.fs.begin_copy(source, &temp).map_err(|e| {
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
        Ok(hash)
    }

    /// Bring the copies of prepared files into place and make them durable: first what is in
    /// them, so that nothing in the folders is incomplete, and then their names. Doing it for
    /// many together saves waiting for the disk. Gives for each whether it is in its place.
    fn settle(&self, batch: &[Prepared]) -> Result<Vec<Result<()>>> {
        let copied = batch.iter().filter(|item| item.path.is_none());
        let parts: Vec<PathBuf> = copied.map(|item| self.part_path(item.id)).collect();
        let action = "store a file";
        if !parts.is_empty() {
            self.fs.settle(&parts).map_err(Error::io(action))?;
        }
        let mut folders = BTreeSet::new();
        let placed = batch.iter().map(|item| {
            if item.path.is_none() {
                let part = self.part_path(item.id);
                folders.insert(self.place(&part, item.target.folder(), item.id)?);
            }
            Ok(())
        });
        let placed = placed.collect();
        for folder in folders {
            self.sync_shard(&folder).map_err(Error::io(action))?;
        }
        Ok(placed)
    }

    /// Copy a file of the library to another id. Gives size and hash.
    pub fn duplicate(&self, from: &Path, folder: &str, id: FileId) -> Result<(u64, Vec<u8>)> {
        let temp = self.part_path(id);
        let copied = self.fs.copy(from, &temp);
        let copied = copied.map_err(Error::io("copy a stored file"))?;
        self.move_in(&temp, folder, id)?;
        Ok(copied)
    }

    /// Bring a file that is durable into its place, durably.
    pub fn move_in(&self, from: &Path, kind: &str, id: FileId) -> Result<()> {
        let folder = self.place(from, kind, id)?;
        let synced = self.sync_shard(&folder);
        synced.map_err(Error::io("store a file"))
    }

    fn sync_shard(&self, folder: &Path) -> io::Result<()> {
        self.fs.sync_dir(folder)?;
        let new = lock(&self.new_shards).contains(folder);
        if let Some(parent) = folder.parent().filter(|_| new) {
            self.fs.sync_dir(parent)?;
            lock(&self.new_shards).remove(folder);
        }
        Ok(())
    }

    /// Gives the folder, for `sync_shard` after it.
    fn place(&self, from: &Path, kind: &str, id: FileId) -> Result<PathBuf> {
        let folder = self.shard(kind, id);
        let store = |f: &dyn Fn() -> io::Result<()>| f().map_err(Error::io("store a file"));
        if !folder.is_dir() {
            // First, so that others who find the folder know that it is new.
            lock(&self.new_shards).insert(folder.clone());
            store(&|| self.fs.create_dir(&folder))?;
        }
        let to = self.stored_path(kind, id);
        // Numbers are not used again, so this cannot be. But if it were, it would be the
        // only copy of an image.
        if to.exists() {
            store(&|| Err(io::ErrorKind::AlreadyExists.into()))?;
        }
        store(&|| self.fs.rename(from, &to))?;
        Ok(folder)
    }

    /// Write prepared files to the database in one transaction. A file whose
    /// image was changed by somebody else since it was prepared, for example
    /// by another file of the same batch, is looked at again.
    pub fn record(&self, batch: &[Prepared]) -> Result<Vec<Outcome>> {
        let result = self.try_record(batch);
        for item in batch {
            self.release(item.id);
        }
        let outcomes = result?.into_iter().zip(batch);
        Ok(outcomes
            .map(|(outcome, item)| match outcome {
                Ok(Some(done)) => Ok(done),
                Ok(None) => self.record_again(item),
                Err(e) => Err(Refusal::Stop(e)),
            })
            .collect())
    }

    fn record_again(&self, item: &Prepared) -> Outcome {
        for _ in 0..TRIES {
            let again = match self.prepare(&item.source, item.mode, item.min_free)? {
                Step::Ready(again) => again,
                Step::Duplicate { image, study, .. } => {
                    return Ok((Recorded::Duplicate, image, study));
                }
            };
            let result = self.try_record(std::slice::from_ref(&again));
            self.release(again.id);
            if let Some(done) = result?.pop().transpose()?.flatten() {
                return Ok(done);
            }
        }
        Err(Refusal::File(FileProblem::Changed))
    }

    /// `None` for those whose target has changed, and an error for those whose copy could not
    /// be brought into place. The files are durable before anything says that they are there.
    fn try_record(&self, batch: &[Prepared]) -> Result<Vec<Result<Option<Done>>>> {
        let placed = self.settle(batch)?;
        let now = now();
        let recorded = self.write(|tx| {
            let mut touched = Touched::default();
            let mut out = Vec::with_capacity(batch.len());
            for (item, placed) in batch.iter().zip(&placed) {
                if placed.is_err() {
                    out.push(None);
                    continue;
                }
                let done = self.record_one(tx, item, now, &mut touched)?;
                if done.is_some() {
                    tx.prepare_cached("DELETE FROM pending WHERE id = ?1")?
                        .execute([item.id])?;
                }
                out.push(done);
            }
            store::regroup(tx, &touched)?;
            Ok(out)
        })?;
        let all = placed.into_iter().zip(recorded);
        Ok(all.map(|(placed, done)| placed.map(|()| done)).collect())
    }

    fn record_one(
        &self,
        tx: &Transaction,
        item: &Prepared,
        now: UnixTime,
        touched: &mut Touched,
    ) -> Result<Option<Done>> {
        let stored = Stored {
            file: item.id,
            path: item.path.as_deref(),
            size: item.stamp.size,
            hash: item.hash.as_deref(),
            modified: item.path.as_ref().and_then(|_| item.stamp.micros()),
        };
        let found = store::find_image(tx, &item.file)?;
        Ok(match (&item.target, found) {
            (Target::New, None) => {
                let study = store::insert_image(tx, &item.file, &stored, now, touched)?;
                Some((Recorded::Imported, ImageId(item.id.0), study))
            }
            (Target::Replace(old), Some(e)) if *old == e => {
                store::replace_file(tx, &e, &item.file, &stored, touched)?;
                // Rows from before version 2 lack the date: not a change.
                let completed = e.path == item.path
                    && item.path.is_some()
                    && e.modified.is_none()
                    && e.size == item.stamp.size;
                let outcome = if completed {
                    Recorded::Duplicate
                } else {
                    Recorded::Restored
                };
                Some((outcome, e.image, e.study))
            }
            (
                Target::Conflict {
                    image,
                    kind,
                    instead_of,
                },
                Some(e),
            ) if *image == e.image => {
                let hash = item.hash.as_deref().unwrap_or_default();
                let known = conflict::find(tx, e.image, hash, &item.source)?;
                if known.map(|k| k.0) != *instead_of {
                    return Ok(None);
                }
                if let Some(old) = instead_of {
                    conflict::forget(tx, *old)?;
                }
                let name = item.source.file_name().unwrap_or_default();
                let id = ConflictId(item.id.0);
                conflict::insert(
                    tx,
                    &conflict::Row {
                        id,
                        image: e.image,
                        path: item.path.clone(),
                        original_name: name.to_string_lossy().into_owned(),
                        origin: match item.mode {
                            Mode::Take => ConflictOrigin::Received,
                            Mode::Copy | Mode::Index => ConflictOrigin::Import,
                        },
                        kind: *kind,
                        date: now,
                        size: item.stamp.size,
                        hash: hash.to_vec(),
                    },
                )?;
                Some((Recorded::Conflict(id), e.image, e.study))
            }
            _ => None,
        })
    }

    /// Delete sources that are recorded, unless they have changed. When one stays it is found to
    /// be a duplicate the next time. After an error all of them are still there.
    pub fn remove_sources(&self, sources: &[(&Path, Stamp)]) -> Result<()> {
        if sources.is_empty() {
            return Ok(());
        }
        // On macOS a commit can still be in the cache of the disk only. This empties it; that it
        // is this folder does not matter. Without the commit, the sweep would remove the copies.
        let synced = self.fs.sync_dir(&self.root);
        synced.map_err(Error::io("store the changes of the database"))?;
        for (source, stamp) in sources {
            if Stamp::of(source).is_ok_and(|s| s == *stamp) {
                let _ = self.fs.remove(source);
            }
        }
        Ok(())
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

    /// Calls `seen` with the table and the id of each row that is added, before it is committed.
    pub fn watch_rows(&self, mut seen: impl FnMut(&str, i64) + Send + 'static) {
        let hook = move |action, _: &str, table: &str, id| {
            if action == rusqlite::hooks::Action::SQLITE_INSERT {
                seen(table, id);
            }
        };
        lock(&self.db).update_hook(Some(hook)).unwrap();
    }
}

#[derive(Default)]
pub(crate) struct Sweep {
    pub removed: u32,
    pub stuck: u32,
}
