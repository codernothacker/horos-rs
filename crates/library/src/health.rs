//! Whether the database is as new as the files beside it.
//!
//! SQLite takes a write-ahead log that is damaged or missing for an empty one, so the
//! database can be older than the library without an error. Writing to it then would do
//! harm: its journal gives numbers out again that name files, and the sweep would remove
//! files that it does not know. So this is found out before anything is written.
//!
//! There is no guessing. Numbers are written to the database before a file gets one, so a
//! file with a higher number than the database has given out proves that it is older. And
//! `library.state` holds the number of changes, written after each commit.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension};

use crate::error::{Error, Result};
use crate::fs::FileSystem;
use crate::inner::{ATTACHMENTS, CONFLICTS, IMAGES, QUARANTINE};
use crate::model::UnixTime;
use crate::{backup, schema};

pub(crate) const DATABASE: &str = "library.sqlite";
/// All that belong to a database.
pub(crate) const PARTS: [&str; 3] = [DATABASE, "library.sqlite-wal", "library.sqlite-shm"];

/// What is wrong with the database of a library that was opened read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loss {
    /// It cannot be read at all. Otherwise it is older than the files beside it.
    pub damaged: bool,
    /// Images that it still lists.
    pub images: u64,
    /// Files in the library folder.
    pub files: u64,
    /// When the copy of the database was made that has more than the database has now, see
    /// [`crate::Library::back_up`]. [`crate::Library::rebuild`] uses it.
    pub backup: Option<UnixTime>,
}

impl std::fmt::Display for Loss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { images, files, .. } = self;
        if self.damaged {
            return write!(
                f,
                "The database of the library is damaged. The library folder holds {files} files."
            );
        }
        write!(
            f,
            "The database of the library is older than the library: the latest changes are \
             missing. It lists {images} images, and the library folder holds {files} files."
        )
    }
}

/// The number of changes, beside the database.
pub(crate) struct Record(Option<File>);

impl Record {
    const LENGTH: usize = 33;

    fn path(root: &Path) -> PathBuf {
        root.join("library.state")
    }

    /// Keeps nothing.
    pub fn none() -> Self {
        Self(None)
    }

    pub fn open(root: &Path) -> Self {
        let mut options = File::options();
        let options = options.create(true).truncate(false).write(true);
        Self(options.open(Self::path(root)).ok())
    }

    /// Without waiting for the disk: after a power failure it may be older, which does no
    /// harm. It is only ever newer than the database if that has lost something.
    pub fn write(&mut self, changes: i64) {
        if let Some(file) = &mut self.0 {
            let line = format!("{changes:016x}{:016x}\n", !changes);
            let done = file.seek(SeekFrom::Start(0));
            let _ = done.and_then(|_| file.write_all(line.as_bytes()));
        }
    }

    /// 0 if there is none or it is not complete.
    pub fn read(root: &Path) -> i64 {
        let read = || {
            let mut text = String::new();
            let file = File::open(Self::path(root)).ok()?;
            file.take(100).read_to_string(&mut text).ok()?;
            if text.len() != Self::LENGTH {
                return None;
            }
            let number = |at| u64::from_str_radix(text.get(at)?, 16).ok();
            let (n, check) = (number(0..16)?, number(16..32)?);
            (n == !check).then(|| i64::try_from(n).ok())?
        };
        read().unwrap_or(0)
    }
}

/// The number of changes that a database holds.
pub(crate) fn changes(db: &Connection) -> rusqlite::Result<i64> {
    // Without the table before version 3.
    let sql = "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'state')";
    if !db.query_row(sql, [], |r| r.get(0))? {
        return Ok(0);
    }
    db.query_row("SELECT changes FROM state", [], |r| r.get(0))
}

/// The files of the library in one of its folders, by number.
pub(crate) fn numbered(folder: &Path) -> Vec<(i64, PathBuf)> {
    let mut out = Vec::new();
    for shard in shards(folder) {
        out.extend(numbers(&shard.1));
    }
    out.sort();
    out
}

fn shards(folder: &Path) -> Vec<(i64, PathBuf)> {
    let entries = folder.read_dir().into_iter().flatten().flatten();
    let shards = entries.filter_map(|e| {
        let n = i64::from_str_radix(e.file_name().to_str()?, 16).ok()?;
        Some((n, e.path()))
    });
    shards.collect()
}

pub(crate) fn numbers(folder: &Path) -> Vec<(i64, PathBuf)> {
    let entries = folder.read_dir().into_iter().flatten().flatten();
    let files = entries.filter_map(|e| {
        let name = e.file_name();
        let name = name.to_str()?;
        let name = name.strip_suffix(".dcm").or(name.strip_suffix(".bin"))?;
        // Shorter ones are not ours.
        let n = i64::from_str_radix(name, 16)
            .ok()
            .filter(|_| name.len() >= 8)?;
        Some((n, e.path()))
    });
    files.collect()
}

/// The highest number of a file, without looking into every folder.
fn highest(folder: &Path) -> i64 {
    let mut shards = shards(folder);
    shards.sort_by_key(|s| std::cmp::Reverse(s.0));
    let highest = |s: &(i64, PathBuf)| numbers(&s.1).into_iter().map(|f| f.0).max();
    shards.iter().find_map(highest).unwrap_or(0)
}

#[derive(Default)]
struct Known {
    version: i64,
    changes: i64,
    files: i64,
    quarantined: i64,
    images: u64,
}

/// Reads without a trace: neither the database nor its log is changed, also not on closing.
pub(crate) fn read_only(database: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(database, flags)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(db)
}

fn ask(root: &Path) -> rusqlite::Result<Known> {
    let db = read_only(&root.join(DATABASE))?;
    let version = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 {
        return Ok(Known::default());
    }
    let last = |table: &str| {
        let sql = "SELECT seq FROM sqlite_sequence WHERE name = ?1";
        let found = db.query_row(sql, [table], |r| r.get(0)).optional();
        found.map(Option::unwrap_or_default)
    };
    Ok(Known {
        version,
        changes: changes(&db)?,
        files: last("pending")?,
        quarantined: last("quarantine")?,
        images: db.query_row("SELECT count(*) FROM image", [], |r| r.get::<_, i64>(0))? as u64,
    })
}

fn is_damage(e: &rusqlite::Error) -> bool {
    matches!(
        e.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// An empty one is what a crash leaves while a library is made, and not opened: SQLite
/// would remove its log.
fn is_empty(root: &Path) -> bool {
    match root.join(DATABASE).metadata() {
        Ok(meta) => meta.is_file() && meta.len() == 0,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// `None` if the database is as new as the files. Changes nothing.
pub(crate) fn examine(root: &Path) -> Result<Option<Loss>> {
    let known = if is_empty(root) {
        Ok(Known::default())
    } else {
        ask(root)
    };
    let known = match known {
        Ok(known) => Some(known),
        Err(e) if is_damage(&e) => None,
        Err(e) => return Err(e.into()),
    };
    if let Some(known) = &known {
        schema::check_version(known.version)?;
        let complete = Record::read(root) <= known.changes
            && [IMAGES, CONFLICTS, ATTACHMENTS]
                .iter()
                .all(|kind| highest(&root.join(kind)) <= known.files)
            && numbers(&root.join(QUARANTINE))
                .iter()
                .all(|q| q.0 <= known.quarantined);
        if complete {
            return Ok(None);
        }
    }
    Ok(Some(Loss {
        damaged: known.is_none(),
        backup: backup::newer_than(root, known.as_ref().map_or(-1, |k| k.changes)),
        images: known.map_or(0, |k| k.images),
        files: numbered(&root.join(IMAGES)).len() as u64,
    }))
}

/// Copy what can still be read of the database to a new file, in the form of this version. If
/// a backup has more, that one, and then its time.
pub(crate) fn copy_database(
    root: &Path,
    to: &Path,
    fs: &dyn FileSystem,
) -> Result<(Connection, Option<UnixTime>)> {
    // More than none, also without any change.
    let mut have = -1;
    if !is_empty(root) {
        let copied = read_only(&root.join(DATABASE)).and_then(|db| {
            let to = to.to_str().ok_or(rusqlite::Error::InvalidQuery)?;
            db.execute("VACUUM INTO ?1", [to])
        });
        match copied {
            Ok(_) => have = changes(&Connection::open(to)?)?,
            Err(e) if is_damage(&e) => {
                // What came of it is of no use. A new one is made below.
                if to.exists() {
                    fs.remove(to)
                        .map_err(Error::io("remove a temporary file"))?;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    let aside = to.with_extension("backup");
    let time = backup::restore(root, have, &aside, fs)?;
    if time.is_some() {
        if to.exists() {
            fs.remove(to)
                .map_err(Error::io("remove a temporary file"))?;
        }
        fs.rename(&aside, to)
            .map_err(Error::io("copy the backup of the database"))?;
    }
    let mut db = Connection::open(to)?;
    schema::configure(&db)?;
    schema::migrate(&mut db)?;
    Ok((db, time))
}
