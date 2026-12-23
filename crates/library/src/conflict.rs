//! Files with the SOP Instance UID of an image but other data.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Error, Result};
use crate::inner::{CONFLICTS, IMAGES, Inner, now};
use crate::model::*;
use crate::store::{self, Existing, Stored, Touched};
use crate::{compare, content, parse};

// The order is stored in the database: only add at the end.
const KINDS: [ConflictKind; 4] = [
    ConflictKind::Unknown,
    ConflictKind::Identity,
    ConflictKind::Pixels,
    ConflictKind::Attributes,
];
const ORIGINS: [ConflictOrigin; 3] = [
    ConflictOrigin::Import,
    ConflictOrigin::Received,
    ConflictOrigin::Replaced,
];

pub(crate) struct Row {
    pub id: ConflictId,
    pub image: ImageId,
    /// Only for files indexed in place.
    pub path: Option<String>,
    pub original_name: String,
    pub origin: ConflictOrigin,
    pub kind: ConflictKind,
    pub date: UnixTime,
    pub size: u64,
    pub hash: Vec<u8>,
}

pub(crate) fn insert(db: &Connection, row: &Row) -> Result<()> {
    db.execute(
        "INSERT INTO conflict (id, image, path, original_name, origin, kind, date, size, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            row.id,
            row.image,
            row.path,
            row.original_name,
            ORIGINS.iter().position(|o| *o == row.origin).unwrap_or(0) as i64,
            KINDS.iter().position(|k| *k == row.kind).unwrap_or(0) as i64,
            row.date,
            row.size as i64,
            row.hash,
        ],
    )?;
    Ok(())
}

/// Id, path when indexed in place, and hash.
pub(crate) type Known = (ConflictId, Option<String>, Vec<u8>);

/// The conflict with this content, or else of the one
/// indexed at this path.
pub(crate) fn find(
    db: &Connection,
    image: ImageId,
    hash: &[u8],
    source: &Path,
) -> Result<Option<Known>> {
    let mut query = db.prepare_cached(
        "SELECT id, path, hash FROM conflict WHERE image = ?1 AND (hash = ?2 OR path = ?3)
         ORDER BY hash = ?2 DESC, id LIMIT 1",
    )?;
    Ok(query
        .query_row(params![image, hash, source.to_str()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?)
}

/// Delete the row; the file goes to the journal.
pub(crate) fn forget(db: &Connection, id: ConflictId) -> Result<()> {
    db.execute("INSERT OR IGNORE INTO pending (id) VALUES (?1)", [id])?;
    match db.execute("DELETE FROM conflict WHERE id = ?1", [id])? {
        0 => Err(Error::NotFound("conflict")),
        _ => Ok(()),
    }
}

pub(crate) fn list(library: &Inner) -> Result<Vec<Conflict>> {
    let db = library.read();
    let mut query = db.prepare_cached(
        "SELECT c.id, i.study, c.image, c.path, c.original_name, c.origin, c.kind, c.date, c.size
         FROM conflict c JOIN image i ON i.id = c.image ORDER BY c.id",
    )?;
    let rows = query.query_map([], |r| {
        let id = r.get(0)?;
        let path: Option<String> = r.get(3)?;
        let (origin, kind): (u32, u32) = (r.get(5)?, r.get(6)?);
        Ok(Conflict {
            id,
            study: r.get(1)?,
            image: r.get(2)?,
            indexed: path.is_some(),
            path: path.map_or_else(|| library.conflict_path(id), Into::into),
            original_name: r.get(4)?,
            origin: ORIGINS.get(origin as usize).copied().unwrap_or(ORIGINS[0]),
            kind: KINDS.get(kind as usize).copied().unwrap_or(KINDS[0]),
            date: r.get(7)?,
            size: r.get::<_, i64>(8)? as u64,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A conflict with its hash, and the image it belongs to.
fn both(db: &Connection, id: ConflictId) -> Result<(Row, Existing)> {
    let found = db
        .query_row(
            "SELECT c.image, c.path, c.original_name, c.date, c.size, c.hash,
                i.study, ifnull(i.file, i.id), i.path, i.size, i.hash, i.modified
             FROM conflict c JOIN image i ON i.id = c.image WHERE c.id = ?1",
            [id],
            |r| {
                let image = r.get(0)?;
                let row = Row {
                    id,
                    image,
                    path: r.get(1)?,
                    original_name: r.get(2)?,
                    origin: ConflictOrigin::Import,
                    kind: ConflictKind::Unknown,
                    date: r.get(3)?,
                    size: r.get::<_, i64>(4)? as u64,
                    hash: r.get(5)?,
                };
                let existing = Existing {
                    image,
                    study: r.get(6)?,
                    file: r.get(7)?,
                    path: r.get(8)?,
                    size: r.get::<_, i64>(9)? as u64,
                    hash: r.get(10)?,
                    modified: r.get(11)?,
                };
                Ok((row, existing))
            },
        )
        .optional()?;
    found.ok_or(Error::NotFound("conflict"))
}

impl Row {
    fn stored_at(&self, library: &Inner) -> std::path::PathBuf {
        match &self.path {
            Some(path) => path.into(),
            None => library.conflict_path(self.id),
        }
    }
}

pub(crate) fn differences(library: &Inner, id: ConflictId) -> Result<Differences> {
    let (row, image) = both(&library.read(), id)?;
    let (kept, new) = (library.existing_path(&image), row.stored_at(library));
    compare::differences(&kept, &new).ok_or(Error::Damaged)
}

pub(crate) fn discard(library: &Inner, id: ConflictId) -> Result<()> {
    library.write(|tx| forget(tx, id))?;
    library.sweep()?;
    Ok(())
}

/// Both files are copied to new ids first, which are in the journal. One
/// transaction then changes the rows and puts the old files into the journal.
/// So at every moment the rows point to complete files.
pub(crate) fn use_new(library: &Inner, id: ConflictId) -> Result<Replaced> {
    let new_file = library.take_id()?;
    let old_file = library
        .take_id()
        .inspect_err(|_| library.release(new_file))?;
    let result = swap(library, id, new_file, old_file);
    library.release(new_file);
    library.release(old_file);
    let replaced = result?;
    // What cannot be removed now stays in the journal.
    let _ = library.sweep();
    Ok(replaced)
}

fn swap(library: &Inner, id: ConflictId, new_file: FileId, old_file: FileId) -> Result<Replaced> {
    let (row, image) = both(&library.read(), id)?;
    let read = || Error::io("read a stored file");

    let conflicting = row.stored_at(library);
    let (size, hash) = match &row.path {
        None => library.duplicate(&conflicting, IMAGES, new_file)?,
        Some(_) => (row.size, content::hash(&conflicting).map_err(read())?),
    };
    if hash != row.hash {
        return Err(Error::Damaged);
    }
    let new_path = match &row.path {
        None => library.file_path(new_file),
        Some(_) => conflicting,
    };
    let parsed = parse::parse(&new_path).map_err(|_| Error::Damaged)?;

    // The old file may be missing. Then it cannot become a conflict.
    let replaced = library.existing_path(&image);
    let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let old = match replaced.metadata() {
        Err(e) if missing(&e) => None,
        Err(e) => return Err(read()(e)),
        Ok(meta) => {
            let (size, hash) = match &image.path {
                None => library.duplicate(&replaced, CONFLICTS, old_file)?,
                Some(_) => (meta.len(), content::hash(&replaced).map_err(read())?),
            };
            let name = image.path.as_ref().and_then(|p| Path::new(p).file_name());
            Some(Row {
                id: ConflictId(old_file.0),
                image: image.image,
                path: image.path.clone(),
                original_name: name.map_or_else(String::new, |n| n.to_string_lossy().into()),
                origin: ConflictOrigin::Replaced,
                kind: compare::difference(&new_path, &replaced).unwrap_or(ConflictKind::Unknown),
                date: now(),
                size,
                hash,
            })
        }
    };
    // Others that were compared with the old file.
    let mut kinds = Vec::new();
    for other in list(library)? {
        if other.image == image.image && other.id != id {
            let kind = compare::difference(&new_path, &other.path);
            kinds.push((other.id, kind.unwrap_or(other.kind)));
        }
    }

    library.write(|tx| {
        // Nobody may have changed the two meanwhile.
        let (row_now, image_now) = both(tx, id)?;
        let found = store::find_image(tx, &parsed)?;
        if row_now.hash != row.hash || image_now != image || found.as_ref() != Some(&image) {
            return Err(Error::Damaged);
        }
        let series = |tx: &Connection| -> Result<(SeriesId, u32)> {
            Ok(tx.query_row(
                "SELECT series, frames FROM image WHERE id = ?1",
                [image.image],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        };
        let (series_before, frames_before) = series(tx)?;
        let comment: String = tx.query_row(
            "SELECT comment FROM series WHERE id = ?1",
            [series_before],
            |r| r.get(0),
        )?;
        let stored = Stored {
            file: new_file,
            path: row.path.as_deref(),
            size,
            hash: Some(&hash),
            // Not known to be the state that was hashed.
            modified: None,
        };
        let mut touched = Touched::default();
        let dropped = store::replace_file(tx, &image, &parsed, &stored, &mut touched)?;
        store::regroup(tx, &touched)?;
        forget(tx, id)?;
        let mut conflict = None;
        if let Some(old) = &old {
            let same: Option<ConflictId> = tx
                .query_row(
                    "SELECT id FROM conflict WHERE image = ?1 AND hash = ?2",
                    params![old.image, old.hash],
                    |r| r.get(0),
                )
                .optional()?;
            if same.is_none() {
                insert(tx, old)?;
                tx.execute("DELETE FROM pending WHERE id = ?1", [old.id])?;
            }
            conflict = same.or(Some(old.id));
        }
        for (other, kind) in &kinds {
            let kind = KINDS.iter().position(|k| k == kind).unwrap_or(0) as i64;
            tx.execute(
                "UPDATE conflict SET kind = ?2 WHERE id = ?1",
                params![other, kind],
            )?;
        }
        tx.execute("DELETE FROM pending WHERE id = ?1", [new_file])?;
        let (series_now, frames_now) = series(tx)?;
        // The comment of a series that had only this image.
        if series_now != series_before {
            tx.execute(
                "UPDATE series SET comment = ?2 WHERE id = ?1 AND comment = ''
                 AND NOT EXISTS (SELECT 1 FROM series WHERE id = ?3)",
                params![series_now, comment, series_before],
            )?;
        }
        Ok(Replaced {
            study: image.study,
            image: image.image,
            conflict,
            series_changed: series_now != series_before,
            frame_count_changed: frames_now != frames_before,
            key_images_dropped: dropped,
        })
    })
}
