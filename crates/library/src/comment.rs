//! Comments that are made of the files, as Horos can: the values of some fields of the first
//! image that has any. Only a comment that nobody has written is filled, and only once.

use rusqlite::{Connection, params};
use viewer_dicom_core::dicom_object::Tag;

use crate::error::Result;
use crate::model::{SeriesId, StudyId};
use crate::text::fold;

/// Group and element.
pub type FieldTag = (u16, u16);

/// A comment is for a line in a list.
const LONGEST: usize = 400;

/// Which fields become comments, see [`crate::Library::set_comment_rule`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentRule {
    /// In this order, with " / " between them. Text fields of the data set itself.
    pub fields: Vec<FieldTag>,
    pub study: bool,
    pub series: bool,
}

/// Empty for nothing.
#[derive(Clone, Default)]
pub(crate) struct Made {
    study: String,
    series: String,
}

impl CommentRule {
    pub(crate) fn comment(&self, value: impl Fn(Tag) -> String) -> Made {
        if !(self.study || self.series) {
            return Made::default();
        }
        let values = self.fields.iter().map(|(g, e)| value(Tag(*g, *e)));
        let values = values.map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "));
        let all: Vec<String> = values.filter(|v| !v.is_empty()).collect();
        let text: String = all.join(" / ").chars().take(LONGEST).collect();
        let for_one = |wanted: bool| if wanted { text.clone() } else { String::new() };
        Made {
            study: for_one(self.study),
            series: for_one(self.series),
        }
    }
}

pub(crate) fn fill(db: &Connection, study: StudyId, series: SeriesId, made: &Made) -> Result<()> {
    if !made.study.is_empty() {
        db.prepare_cached(
            "UPDATE study SET comment = ?2, comment_fold = ?3, comment_by = 2
             WHERE id = ?1 AND comment = '' AND comment_by = 0",
        )?
        .execute(params![study, made.study, fold(&made.study)])?;
    }
    if !made.series.is_empty() {
        db.prepare_cached(
            "UPDATE series SET comment = ?2, comment_by = 2
             WHERE id = ?1 AND comment = '' AND comment_by = 0",
        )?
        .execute(params![series, made.series])?;
    }
    Ok(())
}
