//! A new database from the old one and the files, see [`crate::Library::rebuild`].

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, Transaction, params};

use crate::error::{Error, Result};
use crate::fs::FileSystem;
use crate::health::{self, DATABASE, PARTS, Record, numbered, numbers};
use crate::import::FileProblem;
use crate::inner::{ATTACHMENTS, CONFLICTS, IMAGES, Lock, QUARANTINE, now, stored_path};
use crate::model::*;
use crate::parse::{self, Parsed};
use crate::store::{self, Existing, Stored, Touched};
use crate::{compare, conflict, content, merge, person};

/// Complete, and about to take the place of the old one.
const NEW: &str = "library.new.sqlite";
const KEPT: &str = "replaced";
const BATCH: usize = 200;

/// What [`crate::Library::rebuild`] has done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rebuilt {
    /// That the old database did not list, or not with a file that is there.
    pub images: u32,
    /// Files that were added as a conflict with an image.
    pub conflicts: u32,
    /// Listed in the old database, but without a file. They are not in the new one.
    pub missing: u32,
    /// Files that cannot be read. They stay where they are.
    pub unreadable: u32,
    /// Files with the same data as an image. They stay where they are.
    pub spare: u32,
    /// Files that belonged to a study, but only the old database could say to which. They
    /// stay where they are.
    pub attachments: u32,
    /// When the copy was made that was used instead of the old database, because it had more.
    pub backup: Option<UnixTime>,
    /// The folder with the old database.
    pub kept: PathBuf,
}

/// Bring a switch to its end that was cut off. Every step can be repeated.
pub(crate) fn finish_switch(root: &Path, fs: &dyn FileSystem) -> Result<Option<PathBuf>> {
    let new = root.join(NEW);
    if !new.exists() {
        return Ok(None);
    }
    let old: Vec<&str> = PARTS
        .into_iter()
        .filter(|p| root.join(p).exists())
        .collect();
    let store = |r: std::io::Result<()>| r.map_err(Error::io("put the database in place"));
    // The same one again if only some were moved, and never over another.
    let folder = |n: u32| root.join(KEPT).join(format!("{n:03}"));
    let mut n = 1;
    while folder(n + 1).exists() || old.iter().any(|p| folder(n).join(p).exists()) {
        n += 1;
    }
    let folder = folder(n);
    store(fs.create_dir(&folder))?;
    // The database first: a log without one is not read, and a database without its log
    // would be taken for an older one.
    for part in old {
        store(fs.rename(&root.join(part), &folder.join(part)))?;
    }
    store(fs.sync_dir(&folder))?;
    store(fs.rename(&new, &root.join(DATABASE)))?;
    store(fs.sync_dir(root))?;
    Ok(Some(folder))
}

pub(crate) fn rebuild(
    root: &Path,
    fs: &dyn FileSystem,
    _lock: &Lock,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Rebuilt> {
    if let Some(kept) = finish_switch(root, fs)? {
        let kept = Rebuilt {
            kept,
            ..Default::default()
        };
        return Ok(kept);
    }
    // From one that was cut off, or for looking. Nothing here is the only copy of anything.
    let work = root.join("tmp");
    fs.create_dir(&work)
        .map_err(Error::io("make a temporary folder"))?;
    for file in work.read_dir().into_iter().flatten().flatten() {
        let _ = fs.remove(&file.path());
    }
    let copy = work.join(NEW);
    let (mut db, backup) = health::copy_database(root, &copy, fs)?;
    let mut work = Work {
        root,
        fs,
        done: Rebuilt {
            backup,
            ..Default::default()
        },
        start: now(),
    };
    work.fill(&mut db, progress)?;
    let changes = Record::read(root).max(health::changes(&db)?) + 1;
    db.execute("UPDATE state SET changes = ?1", [changes])?;
    // All in one file, which is then complete.
    db.pragma_update_and_check(None, "journal_mode", "DELETE", |_| Ok(()))?;
    db.close().map_err(|e| Error::from(e.1))?;
    let ready = std::fs::File::options()
        .write(true)
        .open(&copy)
        .and_then(|f| f.sync_all());
    ready.map_err(Error::io("store the database"))?;
    fs.rename(&copy, &root.join(NEW))
        .map_err(Error::io("store the database"))?;
    work.done.kept = finish_switch(root, fs)?.unwrap_or_default();
    Ok(work.done)
}

struct Work<'a> {
    root: &'a Path,
    fs: &'a dyn FileSystem,
    done: Rebuilt,
    start: UnixTime,
}

fn path_time(path: &Path) -> Option<UnixTime> {
    let time = path.metadata().ok()?.modified().ok()?;
    let since = time.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_secs()).ok()
}

impl Work<'_> {
    fn fill(&mut self, db: &mut Connection, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
        let ids = |sql: &str| -> Result<HashSet<i64>> {
            let mut query = db.prepare(sql)?;
            let ids = query.query_map([], |r| r.get(0))?;
            Ok(ids.collect::<rusqlite::Result<_>>()?)
        };
        let images = ids("SELECT ifnull(file, id) FROM image")?;
        let conflicts = ids("SELECT id FROM conflict")?;
        let quarantined = ids("SELECT id FROM quarantine")?;
        let attached = ids("SELECT id FROM attachment")?;
        let all = |folder: &str| numbered(&self.root.join(folder));
        let (files, others, attachments) = (all(IMAGES), all(CONFLICTS), all(ATTACHMENTS));
        let last = [&files, &others, &attachments]
            .into_iter()
            .filter_map(|f| f.last());
        let last = last.map(|f| f.0).max();
        let unknown = attachments.iter().filter(|f| !attached.contains(&f.0));
        self.done.attachments = unknown.count() as u32;
        // Those that may be an image come first.
        let files = files.into_iter().filter(|f| !images.contains(&f.0));
        let others = others.into_iter().filter(|f| !conflicts.contains(&f.0));
        let left: Vec<_> = files.chain(others).collect();
        let total = left.len() as u64;
        for (n, batch) in left.chunks(BATCH).enumerate() {
            progress((n * BATCH) as u64, total);
            let tx = db.transaction()?;
            let mut touched = Touched::default();
            for (id, path) in batch {
                self.adopt(&tx, FileId(*id), path, &mut touched)?;
            }
            store::regroup(&tx, &touched)?;
            tx.commit()?;
        }
        progress(total, total);
        let tx = db.transaction()?;
        self.drop_missing(&tx)?;
        for (id, path) in numbers(&self.root.join(QUARANTINE)) {
            if !quarantined.contains(&id) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let reason = "found when the database was made again";
                let sql = "INSERT INTO quarantine (id, original_name, reason, date)
                     VALUES (?1, ?2, ?3, ?4)";
                tx.execute(sql, params![id, name, reason, now()])?;
            }
        }
        // Nothing is swept away because of it, and no number is used again. What the old
        // database has forgotten may have had any number up to that of the last file.
        tx.execute("DELETE FROM pending", [])?;
        for table in ["patient", "study", "series", "album", "pending"] {
            let sql = "SELECT ifnull(max(seq), 0) FROM sqlite_sequence WHERE name = ?1";
            let seq: i64 = tx.query_row(sql, [table], |r| r.get(0))?;
            let next = seq.saturating_add(last.unwrap_or(0)).saturating_add(1024);
            tx.execute("DELETE FROM sqlite_sequence WHERE name = ?1", [table])?;
            let sql = "INSERT INTO sqlite_sequence (name, seq) VALUES (?1, ?2)";
            tx.execute(sql, params![table, next])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn is_there(&self, e: &Existing) -> bool {
        let path = match &e.path {
            Some(path) => PathBuf::from(path),
            None => stored_path(self.root, IMAGES, e.file),
        };
        path.metadata()
            .is_ok_and(|m| e.path.is_some() || m.len() == e.size)
    }

    /// Give a file of the library the row that it lacks.
    fn adopt(
        &mut self,
        tx: &Transaction,
        id: FileId,
        path: &Path,
        touched: &mut Touched,
    ) -> Result<()> {
        let file = match parse::parse(path) {
            Ok(file) => file,
            // It has gone meanwhile.
            Err(FileProblem::Io(std::io::ErrorKind::NotFound)) => return Ok(()),
            Err(_) => {
                self.done.unreadable += 1;
                return Ok(());
            }
        };
        let Ok(size) = path.metadata().map(|m| m.len()) else {
            self.done.unreadable += 1;
            return Ok(());
        };
        let used = "SELECT EXISTS (SELECT 1 FROM image WHERE id = ?1)
             OR EXISTS (SELECT 1 FROM conflict WHERE id = ?1)";
        let used: bool = tx.prepare_cached(used)?.query_row([id], |r| r.get(0))?;
        match store::find_image(tx, &file)? {
            Some(e) if self.is_there(&e) => {
                let own = match &e.path {
                    Some(path) => PathBuf::from(path),
                    None => stored_path(self.root, IMAGES, e.file),
                };
                match compare::difference(&own, path) {
                    Some(kind) if !used => self.add_conflict(tx, id, path, size, e.image, kind)?,
                    _ => self.done.spare += 1,
                }
            }
            Some(e) => {
                self.move_to(IMAGES, id, path)?;
                store::replace_file(tx, &e, &file, &stored(id, size), touched)?;
                self.done.images += 1;
            }
            None if used => self.done.spare += 1,
            None => self.add_image(tx, id, path, size, &file, touched)?,
        }
        Ok(())
    }

    fn add_image(
        &mut self,
        tx: &Transaction,
        id: FileId,
        path: &Path,
        size: u64,
        file: &Parsed,
        touched: &mut Touched,
    ) -> Result<()> {
        self.move_to(IMAGES, id, path)?;
        // As if it had arrived now: when it did is not known, and studies that seem old are
        // proposed for deletion.
        let now = now();
        let study = store::insert_image(tx, file, &stored(id, size), now, touched)?;
        // The copy was most likely made when it arrived. Shown, but nothing depends on it.
        let made = path_time(&stored_path(self.root, IMAGES, id)).unwrap_or(now);
        tx.prepare_cached(
            "UPDATE study SET original_added = ?2 WHERE id = ?1 AND date_added >= ?3
             AND ?2 < ifnull(original_added, date_added)",
        )?
        .execute(params![study, made, self.start])?;
        self.done.images += 1;
        Ok(())
    }

    fn add_conflict(
        &mut self,
        tx: &Transaction,
        id: FileId,
        path: &Path,
        size: u64,
        image: ImageId,
        kind: ConflictKind,
    ) -> Result<()> {
        let Ok(hash) = content::hash(path) else {
            self.done.unreadable += 1;
            return Ok(());
        };
        if conflict::find(tx, image, &hash, path)?.is_some() {
            self.done.spare += 1;
            return Ok(());
        }
        self.move_to(CONFLICTS, id, path)?;
        let name = path.file_name().unwrap_or_default();
        let row = conflict::Row {
            id: ConflictId(id.0),
            image,
            path: None,
            original_name: name.to_string_lossy().into_owned(),
            origin: ConflictOrigin::Import,
            kind,
            date: now(),
            size,
            hash,
        };
        conflict::insert(tx, &row)?;
        self.done.conflicts += 1;
        Ok(())
    }

    /// Images and conflicts have folders of their own. The number stays.
    fn move_to(&self, kind: &str, id: FileId, path: &Path) -> Result<()> {
        let to = stored_path(self.root, kind, id);
        if to == path {
            return Ok(());
        }
        let io = Error::io("move a file of the library");
        if to.exists() {
            return Err(io(std::io::ErrorKind::AlreadyExists.into()));
        }
        let folder = to.parent().unwrap_or(self.root);
        self.fs
            .create_dir(folder)
            .and_then(|()| self.fs.rename(path, &to))
            .map_err(io)
    }

    /// Most likely they were deleted, and the old database has forgotten that.
    fn drop_missing(&mut self, tx: &Transaction) -> Result<()> {
        let rows = |sql: &str| -> Result<Vec<(i64, FileId, StudyId)>> {
            let mut query = tx.prepare(sql)?;
            let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let gone = |kind, id| matches!(stored_path(self.root, kind, id).try_exists(), Ok(false));
        let mut studies = BTreeSet::new();
        let images = "SELECT id, ifnull(file, id), study FROM image WHERE path IS NULL";
        for (id, file, study) in rows(images)? {
            if gone(IMAGES, file) {
                tx.execute("DELETE FROM image WHERE id = ?1", [id])?;
                studies.insert(study);
                self.done.missing += 1;
            }
        }
        let conflicts = "SELECT c.id, c.id, i.study FROM conflict c JOIN image i ON i.id = c.image
             WHERE c.path IS NULL";
        for (id, file, _) in rows(conflicts)? {
            if gone(CONFLICTS, file) {
                tx.execute("DELETE FROM conflict WHERE id = ?1", [id])?;
            }
        }
        for (id, file, _) in rows("SELECT id, id, study FROM attachment")? {
            if gone(ATTACHMENTS, file) {
                tx.execute("DELETE FROM attachment WHERE id = ?1", [id])?;
            }
        }
        merge::restore(tx, self.root)?;
        person::restore(tx, self.root)?;
        store::drop_empty(tx)?;
        studies
            .into_iter()
            .try_for_each(|s| store::refresh_study(tx, s))
    }
}

/// The hash is made when it is needed. Reading all files would take long.
fn stored(file: FileId, size: u64) -> Stored<'static> {
    Stored {
        file,
        path: None,
        size,
        hash: None,
        modified: None,
    }
}
