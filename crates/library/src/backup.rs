//! Copies of the database for the case that it is lost, see [`crate::Library::back_up`].
//!
//! A new database can be made from the files, but no file knows about comments, states,
//! albums and key images. The copies do. They hold patient names like the database, so they
//! stay in the folder of the library.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::backup::{Backup, StepResult};

use crate::error::{Error, Result};
use crate::fs::FileSystem;
use crate::health;
use crate::inner::now;
use crate::model::UnixTime;
use crate::schema;

const FOLDER: &str = "backups";
const DAY: i64 = 86_400;
/// One for each of the last days on which there was something to copy.
const DAYS: usize = 3;
/// And one that is older, in case a mistake is only noticed later.
const OLDEST: i64 = 14 * DAY;
/// Stays free after a copy. A full disk does more harm than a missing copy.
const FREE: u64 = 1 << 30;
/// Pages copied at a time, 2 MB. Between them the copy can be cancelled.
const PAGES: i32 = 512;

const ACTION: &str = "make a backup of the database";

/// What opening a library of an older version has done, see [`crate::Library::upgraded`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Upgraded {
    pub from: i64,
    pub to: i64,
    /// The database as it was. It stays until the next upgrade. `None` when nobody wanted it.
    pub copy: Option<PathBuf>,
}

/// What [`crate::Library::back_up`] has done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackedUp {
    /// A copy was made and checked.
    Made,
    /// The newest copy is as new as the database, or young enough.
    NotNeeded,
    NoRoom,
    Cancelled,
}

/// The copies in the folder of a library, newest first.
pub(crate) fn list(root: &Path) -> Vec<(UnixTime, PathBuf)> {
    let entries = root.join(FOLDER).read_dir().into_iter().flatten().flatten();
    let copies = entries.filter_map(|e| {
        let name = e.file_name();
        let time = name.to_str()?.strip_prefix("library-")?;
        let time = time.strip_suffix(".sqlite")?.parse().ok()?;
        Some((time, e.path()))
    });
    let mut copies: Vec<_> = copies.collect();
    copies.sort_by_key(|c| std::cmp::Reverse(c.0));
    copies
}

/// The number of changes in a copy that is complete and has a form that this version knows.
pub(crate) fn check(path: &Path) -> Option<i64> {
    let db = health::read_only(path).ok()?;
    let version = db.pragma_query_value(None, "user_version", |r| r.get(0));
    schema::check_version(version.ok().filter(|v| *v > 0)?).ok()?;
    let fine: String = db
        .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
        .ok()?;
    (fine == "ok").then(|| health::changes(&db).ok())?
}

/// The newest copy that seems to have more than the database. Quick: the copy itself is only
/// checked when it is used.
pub(crate) fn newer_than(root: &Path, changes: i64) -> Option<UnixTime> {
    let found = list(root).into_iter().find(|(_, path)| {
        let db = health::read_only(path).ok();
        let known = db.and_then(|db| health::changes(&db).ok());
        known.is_some_and(|n| n > changes)
    });
    found.map(|c| c.0)
}

/// Put the newest good copy with more changes than this in a new file. The copy stays.
pub(crate) fn restore(
    root: &Path,
    changes: i64,
    to: &Path,
    fs: &dyn FileSystem,
) -> Result<Option<UnixTime>> {
    for (time, path) in list(root) {
        if check(&path).is_some_and(|n| n > changes) {
            let copied = fs.copy(&path, to);
            copied.map_err(Error::io("copy the backup of the database"))?;
            return Ok(Some(time));
        }
    }
    Ok(None)
}

/// Those that are no longer wanted. The first is the newest and always stays.
fn surplus(copies: &[(UnixTime, PathBuf)], now: UnixTime) -> Vec<&Path> {
    let mut days = Vec::new();
    let mut rest = Vec::new();
    for copy in copies {
        let day = copy.0.div_euclid(DAY);
        if days.len() < DAYS && days.last() != Some(&day) {
            days.push(day);
        } else {
            rest.push(copy);
        }
    }
    let last = days.last().copied().unwrap_or(0);
    // Of the days before, the oldest one that is not too old. It stays until it is.
    let before = |c: &&(UnixTime, PathBuf)| c.0.div_euclid(DAY) < last;
    let mut before = rest.iter().copied().filter(before);
    let first = before.clone().next();
    let old = before.rfind(|c| now - c.0 <= OLDEST).or(first);
    let unwanted = rest.into_iter().filter(|c| Some(*c) != old);
    unwanted.map(|c| c.1.as_path()).collect()
}

pub(crate) fn back_up(
    root: &Path,
    fs: &dyn FileSystem,
    age: Duration,
    cancel: &AtomicBool,
) -> Result<BackedUp> {
    let from = health::read_only(&root.join(health::DATABASE))?;
    // All of it is read at this moment. Others can go on writing meanwhile.
    let from = from.unchecked_transaction()?;
    let changes = health::changes(&from)?;
    let copies = list(root);
    let time = now();
    if let Some((newest, path)) = copies.first() {
        let young = time.saturating_sub(*newest) < age.as_secs() as i64 && *newest <= time;
        let same = || {
            let db = health::read_only(path);
            db.is_ok_and(|db| health::changes(&db).is_ok_and(|n| n == changes))
        };
        if young || same() {
            return Ok(BackedUp::NotNeeded);
        }
    }
    let size = size_of(&from)?;
    let free = fs.available_space(root).map_err(Error::io(ACTION))?;
    if free < size + FREE {
        return Ok(BackedUp::NoRoom);
    }
    let made = store(&from, root, fs, &format!("library-{time}.sqlite"), cancel);
    if !matches!(made, Ok(Some(_))) {
        return made.map(|_| BackedUp::Cancelled);
    }
    for path in surplus(&list(root), time) {
        // It is tried again after the next copy.
        let _ = fs.remove(path);
    }
    Ok(BackedUp::Made)
}

fn size_of(db: &Connection) -> Result<u64> {
    let size: i64 = db.query_row(
        "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
        [],
        |r| r.get(0),
    )?;
    Ok(size as u64)
}

/// Only a complete and checked copy gets into the folder. `None` when it was cancelled.
fn store(
    from: &Connection,
    root: &Path,
    fs: &dyn FileSystem,
    name: &str,
    cancel: &AtomicBool,
) -> Result<Option<PathBuf>> {
    let folder = root.join(FOLDER);
    fs.create_dir(&folder).map_err(Error::io(ACTION))?;
    let copy = root.join("tmp").join(format!("backup-{name}"));
    if copy.exists() {
        // Of a program that was stopped.
        fs.remove(&copy).map_err(Error::io(ACTION))?;
    }
    let made = fill(from, &copy, cancel).and_then(|done| {
        if !done {
            return Ok(None);
        }
        if check(&copy) != Some(health::changes(from)?) {
            return Err(Error::io(ACTION)(std::io::ErrorKind::InvalidData.into()));
        }
        let to = folder.join(name);
        let stored = std::fs::File::options()
            .write(true)
            .open(&copy)
            .and_then(|f| f.sync_all())
            .and_then(|()| fs.rename(&copy, &to))
            .and_then(|()| fs.sync_dir(&folder));
        stored.map_err(Error::io(ACTION))?;
        Ok(Some(to))
    });
    if !matches!(made, Ok(Some(_))) {
        let _ = fs.remove(&copy);
    }
    made
}

/// Copies from before an upgrade: the version, and the file. They are no part of [`list`], so
/// they stay however many others are made.
pub(crate) fn before_upgrades(root: &Path) -> Vec<(i64, PathBuf)> {
    let entries = root.join(FOLDER).read_dir().into_iter().flatten().flatten();
    let copies = entries.filter_map(|e| {
        let name = e.file_name();
        let rest = name.to_str()?.strip_prefix("version-")?;
        let (version, time) = rest.strip_suffix(".sqlite")?.split_once('-')?;
        time.parse::<UnixTime>().ok()?;
        Some((version.parse().ok()?, e.path()))
    });
    copies.collect()
}

/// A copy of a database that is about to be upgraded. Nobody else uses it.
pub(crate) fn before_upgrade(
    db: &Connection,
    version: i64,
    root: &Path,
    fs: &dyn FileSystem,
) -> Result<PathBuf> {
    let free = fs.available_space(root).map_err(Error::io(ACTION))?;
    let needed = size_of(db)? + FREE;
    if free < needed {
        return Err(Error::NoRoomForCopy { needed, free });
    }
    let name = format!("version-{version}-{}.sqlite", now());
    let made = store(db, root, fs, &name, &AtomicBool::new(false))?;
    let made = made.ok_or(Error::io(ACTION)(std::io::ErrorKind::Interrupted.into()))?;
    // Others of this version are from an upgrade that was stopped, and the library was
    // perhaps used since then with the program that made it.
    keep_only(root, fs, &made, |v| v == version);
    Ok(made)
}

/// Removes all other copies of these versions.
pub(crate) fn keep_only(root: &Path, fs: &dyn FileSystem, copy: &Path, of: impl Fn(i64) -> bool) {
    for (version, path) in before_upgrades(root) {
        if of(version) && path != copy {
            // It is tried again after the next upgrade.
            let _ = fs.remove(&path);
        }
    }
}

/// `false` when it was cancelled.
fn fill(from: &Connection, to: &Path, cancel: &AtomicBool) -> Result<bool> {
    let mut db = Connection::open(to)?;
    {
        let backup = Backup::new(from, &mut db)?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            match backup.step(PAGES)? {
                StepResult::Done => break,
                StepResult::More => {}
                // Somebody holds a lock for a moment.
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    // Without a log of its own, so that it is one file.
    db.pragma_update_and_check(None, "journal_mode", "DELETE", |_| Ok(()))?;
    db.close().map_err(|e| Error::from(e.1))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handful_stays_however_long_it_is_used() {
        let mut copies: Vec<(UnixTime, PathBuf)> = Vec::new();
        for day in 0..200 {
            // Twice a day.
            for part in [0, DAY / 3] {
                let time = day * DAY + part;
                copies.insert(0, (time, time.to_string().into()));
                let gone: Vec<PathBuf> = surplus(&copies, time)
                    .into_iter()
                    .map(Path::to_owned)
                    .collect();
                copies.retain(|c| !gone.contains(&c.1));
                assert_eq!(copies[0].0, time);
                assert!(copies.len() <= DAYS + 1, "{copies:?}");
                let ages: Vec<_> = copies.iter().map(|c| day - c.0 / DAY).collect();
                if day >= 20 {
                    assert_eq!(ages[..3], [0, 1, 2]);
                    assert!((3..=14).contains(&ages[3]), "{ages:?}");
                }
            }
        }
        // After a long break nothing is lost at once.
        let left = copies.clone();
        copies.insert(0, (1000 * DAY, "new".into()));
        let gone = surplus(&copies, 1000 * DAY).len();
        assert_eq!(gone, 1);
        assert!(copies.len() - gone >= left.len());
    }
}
