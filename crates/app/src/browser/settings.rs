use super::fit::RowSize;
use super::patients::View;
use super::split::Panes;
use super::table::Column;
use serde::{Deserialize, Serialize};
use viewer_library::{AlbumId, AutocleanPolicy, CommentRule, StudySort};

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

/// How somebody has sorted an album last, as Horos remembers it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlbumOrder {
    pub album: AlbumId,
    pub sort: StudySort,
    pub descending: bool,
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
    /// Albums with an order of their own. The others have the one above.
    pub album_orders: Vec<AlbumOrder>,
    pub rows: RowSize,
    /// The table and the history beside it do not show how the patients are called.
    pub hide_names: bool,
    pub panes: Panes,
    pub toolbar: crate::toolbar::Look,
    /// Albums, sources and activity at the left.
    pub albums: bool,
    pub clean: Clean,
    /// A search finds patient names that sound alike too.
    pub sounds_alike: bool,
    pub comments: Comments,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            view: View::default(),
            columns: Vec::new(),
            sort: StudySort::PatientName,
            descending: false,
            album_orders: Vec::new(),
            rows: RowSize::default(),
            hide_names: false,
            panes: Panes::default(),
            toolbar: Default::default(),
            albums: true,
            clean: Clean::default(),
            sounds_alike: false,
            comments: Comments::default(),
        }
    }
}

/// Comments that are made of the fields of files when they are imported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Comments {
    /// `GGGG,EEEE`. Without one nothing is made.
    pub fields: Vec<String>,
    pub studies: bool,
    pub series: bool,
}

impl Default for Comments {
    fn default() -> Self {
        Self {
            fields: Vec::new(),
            studies: true,
            series: false,
        }
    }
}

/// Fields that often say something in words, for choosing.
pub const COMMENT_FIELDS: [(&str, &str); 14] = [
    ("0020,4000", "Image Comments"),
    ("0032,4000", "Study Comments"),
    ("0010,4000", "Patient Comments"),
    ("0010,21B0", "Additional Patient History"),
    ("0008,1080", "Admitting Diagnoses Description"),
    ("0032,1060", "Requested Procedure Description"),
    ("0040,0254", "Performed Procedure Step Description"),
    ("0018,0015", "Body Part Examined"),
    ("0018,0010", "Contrast/Bolus Agent"),
    ("0018,1030", "Protocol Name"),
    ("0008,103E", "Series Description"),
    ("0008,1010", "Station Name"),
    ("0008,1070", "Operators\u{2019} Name"),
    ("0008,1090", "Manufacturer\u{2019}s Model Name"),
];

impl Comments {
    /// As in Horos.
    pub const MOST: usize = 4;

    /// `GGGG,EEEE` of what somebody has typed, also without the comma and in brackets. Not for
    /// group 2, which is about the file.
    pub fn field(text: &str) -> Option<String> {
        let text = text.trim().trim_start_matches('(').trim_end_matches(')');
        let digits: String = text.chars().filter(|c| !matches!(c, ',' | ' ')).collect();
        let whole = digits.len() == 8 && digits.bytes().all(|b| b.is_ascii_hexdigit());
        let digits = whole.then(|| digits.to_ascii_uppercase())?;
        (digits.get(..4)? > "0002").then(|| format!("{},{}", &digits[..4], &digits[4..]))
    }

    /// The name that a list shows.
    pub fn name(field: &str) -> String {
        let known = COMMENT_FIELDS.iter().find(|f| f.0 == field);
        known.map_or_else(|| format!("({field})"), |f| f.1.to_owned())
    }

    /// Only fields that can be read, each once.
    pub fn tidy(fields: &mut Vec<String>) {
        let mut good: Vec<String> = Vec::new();
        for field in fields.iter().filter_map(|f| Self::field(f)) {
            if good.len() < Self::MOST && !good.contains(&field) {
                good.push(field);
            }
        }
        *fields = good;
    }

    pub fn rule(&self) -> CommentRule {
        let mut fields = self.fields.clone();
        Self::tidy(&mut fields);
        let number = |text: &str| u16::from_str_radix(text, 16).ok();
        let tag = |f: &String| Some((number(f.get(..4)?)?, number(f.get(5..)?)?));
        CommentRule {
            fields: fields.iter().filter_map(tag).collect(),
            study: self.studies,
            series: self.series,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_of_files_as_people_write_them() {
        for text in ["0008,103e", "(0008,103E)", " 0008 103E ", "0008103e"] {
            assert_eq!(Comments::field(text).as_deref(), Some("0008,103E"));
        }
        for text in [
            "",
            "0008",
            "0008,103",
            "0008,103EF",
            "000G,0001",
            "0002,0010",
        ] {
            assert_eq!(Comments::field(text), None, "{text}");
        }
        for (field, _) in COMMENT_FIELDS {
            assert_eq!(Comments::field(field).as_deref(), Some(field));
        }
        let rule = Comments {
            fields: ["0018,0015", "x", "00180015", "0008,103e", "0010,4000"]
                .map(Into::into)
                .to_vec(),
            studies: false,
            series: true,
        }
        .rule();
        let fields = [(0x18, 0x15), (0x8, 0x103e), (0x10, 0x4000)];
        assert_eq!(rule.fields, fields);
        assert_eq!((rule.study, rule.series), (false, true));
        assert!(Comments::default().rule().fields.is_empty());
    }
}
