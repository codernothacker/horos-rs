//! Writing files into the tables and reading frames back.
//!
//! The order find-or-add of patient, study and series follows Ruthos64
//! (https://github.com/Ruthos/Ruthos64), commit
//! 2f9aaa5f5406aaca946a7130a56982a9808f4305, crates/ruthos-core/src/db.rs,
//! Copyright The Ruthos contributors, LGPL-3.0-only. Changed: studies depend
//! on the patient too, series are display groups, and images are written in
//! batches.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, Row, params};
use viewer_types::{FrameRef, PlaneGeometry};

use crate::error::Result;
use crate::grouping::{self, Order, Placed, Shape};
use crate::model::*;
use crate::parse::{CONTENT_ID, Parsed};
use crate::text::{fold, fold_words};
use crate::{comment, merge, person};

/// An image that is already recorded.
#[derive(PartialEq)]
pub(crate) struct Existing {
    pub image: ImageId,
    pub study: StudyId,
    pub file: FileId,
    /// `None` for a copy in the library folder.
    pub path: Option<String>,
    pub size: u64,
    pub hash: Option<Vec<u8>>,
    pub modified: Option<i64>,
}

/// The file of an image.
pub(crate) struct Stored<'a> {
    pub file: FileId,
    /// `None` for a copy in the library folder.
    pub path: Option<&'a str>,
    pub size: u64,
    pub hash: Option<&'a [u8]>,
    pub modified: Option<i64>,
}

pub(crate) fn find_image(db: &Connection, file: &Parsed) -> Result<Option<Existing>> {
    let mut query = db.prepare_cached(
        "SELECT i.id, i.study, ifnull(i.file, i.id), i.path, i.size, i.hash, i.modified
         FROM image i
         JOIN study s ON s.id = i.study JOIN patient p ON p.id = s.patient
         WHERE p.key = ?1 AND s.key = ?2 AND i.sop_uid = ?3",
    )?;
    Ok(query
        .query_row(
            params![file.patient_key(), file.study_key(), file.sop_uid],
            |r| {
                Ok(Existing {
                    image: r.get(0)?,
                    study: r.get(1)?,
                    file: r.get(2)?,
                    path: r.get(3)?,
                    size: r.get::<_, i64>(4)? as u64,
                    hash: r.get(5)?,
                    modified: r.get(6)?,
                })
            },
        )
        .optional()?)
}

/// Groups that gained or lost images: study and series key.
#[derive(Default)]
pub(crate) struct Touched {
    groups: BTreeSet<(StudyId, String)>,
}

/// The caller has checked that the image is not there yet. It gets the id of
/// its file.
pub(crate) fn insert_image(
    db: &Connection,
    file: &Parsed,
    stored: &Stored,
    now: UnixTime,
    touched: &mut Touched,
) -> Result<StudyId> {
    let patient = patient_row(db, file)?;
    let study = study_row(db, patient, file, now)?;
    let series = series_row(db, study, file, touched)?;
    comment::fill(db, study, series, &file.comment)?;
    db.prepare_cached(
        "INSERT INTO image (id, study, series, sop_uid, sop_class_uid, series_uid, series_number,
         instance_number, transfer_syntax, frames, rows, columns, size, path, plane, frame_order,
         hash, modified)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
    )?
    .execute(params![
        stored.file,
        study,
        series,
        file.sop_uid,
        file.sop_class_uid,
        file.series_uid,
        file.series_number,
        file.instance_number,
        file.transfer_syntax,
        file.frames,
        file.rows,
        file.columns,
        stored.size as i64,
        stored.path,
        file.plane.as_ref().map(plane_to_bytes),
        file.frame_order.as_deref().map(order_to_bytes),
        stored.hash,
        stored.modified,
    ])?;
    Ok(study)
}

/// Give an image another file and bring its row up to date. The old file goes
/// to the journal. Gives the number of key frames that are no longer there.
pub(crate) fn replace_file(
    db: &Connection,
    old: &Existing,
    file: &Parsed,
    stored: &Stored,
    touched: &mut Touched,
) -> Result<u32> {
    let group: String = db.query_row(
        "SELECT s.key FROM series s JOIN image i ON i.series = s.id WHERE i.id = ?1",
        [old.image],
        |r| r.get(0),
    )?;
    touched.groups.insert((old.study, group));
    let series = series_row(db, old.study, file, touched)?;
    db.prepare_cached(
        "UPDATE image SET file = ?2, series = ?3, sop_class_uid = ?4, series_uid = ?5,
            series_number = ?6, instance_number = ?7, transfer_syntax = ?8, frames = ?9,
            rows = ?10, columns = ?11, size = ?12, path = ?13, plane = ?14, frame_order = ?15,
            hash = ?16, modified = ?17
         WHERE id = ?1",
    )?
    .execute(params![
        old.image,
        stored.file,
        series,
        file.sop_class_uid,
        file.series_uid,
        file.series_number,
        file.instance_number,
        file.transfer_syntax,
        file.frames,
        file.rows,
        file.columns,
        stored.size as i64,
        stored.path,
        file.plane.as_ref().map(plane_to_bytes),
        file.frame_order.as_deref().map(order_to_bytes),
        stored.hash,
        stored.modified,
    ])?;
    db.execute("INSERT OR IGNORE INTO pending (id) VALUES (?1)", [old.file])?;
    let dropped = db.execute(
        "DELETE FROM key_image WHERE image = ?1 AND frame >= ?2",
        params![old.image, file.frames],
    )?;
    Ok(dropped as u32)
}

/// The first part of the display series a file belongs to; `regroup` decides
/// about the part.
fn series_row(
    db: &Connection,
    study: StudyId,
    file: &Parsed,
    touched: &mut Touched,
) -> Result<SeriesId> {
    let group = file.group();
    let found: Option<SeriesId> = db
        .prepare_cached("SELECT id FROM series WHERE study = ?1 AND key = ?2 AND part = 0")?
        .query_row(params![study, group.key], |r| r.get(0))
        .optional()?;
    let series = match found {
        Some(id) => id,
        None => {
            let description = if group.is_localizers() {
                "Localizers"
            } else {
                &file.series_description
            };
            db.prepare_cached(
                "INSERT INTO series (study, key, part, label, modality, number, description,
                 protocol, date, time) VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?
            .execute(params![
                study,
                group.key,
                group.label,
                file.modality,
                file.series_number,
                description,
                file.protocol,
                file.series_date,
                file.series_time,
            ])?;
            SeriesId(db.last_insert_rowid())
        }
    };
    touched.groups.insert((study, group.key));
    Ok(series)
}

fn order_to_bytes(order: &[u32]) -> Vec<u8> {
    order.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn patient_row(db: &Connection, file: &Parsed) -> Result<PatientId> {
    let key = file.patient_key();
    let found: Option<PatientId> = db
        .prepare_cached("SELECT id FROM patient WHERE key = ?1")?
        .query_row([&key], |r| r.get(0))
        .optional()?;
    if let Some(id) = found {
        db.prepare_cached("UPDATE patient SET sex = ?2 WHERE id = ?1 AND sex = '' AND ?2 <> ''")?
            .execute(params![id, file.sex])?;
        return Ok(id);
    }
    db.prepare_cached(
        "INSERT INTO patient (key, name, patient_id, birth_date, sex, name_fold, id_fold)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        key,
        file.patient_name,
        file.patient_id,
        file.birth_date,
        file.sex,
        fold_words(&file.patient_name),
        fold(&file.patient_id),
    ])?;
    Ok(PatientId(db.last_insert_rowid()))
}

fn study_row(db: &Connection, patient: PatientId, file: &Parsed, now: UnixTime) -> Result<StudyId> {
    let key = file.study_key();
    let found: Option<StudyId> = db
        .prepare_cached("SELECT id FROM study WHERE key = ?1 AND patient = ?2")?
        .query_row(params![key, patient], |r| r.get(0))
        .optional()?;
    if let Some(id) = found {
        // Fill gaps, and keep the earliest date like Horos.
        db.prepare_cached(
            "UPDATE study SET
                description_fold = CASE description WHEN '' THEN ?3 ELSE description_fold END,
                description = CASE description WHEN '' THEN ?2 ELSE description END,
                accession_fold = CASE accession WHEN '' THEN ?5 ELSE accession_fold END,
                accession = CASE accession WHEN '' THEN ?4 ELSE accession END,
                referring = CASE referring WHEN '' THEN ?6 ELSE referring END,
                institution = CASE institution WHEN '' THEN ?7 ELSE institution END,
                performing = CASE WHEN ifnull(performing, '') = '' THEN ?8 ELSE performing END,
                study_id = CASE WHEN ifnull(study_id, '') = '' THEN ?9 ELSE study_id END
             WHERE id = ?1 AND ('' IN (description, accession, referring, institution)
                OR (ifnull(performing, '') = '' AND ?8 <> '')
                OR (ifnull(study_id, '') = '' AND ?9 <> ''))",
        )?
        .execute(params![
            id,
            file.study_description,
            fold(&file.study_description),
            file.accession_number,
            fold(&file.accession_number),
            file.referring_physician,
            file.institution,
            file.performing_physician,
            file.study_id,
        ])?;
        db.prepare_cached(
            "UPDATE study SET date = ?2, time = ?3
             WHERE id = ?1 AND ?2 <> '' AND (date = '' OR date || time > ?2 || ?3)",
        )?
        .execute(params![id, file.study_date, file.study_time])?;
        return Ok(id);
    }
    db.prepare_cached(
        "INSERT INTO study (patient, key, uid, date, time, description, description_fold,
         accession, accession_fold, referring, institution, date_added, performing, study_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )?
    .execute(params![
        patient,
        key,
        file.study_uid,
        file.study_date,
        file.study_time,
        file.study_description,
        fold(&file.study_description),
        file.accession_number,
        fold(&file.accession_number),
        file.referring_physician,
        file.institution,
        now,
        file.performing_physician,
        file.study_id,
    ])?;
    Ok(StudyId(db.last_insert_rowid()))
}

/// Split the changed groups by size and orientation, and bring the modalities
/// of their studies up to date. Call before the commit.
pub(crate) fn regroup(db: &Connection, touched: &Touched) -> Result<()> {
    for (study, key) in &touched.groups {
        if grouping::splits_by_shape(key) {
            split_group(db, *study, key)?;
        } else {
            db.prepare_cached(
                "DELETE FROM series WHERE study = ?1 AND key = ?2
                 AND NOT EXISTS (SELECT 1 FROM image i WHERE i.series = series.id)",
            )?
            .execute(params![study, key])?;
        }
    }
    let studies: BTreeSet<StudyId> = touched.groups.iter().map(|g| g.0).collect();
    studies.into_iter().try_for_each(|s| refresh_study(db, s))
}

pub(crate) fn refresh_study(db: &Connection, study: StudyId) -> Result<()> {
    db.prepare_cached(
        "UPDATE study SET modalities = coalesce((SELECT '\\' || group_concat(m, '\\') || '\\' FROM
            (SELECT DISTINCT modality AS m FROM series
             WHERE study = ?1 AND modality <> '' ORDER BY m)), '') WHERE id = ?1",
    )?
    .execute([study])?;
    Ok(())
}

fn split_group(db: &Connection, study: StudyId, key: &str) -> Result<()> {
    let mut images: Vec<(ImageId, SeriesId, Shape)> = db
        .prepare_cached(
            "SELECT i.id, i.series, i.rows, i.columns, i.plane FROM image i
             JOIN series s ON s.id = i.series WHERE s.study = ?1 AND s.key = ?2",
        )?
        .query_map(params![study, key], |r| {
            let shape = Shape {
                rows: r.get(2)?,
                columns: r.get(3)?,
                plane: plane_from_row(r, 4)?,
            };
            Ok((r.get(0)?, r.get(1)?, shape))
        })?
        .collect::<rusqlite::Result<_>>()?;
    images.sort_by_key(|i| i.0);
    let shapes: Vec<Shape> = images.iter().map(|i| i.2).collect();
    let parts = grouping::parts(&shapes);
    let mut series: BTreeMap<usize, SeriesId> = db
        .prepare_cached("SELECT part, id FROM series WHERE study = ?1 AND key = ?2")?
        .query_map(params![study, key], |r| {
            Ok((r.get::<_, i64>(0)? as usize, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for part in 0..parts.iter().max().map_or(0, |m| m + 1) {
        if series.contains_key(&part) {
            continue;
        }
        db.prepare_cached(
            "INSERT INTO series (study, key, part, label, modality, number, description,
             protocol, date, time, comment, comment_by)
             SELECT study, key, ?3, label, modality, number, description, protocol, date, time,
                CASE comment_by WHEN 2 THEN comment ELSE '' END,
                CASE comment_by WHEN 2 THEN 2 ELSE 0 END
             FROM series WHERE study = ?1 AND key = ?2 ORDER BY part LIMIT 1",
        )?
        .execute(params![study, key, part as i64])?;
        series.insert(part, SeriesId(db.last_insert_rowid()));
    }
    for ((image, current, _), part) in images.iter().zip(&parts) {
        let wanted = series[part];
        if *current != wanted {
            db.prepare_cached("UPDATE image SET series = ?2 WHERE id = ?1")?
                .execute(params![image, wanted])?;
        }
    }
    // Parts can join again, for example when a radial series grows. Their
    // comments go to the first part.
    let used: HashSet<usize> = parts.into_iter().collect();
    for (part, id) in series.iter().filter(|(p, _)| !used.contains(p)) {
        if let Some(first) = series.get(&0).filter(|_| *part != 0) {
            db.execute(
                // One that was made of the files is in the first part as well.
                "UPDATE series SET comment = trim(comment || char(10) || c.text, char(10)),
                    comment_by = 1
                 FROM (SELECT comment AS text FROM series
                    WHERE id = ?2 AND comment <> '' AND comment_by <> 2) c WHERE id = ?1",
                params![first, id],
            )?;
        }
        db.execute("DELETE FROM series WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// After images were deleted: drop empty series, studies and patients.
pub(crate) fn drop_empty(db: &Connection) -> Result<()> {
    db.execute_batch("DELETE FROM series WHERE id NOT IN (SELECT series FROM image);")?;
    merge::drop_empty_studies(db)?;
    db.execute_batch("DELETE FROM patient WHERE id NOT IN (SELECT patient FROM study);")?;
    person::mend(db)
}

fn plane_to_bytes(p: &PlaneGeometry) -> Vec<u8> {
    let values = p.origin.iter().chain(&p.row_dir).chain(&p.col_dir);
    let values = values.chain([&p.col_spacing, &p.row_spacing]);
    values.flat_map(|v| v.to_le_bytes()).collect()
}

fn plane_from_row(row: &Row, column: usize) -> rusqlite::Result<Option<PlaneGeometry>> {
    let Some(bytes) = row.get_ref(column)?.as_blob_or_null()? else {
        return Ok(None);
    };
    let v: Vec<f64> = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| f64::from_le_bytes(*b))
        .collect();
    let [ox, oy, oz, rx, ry, rz, cx, cy, cz, col_spacing, row_spacing] = v[..] else {
        return Ok(None);
    };
    Ok(Some(PlaneGeometry {
        origin: [ox, oy, oz],
        row_dir: [rx, ry, rz],
        col_dir: [cx, cy, cz],
        col_spacing,
        row_spacing,
    }))
}

/// An image with what is needed to show its series.
pub(crate) struct ImageRow {
    pub id: ImageId,
    pub series: SeriesId,
    pub series_uid: Option<String>,
    path: PathBuf,
    frames: u32,
    frame_order: Option<Vec<u32>>,
    placed: Placed,
}

/// `column` is `study`, `series` or `id` of the image table.
pub(crate) fn images_where(
    db: &Connection,
    column: &'static str,
    value: i64,
    managed_path: &dyn Fn(FileId) -> PathBuf,
) -> Result<Vec<ImageRow>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT id, series, series_uid, path, frames, frame_order, plane, series_number,
         instance_number, ifnull(file, id) FROM image WHERE {column} = ?1 ORDER BY id"
    ))?;
    let rows = query.query_map([value], |r| {
        let order = r.get_ref(5)?.as_blob_or_null()?;
        Ok(ImageRow {
            id: r.get(0)?,
            series: r.get(1)?,
            series_uid: r.get(2)?,
            path: match r.get::<_, Option<String>>(3)? {
                Some(path) => path.into(),
                None => managed_path(r.get(9)?),
            },
            frames: r.get(4)?,
            frame_order: order.map(|b| {
                let words = b.as_chunks::<4>().0.iter();
                words.map(|w| u32::from_le_bytes(*w)).collect()
            }),
            placed: Placed {
                plane: plane_from_row(r, 6)?,
                number: (r.get(7)?, r.get(8)?),
            },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Files by a condition on the image table `i`, by series and instance number.
pub(crate) fn files_where(
    db: &Connection,
    condition: &'static str,
    value: &dyn rusqlite::ToSql,
    managed_path: &dyn Fn(FileId) -> PathBuf,
) -> Result<Vec<StoredFile>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT i.id, i.series, i.study, i.path, i.sop_class_uid, i.sop_uid, i.transfer_syntax,
            ifnull(i.file, i.id), s.uid, i.frames > 0
         FROM image i JOIN study s ON s.id = i.study WHERE {condition} = ?1
         ORDER BY i.study, i.series_number IS NULL, i.series_number, i.series,
            i.instance_number IS NULL, i.instance_number, i.id"
    ))?;
    let rows = query.query_map([value], |r| {
        let class: String = r.get(4)?;
        let instance: String = r.get(5)?;
        Ok(StoredFile {
            image: r.get(0)?,
            series: r.get(1)?,
            study: r.get(2)?,
            path: match r.get::<_, Option<String>>(3)? {
                Some(path) => path.into(),
                None => managed_path(r.get(7)?),
            },
            sop_class_uid: Some(class).filter(|c| !c.is_empty()),
            sop_instance_uid: Some(instance).filter(|i| !i.starts_with(CONTENT_ID)),
            transfer_syntax_uid: r.get(6)?,
            study_instance_uid: r.get(8)?,
            has_pixels: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Frames of the images of one series, in display order.
pub(crate) fn entries(images: &[&ImageRow], keys: &HashSet<(ImageId, u32)>) -> Vec<FrameEntry> {
    entries_by(images, keys, Order::Now)
}

pub(crate) fn entries_by(
    images: &[&ImageRow],
    keys: &HashSet<(ImageId, u32)>,
    rule: Order,
) -> Vec<FrameEntry> {
    let images: Vec<&ImageRow> = images.iter().copied().filter(|i| i.frames > 0).collect();
    let placed: Vec<Placed> = images.iter().map(|i| i.placed).collect();
    let mut out = Vec::new();
    for index in grouping::display_order(&placed, rule) {
        let image = images[index];
        let order = image.frame_order.as_deref();
        // The frames of a file are numbered by their place in it.
        let turned = rule == Order::Now && order.is_some_and(grouping::falls);
        for n in 0..image.frames {
            let place = if turned { image.frames - 1 - n } else { n };
            let frame = order.and_then(|o| o.get(place as usize)).copied();
            let frame = frame.unwrap_or(n);
            out.push(FrameEntry {
                image: image.id,
                source: FrameRef {
                    path: image.path.clone(),
                    frame,
                },
                instance_number: image.placed.number.1,
                key_image: keys.contains(&(image.id, frame)),
            });
        }
    }
    out
}

/// Key frames of the images of a study.
pub(crate) fn keys_of(db: &Connection, study: StudyId) -> Result<HashSet<(ImageId, u32)>> {
    let mut query = db.prepare_cached(
        "SELECT k.image, k.frame FROM key_image k JOIN image i ON i.id = k.image
         WHERE i.study = ?1",
    )?;
    let rows = query.query_map([study], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
