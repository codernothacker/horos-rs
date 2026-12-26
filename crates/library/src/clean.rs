//! Which studies could be deleted to save space.

use std::collections::{BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension};

use crate::error::{Error, Result};
use crate::inner::{Inner, now};
use crate::model::{DeleteReport, PatientId, SeriesId, StudyId, UnixTime};
use crate::{merge, person, store};

/// Rules as in Horos, but nothing is ever deleted by itself.
///
/// Studies that are locked, merged, in a manual album, arrived in the last seven days,
/// or with conflicts that wait for a decision are never proposed. The date rules look at all studies of a patient
/// together, so a recent examination protects the older ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutocleanPolicy {
    /// Propose when the last examination is older than this. When both day
    /// limits are set, both have to hold.
    pub study_older_than_days: Option<u32>,
    /// Propose when neither opened nor arrived within this time. What another program knew
    /// about that counts for nothing, so a study just taken over is not proposed.
    pub unopened_for_days: Option<u32>,
    /// Propose the longest unopened studies until this much would be free.
    pub min_free_bytes: Option<u64>,
    /// Spare studies with a comment, note or attachment. On by default.
    pub keep_commented: bool,
}

impl Default for AutocleanPolicy {
    /// Proposes nothing.
    fn default() -> Self {
        Self {
            study_older_than_days: None,
            unopened_for_days: None,
            min_free_bytes: None,
            keep_commented: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanReason {
    Age,
    FreeSpace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanCandidate {
    pub study: StudyId,
    pub reason: CleanReason,
    /// Space that deleting it would free. 0 for files indexed in place.
    pub bytes: u64,
    /// Last opened, or arrived here when that was later.
    pub last_used: UnixTime,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanReport {
    pub deleted: crate::DeleteReport,
    /// Locked, put into an album or with a new conflict since they were
    /// proposed, or gone.
    pub skipped: Vec<StudyId>,
}

/// Studies that arrived more recently are never proposed.
const NEW_DAYS: i64 = 7;
const DAY: i64 = 86400;

pub(crate) fn delete_studies(library: &Inner, studies: &[StudyId]) -> Result<DeleteReport> {
    let report = library.write(|tx| {
        let studies = merge::with_members(tx, studies)?;
        refuse_locked(tx, &studies)?;
        delete(tx, &studies)
    })?;
    finish(library, report)
}

/// Remove the files of what was deleted. After a crash before or in here the
/// journal has them removed on the next start.
fn finish(library: &Inner, mut report: DeleteReport) -> Result<DeleteReport> {
    merge::note(library);
    person::note(library);
    let sweep = library.sweep()?;
    report.files_removed = sweep.removed;
    report.files_pending = sweep.stuck;
    Ok(report)
}

fn refuse_locked(db: &Connection, studies: &[StudyId]) -> Result<()> {
    let mut query = db.prepare_cached("SELECT locked FROM study WHERE id = ?1")?;
    let mut locked = Vec::new();
    for study in studies {
        if query.query_row([study], |r| r.get(0)).optional()? == Some(true) {
            locked.push(*study);
        }
    }
    if locked.is_empty() {
        Ok(())
    } else {
        Err(Error::Locked(locked))
    }
}

/// Delete rows and put the images into the journal. Unknown ids are ignored,
/// so a repeated call does no harm.
fn delete(db: &Connection, studies: &[StudyId]) -> Result<DeleteReport> {
    let mut report = DeleteReport::default();
    for study in studies {
        delete_images(db, "study", study.0, &mut report)?;
        report.studies += db.execute("DELETE FROM study WHERE id = ?1", [study])? as u32;
    }
    store::drop_empty(db)?;
    Ok(report)
}

fn delete_images(
    db: &Connection,
    column: &'static str,
    id: i64,
    report: &mut DeleteReport,
) -> Result<()> {
    let images = format!("FROM image WHERE {column} = ?1");
    let conflicts = format!("FROM conflict WHERE image IN (SELECT id {images})");
    let mut indexed: u32 = 0;
    for (files, name) in [(&images, "ifnull(file, id)"), (&conflicts, "id")] {
        indexed += db.query_row(&format!("SELECT count(path) {files}"), [id], |r| {
            r.get::<_, u32>(0)
        })?;
        db.execute(
            &format!("INSERT OR IGNORE INTO pending (id) SELECT {name} {files}"),
            [id],
        )?;
    }
    // The conflicts go with their images.
    let images = db.execute(&format!("DELETE FROM image WHERE {column} = ?1"), [id])?;
    report.images += images as u32;
    report.files_left += indexed;
    Ok(())
}

pub(crate) fn delete_series(library: &Inner, series: &[SeriesId]) -> Result<DeleteReport> {
    let report = library.write(|tx| {
        let mut studies = BTreeSet::new();
        for id in series {
            let study: Option<StudyId> = tx
                .query_row("SELECT study FROM series WHERE id = ?1", [id], |r| r.get(0))
                .optional()?;
            studies.extend(study);
        }
        let studies: Vec<StudyId> = studies.into_iter().collect();
        let mut protected = Vec::new();
        for study in &studies {
            protected.extend(merge::shown(tx, *study)?);
        }
        refuse_locked(tx, &merge::with_members(tx, &protected)?)?;
        let mut report = DeleteReport::default();
        for id in series {
            delete_images(tx, "series", id.0, &mut report)?;
        }
        store::drop_empty(tx)?;
        for study in studies {
            store::refresh_study(tx, study)?;
            let left: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM study WHERE id = ?1)",
                [study],
                |r| r.get(0),
            )?;
            report.studies += u32::from(!left);
        }
        Ok(report)
    })?;
    finish(library, report)
}

struct Study {
    id: StudyId,
    patient: PatientId,
    date: String,
    last_used: UnixTime,
    spared: bool,
    commented: bool,
    bytes: u64,
}

pub(crate) fn propose(library: &Inner, policy: &AutocleanPolicy) -> Result<Vec<CleanCandidate>> {
    let now = now();
    let db = library.read();
    let mut query = db.prepare(&format!(
        "SELECT id, (SELECT {} FROM patient p WHERE p.id = s.patient), date,
                max(ifnull(date_opened, 0), date_added),
            locked <> 0 OR merged_into IS NOT NULL
                OR id IN (SELECT merged_into FROM study WHERE merged_into IS NOT NULL)
                OR date_added > ?1 OR id IN (SELECT study FROM album_study)
                OR id IN (SELECT i.study FROM image i JOIN conflict c ON c.image = i.id),
            (comment <> '' AND comment_by <> 2) OR EXISTS
                (SELECT 1 FROM series c WHERE c.study = s.id AND c.comment <> ''
                    AND c.comment_by <> 2)
                OR EXISTS (SELECT 1 FROM study_note n WHERE n.study = s.id)
                OR EXISTS (SELECT 1 FROM space_measure m WHERE m.study = s.id)
                OR EXISTS (SELECT 1 FROM attachment a WHERE a.study = s.id),
            (SELECT ifnull(sum(size), 0) FROM image i WHERE i.study = s.id AND i.path IS NULL)
         FROM study s",
        person::GROUP
    ))?;
    let rows = query.query_map([now - NEW_DAYS * DAY], |r| {
        Ok(Study {
            id: r.get(0)?,
            patient: r.get(1)?,
            date: r.get(2)?,
            last_used: r.get(3)?,
            spared: r.get(4)?,
            commented: r.get(5)?,
            bytes: r.get::<_, i64>(6)? as u64,
        })
    })?;
    let mut studies = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    studies.sort_by_key(|s| (s.last_used, s.id));

    // Latest study date and use of each patient. A study without a date
    // counts as recent, because its age is not known.
    let mut patients: HashMap<PatientId, (&str, UnixTime)> = HashMap::new();
    for s in &studies {
        let date = if s.date.is_empty() {
            "99999999"
        } else {
            &s.date
        };
        let latest = patients.entry(s.patient).or_insert((date, s.last_used));
        *latest = (latest.0.max(date), latest.1.max(s.last_used));
    }
    let date_limit: Option<String> = policy
        .study_older_than_days
        .map(|days| {
            db.query_row(
                "SELECT strftime('%Y%m%d', 'now', 'localtime', ?1)",
                [format!("-{days} days")],
                // NULL when the result is before year 0: nothing is older.
                |r| Ok(r.get::<_, Option<String>>(0)?.unwrap_or_default()),
            )
        })
        .transpose()?;
    drop(query);
    let use_limit = policy.unopened_for_days.map(|d| now - i64::from(d) * DAY);
    let too_old = |s: &Study| {
        let Some((date, used)) = patients.get(&s.patient) else {
            return false;
        };
        (date_limit.is_some() || use_limit.is_some())
            && date_limit
                .as_ref()
                .is_none_or(|limit| *date < limit.as_str())
            && use_limit.is_none_or(|limit| *used < limit)
    };
    let mut missing = match policy.min_free_bytes {
        Some(wanted) => wanted.saturating_sub(library.available_space()?),
        None => 0,
    };
    let allowed = |s: &&Study| !s.spared && !(policy.keep_commented && s.commented);
    let (old, rest): (Vec<_>, Vec<_>) = studies.iter().filter(allowed).partition(|s| too_old(s));
    let mut out = Vec::new();
    let mut add = |s: &Study, reason| {
        out.push(CleanCandidate {
            study: s.id,
            reason,
            bytes: s.bytes,
            last_used: s.last_used,
        });
    };
    for s in old {
        missing = missing.saturating_sub(s.bytes);
        add(s, CleanReason::Age);
    }
    for s in rest.into_iter().filter(|s| s.bytes > 0) {
        if missing == 0 {
            break;
        }
        missing = missing.saturating_sub(s.bytes);
        add(s, CleanReason::FreeSpace);
    }
    out.sort_by_key(|c| (c.last_used, c.study));
    Ok(out)
}

pub(crate) fn apply(library: &Inner, studies: &[StudyId]) -> Result<CleanReport> {
    let mut report = library.write(|tx| {
        let mut query = tx.prepare_cached(
            "SELECT locked = 0 AND merged_into IS NULL
                AND id NOT IN (SELECT merged_into FROM study WHERE merged_into IS NOT NULL)
                AND id NOT IN (SELECT study FROM album_study)
                AND id NOT IN (SELECT i.study FROM image i JOIN conflict c ON c.image = i.id)
             FROM study WHERE id = ?1",
        )?;
        let mut free = Vec::new();
        let mut skipped = Vec::new();
        for study in studies {
            match query.query_row([study], |r| r.get(0)).optional()? {
                Some(true) => free.push(*study),
                _ => skipped.push(*study),
            }
        }
        Ok(CleanReport {
            deleted: delete(tx, &free)?,
            skipped,
        })
    })?;
    report.deleted = finish(library, report.deleted)?;
    Ok(report)
}
