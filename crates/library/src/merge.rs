//! Studies that are shown as one, see [`crate::Library::merge_studies`].
//!
//! Only the database knows of it: `study.merged_into` names the study that a part was merged
//! into, and `study.merged_root` the one that is shown, which differs when that was merged
//! again. The rows of the studies, their patients and their images stay as they were, so an
//! import finds them by their own identity, and undoing it is taking the link away.
//!
//! The links are in a file beside the database as well, for when the database is lost. It
//! never has a link that the database does not have: that could show the images of two
//! patients as one after the user had parted them. So a new link is written there after the
//! commit, and one that ends is taken out before.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::inner::{Inner, expect_study, now};
use crate::model::{MergedFrom, StudyId, StudyPart, UnixTime};
use crate::search;

const FILE: &str = "library.merges";

/// The study that this one is shown in, or itself. `None` when there is none.
pub(crate) fn shown(db: &Connection, study: StudyId) -> Result<Option<StudyId>> {
    let mut query = db.prepare_cached("SELECT ifnull(merged_root, id) FROM study WHERE id = ?1")?;
    Ok(query.query_row([study], |r| r.get(0)).optional()?)
}

/// The study and all that are shown in it, itself first and then in the order they were merged.
/// Of a part or an unknown study only itself.
pub(crate) fn members(db: &Connection, study: StudyId) -> Result<Vec<StudyId>> {
    let mut query =
        db.prepare_cached("SELECT id FROM study WHERE merged_root = ?1 ORDER BY merged_at, id")?;
    let parts = query.query_map([study], |r| r.get(0))?;
    let mut all = vec![study];
    for part in parts {
        all.push(part?);
    }
    Ok(all)
}

/// The studies with all that is shown in them, once each.
pub(crate) fn with_members(db: &Connection, studies: &[StudyId]) -> Result<Vec<StudyId>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for study in studies {
        let all = members(db, *study)?;
        out.extend(all.into_iter().filter(|m| seen.insert(*m)));
    }
    Ok(out)
}

/// About a part, for the series that come from it.
pub(crate) fn from(db: &Connection, part: StudyId) -> Result<Option<MergedFrom>> {
    let Some(study) = search::separate(db, part)? else {
        return Ok(None);
    };
    let mut query = db.prepare_cached(
        "SELECT s.patient <> r.patient FROM study s JOIN study r ON r.id = s.merged_root
         WHERE s.id = ?1",
    )?;
    let other = query.query_row([part], |r| r.get(0)).optional()?;
    Ok(Some(MergedFrom {
        study,
        other_patient: other.unwrap_or(false),
    }))
}

pub(crate) fn has_parts(db: &Connection, study: StudyId) -> Result<bool> {
    let mut query =
        db.prepare_cached("SELECT EXISTS (SELECT 1 FROM study WHERE merged_root = ?1)")?;
    Ok(query.query_row([study], |r| r.get(0))?)
}

/// Whether anything is merged at all.
pub(crate) fn any(db: &Connection) -> Result<bool> {
    let mut query =
        db.prepare_cached("SELECT EXISTS (SELECT 1 FROM study WHERE merged_root IS NOT NULL)")?;
    Ok(query.query_row([], |r| r.get(0))?)
}

/// Brings `merged_root` up to date after links or studies have changed.
pub(crate) fn mend(db: &Connection) -> Result<()> {
    db.execute_batch(
        "UPDATE study SET merged_into = NULL, merged_root = NULL, merged_at = NULL
         WHERE merged_into IS NOT NULL AND merged_into NOT IN (SELECT id FROM study);
         WITH RECURSIVE up(id, root) AS (
            SELECT id, id FROM study WHERE merged_into IS NULL
                AND id IN (SELECT merged_into FROM study WHERE merged_into IS NOT NULL)
            UNION ALL
            SELECT s.id, up.root FROM up JOIN study s ON s.merged_into = up.id)
         UPDATE study SET merged_root = (SELECT root FROM up WHERE up.id = study.id)
         WHERE merged_into IS NOT NULL;",
    )?;
    Ok(())
}

/// Deletes studies without images. One that others were merged into stays while they are there;
/// when it is a part itself, they go to the study that it was merged into.
pub(crate) fn drop_empty_studies(db: &Connection) -> Result<()> {
    if any(db)? {
        const EMPTY: &str = "id NOT IN (SELECT study FROM image)";
        loop {
            let moved = db.execute(
                &format!(
                    "UPDATE study SET merged_into =
                        (SELECT u.merged_into FROM study u WHERE u.id = study.merged_into)
                     WHERE merged_into IN (SELECT id FROM study
                        WHERE merged_into IS NOT NULL AND {EMPTY})"
                ),
                [],
            )?;
            let gone = db.execute(
                &format!(
                    "DELETE FROM study WHERE {EMPTY} AND id NOT IN
                        (SELECT merged_into FROM study WHERE merged_into IS NOT NULL)"
                ),
                [],
            )?;
            if moved + gone == 0 {
                break;
            }
        }
        return mend(db);
    }
    db.execute(
        "DELETE FROM study WHERE id NOT IN (SELECT study FROM image)",
        [],
    )?;
    Ok(())
}

pub(crate) fn merge(library: &Inner, into: StudyId, others: &[StudyId]) -> Result<()> {
    library.write(|tx| {
        let known = |id| shown(tx, id)?.ok_or(Error::NotFound("study"));
        let into = known(into)?;
        let mut parts = BTreeSet::new();
        for other in others {
            parts.insert(known(*other)?);
        }
        parts.remove(&into);
        if parts.is_empty() {
            return Err(Error::NothingToMerge);
        }
        let all: Vec<StudyId> = parts.iter().copied().chain([into]).collect();
        let locked: Vec<StudyId> = all
            .iter()
            .copied()
            .filter_map(|s| is_locked(tx, s).map(|l| l.then_some(s)).transpose())
            .collect::<Result<_>>()?;
        if !locked.is_empty() {
            return Err(Error::Locked(locked));
        }
        for part in parts {
            tx.execute(
                "UPDATE study SET merged_into = ?2, merged_at = ?3 WHERE id = ?1",
                params![part, into, now()],
            )?;
        }
        mend(tx)
    })?;
    note(library);
    Ok(())
}

/// Whether it or a part of it is locked.
fn is_locked(db: &Connection, study: StudyId) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM study
        WHERE (id = ?1 OR merged_root = ?1) AND locked <> 0)";
    Ok(db.query_row(sql, [study], |r| r.get(0))?)
}

pub(crate) fn undo(library: &Inner, parts: &[StudyId]) -> Result<()> {
    let done = library.write(|tx| {
        for part in parts {
            expect_study(tx, *part)?;
            let root = shown(tx, *part)?.unwrap_or(*part);
            if is_locked(tx, root)? {
                return Err(Error::Locked(vec![root]));
            }
            tx.execute(
                "UPDATE study SET merged_into = NULL, merged_root = NULL, merged_at = NULL
                 WHERE id = ?1",
                [part],
            )?;
        }
        // One that had only the images of its parts left has none now.
        crate::store::drop_empty(tx)?;
        mend(tx)?;
        write(library, &links(tx)?).map_err(Error::io("note which studies are merged"))
    });
    if done.is_err() {
        note(library);
    }
    done
}

pub(crate) fn parts(db: &Connection, study: StudyId) -> Result<Vec<StudyPart>> {
    let mut query = db.prepare_cached(
        "SELECT id, ifnull(merged_at, 0) FROM study WHERE merged_into = ?1 ORDER BY merged_at, id",
    )?;
    let rows = query.query_map([study], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let rows: Vec<(StudyId, UnixTime)> = rows.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, merged) in rows {
        let inside = parts(db, id)?;
        if let Some(study) = search::separate(db, id)? {
            out.push(StudyPart {
                study,
                merged,
                parts: inside,
            });
        }
    }
    Ok(out)
}

// The file beside the database

/// A study by what it is in every database: the keys of its patient and its own.
type Name = (String, String);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Link {
    part: Name,
    into: Name,
    at: UnixTime,
}

fn links(db: &Connection) -> Result<Vec<Link>> {
    let mut query = db.prepare(
        "SELECT p.key, s.key, q.key, t.key, ifnull(s.merged_at, 0)
         FROM study s JOIN patient p ON p.id = s.patient
            JOIN study t ON t.id = s.merged_into JOIN patient q ON q.id = t.patient
         ORDER BY s.id",
    )?;
    let rows = query.query_map([], |r| {
        Ok(Link {
            part: (r.get(0)?, r.get(1)?),
            into: (r.get(2)?, r.get(3)?),
            at: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read(root: &Path) -> Option<Vec<Link>> {
    let bytes = std::fs::read(root.join(FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write(library: &Inner, links: &[Link]) -> std::io::Result<()> {
    let path = library.root.join(FILE);
    if read(&library.root).unwrap_or_default() == links && (path.exists() || links.is_empty()) {
        return Ok(());
    }
    library.write_cache(&path, &serde_json::to_vec(links)?)
}

/// Brings the file up to date. If that fails, it is tried again with the next change and when
/// the library is opened; until then only a lost database would tell the difference.
pub(crate) fn note(library: &Inner) {
    let links = links(&library.read());
    if let Ok(links) = links {
        let _ = write(library, &links);
    }
}

/// For a database that is made again: exactly the links that the file has. An older database
/// may have some that have ended. Without a file it stays as it is.
pub(crate) fn restore(db: &Connection, root: &Path) -> Result<()> {
    let Some(links) = read(root) else {
        return Ok(());
    };
    db.execute(
        "UPDATE study SET merged_into = NULL, merged_root = NULL, merged_at = NULL
         WHERE merged_into IS NOT NULL",
        [],
    )?;
    let find = |name: &Name| -> Result<Option<StudyId>> {
        let mut query = db.prepare_cached(
            "SELECT s.id FROM study s JOIN patient p ON p.id = s.patient
             WHERE p.key = ?1 AND s.key = ?2",
        )?;
        let found = query.query_row([&name.0, &name.1], |r| r.get(0));
        Ok(found.optional()?)
    };
    let mut into = HashMap::new();
    for link in links {
        let (Some(part), Some(target)) = (find(&link.part)?, find(&link.into)?) else {
            continue;
        };
        // No circle, whatever the file says.
        let mut at = Some(target);
        while let Some(study) = at.filter(|s| *s != part) {
            at = into.get(&study).copied();
        }
        if at.is_some() || into.contains_key(&part) {
            continue;
        }
        into.insert(part, target);
        db.execute(
            "UPDATE study SET merged_into = ?2, merged_at = ?3 WHERE id = ?1",
            params![part, target, link.at],
        )?;
    }
    mend(db)
}
