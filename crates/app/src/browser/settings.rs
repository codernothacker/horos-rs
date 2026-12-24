use super::patients::View;
use super::split::Panes;
use super::table::Column;
use serde::{Deserialize, Serialize};
use viewer_library::{AutocleanPolicy, StudySort};

/// A column of the list, as wide as the user has made it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub column: Column,
    pub width: f32,
}

impl From<Column> for Shown {
    fn from(column: Column) -> Self {
        let width = column.info().width;
        Self { column, width }
    }
}

/// Remembered between starts. A value that is missing in the file gets its default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub view: View,
    /// Columns that are shown, from left to right. The name is always the first. None until
    /// the user has changed something: then as many as there is room for. Versions before had
    /// other columns under another name.
    #[serde(rename = "list_columns")]
    pub columns: Vec<Shown>,
    pub sort: StudySort,
    pub descending: bool,
    pub panes: Panes,
    pub toolbar: crate::toolbar::Look,
    /// Albums, sources and activity at the left.
    pub albums: bool,
    pub clean: Clean,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            view: View::default(),
            columns: Vec::new(),
            sort: StudySort::PatientName,
            descending: false,
            panes: Panes::default(),
            toolbar: Default::default(),
            albums: true,
            clean: Clean::default(),
        }
    }
}

/// Rules for finding studies that could be deleted. Without a rule there are none, and
/// nothing is ever deleted without a question.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clean {
    pub older_than_days: Option<u32>,
    pub unopened_for_days: Option<u32>,
    pub free_gigabytes: Option<u32>,
    pub keep_commented: bool,
}

impl Default for Clean {
    fn default() -> Self {
        Self {
            older_than_days: None,
            unopened_for_days: None,
            free_gigabytes: None,
            keep_commented: true,
        }
    }
}

impl Clean {
    pub fn is_off(&self) -> bool {
        self.older_than_days.is_none()
            && self.unopened_for_days.is_none()
            && self.free_gigabytes.is_none()
    }

    pub fn policy(&self) -> AutocleanPolicy {
        AutocleanPolicy {
            study_older_than_days: self.older_than_days,
            unopened_for_days: self.unopened_for_days,
            min_free_bytes: self.free_gigabytes.map(|g| u64::from(g) * 1_000_000_000),
            keep_commented: self.keep_commented,
        }
    }
}
