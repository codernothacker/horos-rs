//! What the objects of a study are, for answering other systems.

use std::fmt;

use crate::Library;
use crate::error::Result;
use crate::model::{ImageId, StudyId};
use crate::parse::CONTENT_ID;

/// An object with the values of its file, and of its series as the list shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct ObjectRow {
    pub image: ImageId,
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    pub transfer_syntax_uid: String,
    pub instance_number: Option<i32>,
    /// 0 for reports and other objects without pixels.
    pub frames: u32,
    pub rows: u32,
    pub columns: u32,
    /// The UID in the file, also where several series are shown as one or one as several.
    pub series_instance_uid: String,
    pub series_number: Option<i32>,
    pub modality: String,
    pub series_description: String,
    pub protocol: String,
    /// `YYYYMMDD` or empty.
    pub series_date: String,
    /// `HHMMSS` or empty.
    pub series_time: String,
}

impl fmt::Debug for ObjectRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectRow({:?})", self.image)
    }
}

impl Library {
    /// The objects of this study alone, without those of studies that are merged into it. Those
    /// of one series are together. Files without a UID for themselves or for their series are
    /// left out, because nobody could ask for them.
    pub fn objects(&self, study: StudyId) -> Result<Vec<ObjectRow>> {
        let db = self.inner.read();
        let mut query = db.prepare_cached(
            "SELECT i.id, i.sop_class_uid, i.sop_uid, i.transfer_syntax, i.instance_number,
                i.frames, i.rows, i.columns, i.series_uid, i.series_number,
                s.modality, s.description, s.protocol, s.date, s.time
             FROM image i JOIN series s ON s.id = i.series
             WHERE i.study = ?1 AND ifnull(i.series_uid, '') <> ''
                AND substr(i.sop_uid, 1, length(?2)) <> ?2
             ORDER BY i.series_number IS NULL, i.series_number, i.series_uid,
                i.instance_number IS NULL, i.instance_number, i.id",
        )?;
        let rows = query.query_map(rusqlite::params![study, CONTENT_ID], |r| {
            Ok(ObjectRow {
                image: r.get(0)?,
                sop_class_uid: r.get(1)?,
                sop_instance_uid: r.get(2)?,
                transfer_syntax_uid: r.get(3)?,
                instance_number: r.get(4)?,
                frames: r.get(5)?,
                rows: r.get(6)?,
                columns: r.get(7)?,
                series_instance_uid: r.get(8)?,
                series_number: r.get(9)?,
                modality: r.get(10)?,
                series_description: r.get(11)?,
                protocol: r.get(12)?,
                series_date: r.get(13)?,
                series_time: r.get(14)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
