//! Notes about what earlier imports have taken over, in a database of our own.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use viewer_library::{AlbumId, StudyId};

use crate::error::{Error, Result};

const FILE: &str = "imported.sqlite";
const VERSION: i64 = 1;
const SCHEMA: &str = "
-- Values that were applied to something in the library. The ids of the library are never
-- used again. The value is a hash, so that the texts are not here a second time.
CREATE TABLE applied (
    kind TEXT NOT NULL,
    target INTEGER NOT NULL,
    value BLOB NOT NULL,
    PRIMARY KEY (kind, target, value)
) STRICT, WITHOUT ROWID;
CREATE TABLE album (
    -- Of its name and rule in Horos.
    key BLOB PRIMARY KEY,
    -- NULL when none was made.
    album INTEGER,
    name TEXT NOT NULL,
    rule TEXT
) STRICT, WITHOUT ROWID;
CREATE TABLE report (
    study INTEGER NOT NULL,
    hash BLOB NOT NULL,
    -- Below the folder with the reports, with / between the parts.
    path TEXT NOT NULL,
    PRIMARY KEY (study, hash)
) STRICT, WITHOUT ROWID;
";

/// An album of Horos.
#[derive(Clone, PartialEq, Eq)]
pub struct KeptAlbum {
    /// `None` when none was made. The library may not have it any more.
    pub album: Option<AlbumId>,
    pub name: String,
    /// The rule of a smart album, as Horos had it.
    pub rule: Option<String>,
}

/// A report of Horos: a file, or for Pages also a folder.
#[derive(Clone, PartialEq, Eq)]
pub struct KeptReport {
    pub study: StudyId,
    pub path: PathBuf,
}

/// What earlier imports have kept and the library has no place for.
pub struct Records {
    db: Connection,
    folder: PathBuf,
}

fn failed(e: rusqlite::Error) -> Error {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DiskFull) => Error::DiskFull,
        _ => Error::Records(e),
    }
}

pub(crate) fn key(parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

impl Records {
    /// In [`crate::records_dir`].
    pub fn open(folder: &Path) -> Result<Self> {
        std::fs::create_dir_all(folder).map_err(Error::io("make the folder for the import"))?;
        let mut db = Connection::open(folder.join(FILE)).map_err(failed)?;
        let mut prepare = || -> rusqlite::Result<i64> {
            db.pragma_update(None, "synchronous", "FULL")?;
            let found = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if found == 0 {
                let tx = db.transaction()?;
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", VERSION)?;
                tx.commit()?;
                return Ok(VERSION);
            }
            Ok(found)
        };
        if prepare().map_err(failed)? > VERSION {
            return Err(Error::NewerRecords);
        }
        Ok(Self {
            db,
            folder: folder.to_owned(),
        })
    }

    pub(crate) fn reports_dir(&self) -> PathBuf {
        self.folder.join("reports")
    }

    /// Runs `f` with all its notes in one transaction, which is kept also when `f` fails:
    /// the notes are about things that were done.
    pub(crate) fn batch<T, E: From<Error>>(
        &self,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        self.db.execute_batch("BEGIN IMMEDIATE").map_err(failed)?;
        let result = f();
        self.db.execute_batch("COMMIT").map_err(failed)?;
        result
    }

    pub(crate) fn has(&self, kind: &str, target: i64, value: &[u8]) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM applied
                   WHERE kind = ?1 AND target = ?2 AND value = ?3)";
        let mut query = self.db.prepare_cached(sql).map_err(failed)?;
        query
            .query_row(params![kind, target, value], |r| r.get(0))
            .map_err(failed)
    }

    pub(crate) fn note(&self, kind: &str, target: i64, value: &[u8]) -> Result<()> {
        let sql = "INSERT OR IGNORE INTO applied (kind, target, value) VALUES (?1, ?2, ?3)";
        let mut query = self.db.prepare_cached(sql).map_err(failed)?;
        query
            .execute(params![kind, target, value])
            .map_err(failed)?;
        Ok(())
    }

    pub(crate) fn album(&self, key: &[u8]) -> Result<Option<AlbumId>> {
        let sql = "SELECT album FROM album WHERE key = ?1";
        let found = self
            .db
            .query_row(sql, [key], |r| r.get::<_, Option<i64>>(0));
        let found = found.optional().map_err(failed)?;
        Ok(found.flatten().map(AlbumId))
    }

    pub(crate) fn note_album(&self, key: &[u8], album: &KeptAlbum) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO album (key, album, name, rule) VALUES (?1, ?2, ?3, ?4)";
        let id = album.album.map(|a| a.0);
        self.db
            .execute(sql, params![key, id, album.name, album.rule])
            .map_err(failed)?;
        Ok(())
    }

    pub(crate) fn has_report(&self, study: StudyId, hash: &[u8]) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM report WHERE study = ?1 AND hash = ?2)";
        self.db
            .query_row(sql, params![study.0, hash], |r| r.get(0))
            .map_err(failed)
    }

    pub(crate) fn note_report(&self, study: StudyId, hash: &[u8], path: &str) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO report (study, hash, path) VALUES (?1, ?2, ?3)";
        self.db
            .execute(sql, params![study.0, hash, path])
            .map_err(failed)?;
        Ok(())
    }

    /// Every album that Horos had, by name.
    pub fn albums(&self) -> Result<Vec<KeptAlbum>> {
        let sql = "SELECT album, name, rule FROM album ORDER BY name, key";
        let mut query = self.db.prepare(sql).map_err(failed)?;
        let rows = query.query_map([], |r| {
            Ok(KeptAlbum {
                album: r.get::<_, Option<i64>>(0)?.map(AlbumId),
                name: r.get(1)?,
                rule: r.get(2)?,
            })
        });
        let rows = rows.map_err(failed)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failed)
    }

    /// Every report that was copied. Several of one study are versions of it. The files may
    /// have been changed or deleted since. They come from another program: open them like
    /// something received by mail.
    pub fn reports(&self) -> Result<Vec<KeptReport>> {
        let sql = "SELECT study, path FROM report ORDER BY study, path";
        let mut query = self.db.prepare(sql).map_err(failed)?;
        let folder = self.reports_dir();
        let rows = query.query_map([], |r| {
            let path: String = r.get(1)?;
            Ok(KeptReport {
                study: StudyId(r.get(0)?),
                path: path.split('/').fold(folder.clone(), |p, part| p.join(part)),
            })
        });
        let rows = rows.map_err(failed)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of SQLite would name the folder.
    #[test]
    fn errors_do_not_name_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Qzwfolder");
        std::fs::create_dir_all(folder.join(FILE)).unwrap();
        let text = Records::open(&folder).err().unwrap().to_string();
        assert!(text.contains("(Some("), "{text}");
        assert!(
            !text.contains("folder") && !text.contains("sqlite"),
            "{text}"
        );
    }
}
