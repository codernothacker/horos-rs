//! Values from another program. They only fill gaps.

use rusqlite::{Connection, OptionalExtension, ToSql, params};

use crate::error::Result;
use crate::model::{Annotation, Filled};
use crate::text::fold;

/// `sql` gives whether the library has no value yet, and whether it has this one.
fn state(db: &Connection, sql: &str, args: &[&dyn ToSql]) -> Result<Option<Filled>> {
    let mut query = db.prepare_cached(sql)?;
    let found = query.query_row(args, |r| Ok((r.get(0)?, r.get(1)?)));
    Ok(found.optional()?.map(|found| match found {
        (_, true) => Filled::Same,
        (true, false) => Filled::New,
        (false, false) => Filled::Kept,
    }))
}

pub(crate) fn fill_in(db: &Connection, value: &Annotation) -> Result<Filled> {
    // How it is now, and what sets it.
    let set = |found: Option<Filled>, sql: &str, args: &[&dyn ToSql]| -> Result<Filled> {
        let found = found.unwrap_or(Filled::NotFound);
        if found == Filled::New {
            db.prepare_cached(sql)?.execute(args)?;
        }
        Ok(found)
    };
    let study = |sql, study, value: &dyn ToSql| state(db, sql, &[study, value]);
    match value {
        Annotation::Added(id, time) => set(
            study(
                "SELECT original_added IS NULL AND ?2 < date_added,
                    ?2 >= date_added OR ifnull(original_added = ?2, 0)
                 FROM study WHERE id = ?1",
                id,
                time,
            )?,
            "UPDATE study SET original_added = ?2 WHERE id = ?1",
            params![id, time],
        ),
        Annotation::Opened(id, time) => set(
            study(
                "SELECT 1, ifnull(date_opened >= ?2, 0) FROM study WHERE id = ?1",
                id,
                time,
            )?,
            "UPDATE study SET date_opened = ?2 WHERE id = ?1",
            params![id, time],
        ),
        Annotation::Status(id, status) => {
            let status = *status as i64;
            set(
                study(
                    // 0 is `StudyStatus::Empty`.
                    "SELECT status = 0, status = ?2 FROM study WHERE id = ?1",
                    id,
                    &status,
                )?,
                "UPDATE study SET status = ?2 WHERE id = ?1",
                params![id, status],
            )
        }
        Annotation::StudyComment(id, text) => set(
            study(
                "SELECT comment = '' OR comment_by = 2, comment = ?2 FROM study WHERE id = ?1",
                id,
                text,
            )?,
            "UPDATE study SET comment = ?2, comment_fold = ?3, comment_by = 1 WHERE id = ?1",
            params![id, text, fold(text)],
        ),
        Annotation::SeriesComment(id, text) => set(
            study(
                "SELECT comment = '' OR comment_by = 2, comment = ?2 FROM series WHERE id = ?1",
                id,
                text,
            )?,
            "UPDATE series SET comment = ?2, comment_by = 1 WHERE id = ?1",
            params![id, text],
        ),
        Annotation::Lock(id) => set(
            state(db, "SELECT 1, locked FROM study WHERE id = ?1", &[id])?,
            "UPDATE study SET locked = 1 WHERE id = ?1",
            params![id],
        ),
        Annotation::KeyImage(image, frame) => set(
            state(
                db,
                "SELECT 1, EXISTS (SELECT 1 FROM key_image WHERE image = ?1 AND frame = ?2)
                 FROM image WHERE id = ?1 AND frames > ?2",
                &[image, frame],
            )?,
            "INSERT INTO key_image (image, frame) VALUES (?1, ?2)",
            params![image, frame],
        ),
        Annotation::InAlbum(album, id) => set(
            state(
                db,
                "SELECT 1, EXISTS (SELECT 1 FROM album_study WHERE album = ?1 AND study = ?2)
                 FROM album, study
                 WHERE album.id = ?1 AND album.filter IS NULL AND study.id = ?2",
                &[album, id],
            )?,
            "INSERT INTO album_study (album, study) VALUES (?1, ?2)",
            params![album, id],
        ),
        Annotation::Note(id, note) => set(
            state(
                db,
                // Of a study there is one of each comment, and it may have been changed here.
                "SELECT ?2 NOT IN ('Comment 2', 'Comment 3', 'Comment 4') OR NOT EXISTS
                    (SELECT 1 FROM study_note WHERE study = ?1 AND title = ?2),
                 EXISTS (SELECT 1 FROM study_note
                    WHERE study = ?1 AND title = ?2 AND text = ?3)
                 FROM study WHERE id = ?1",
                &[id, &note.title, &note.text],
            )?,
            "INSERT INTO study_note (study, title, text) VALUES (?1, ?2, ?3)",
            params![id, note.title, note.text],
        ),
    }
}
