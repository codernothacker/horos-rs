//! Rows handed to the user interface.
//!
//! `Debug` of types with patient data prints ids only, so that a stray
//! `{:?}` in a log line does no harm.

use std::fmt;

use serde::{Deserialize, Serialize};
use viewer_types::FrameRef;

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(pub i64);

        impl rusqlite::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                self.0.to_sql()
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                i64::column_result(v).map(Self)
            }
        }
    };
}

id!(PatientId);
id!(StudyId);
id!(
    /// A display series, see [`crate::grouping`]. Not a Series Instance UID.
    SeriesId
);
id!(
    /// One file. Never used again after the image is deleted.
    ImageId
);
id!(AlbumId);
id!(QuarantineId);

/// Seconds since 1970-01-01 UTC.
pub type UnixTime = i64;

/// The states of Horos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudyStatus {
    #[default]
    Empty,
    Unread,
    Reviewed,
    Dictated,
    Validated,
}

impl StudyStatus {
    pub const ALL: [Self; 5] = [
        Self::Empty,
        Self::Unread,
        Self::Reviewed,
        Self::Dictated,
        Self::Validated,
    ];
}

/// One line of the study list. Missing values are empty strings.
#[derive(Clone, PartialEq)]
pub struct StudyRow {
    pub id: StudyId,
    /// `None` when the files have no Study Instance UID.
    pub study_instance_uid: Option<String>,
    /// Studies of one patient share this id.
    pub patient: PatientId,
    /// As in the file (`Family^Given=...`), see [`crate::display_name`].
    pub patient_name: String,
    pub patient_id: String,
    /// `YYYYMMDD` or empty.
    pub patient_birth_date: String,
    pub patient_sex: String,
    /// `YYYYMMDD` or empty.
    pub study_date: String,
    /// `HHMMSS` or empty.
    pub study_time: String,
    pub description: String,
    pub accession_number: String,
    pub referring_physician: String,
    pub institution: String,
    pub modalities: Vec<String>,
    pub date_added: UnixTime,
    pub date_opened: Option<UnixTime>,
    pub status: StudyStatus,
    pub comment: String,
    pub locked: bool,
    pub series_count: u32,
    pub image_count: u32,
    /// Frames of multi-frame files counted one by one.
    pub frame_count: u32,
    pub key_image_count: u32,
}

/// One display series, see [`crate::grouping`].
#[derive(Clone, PartialEq)]
pub struct SeriesRow {
    pub id: SeriesId,
    pub study: StudyId,
    /// The real UIDs of the files in it: normally one, several for the
    /// combined localizers, none when the files have no UID.
    pub series_instance_uids: Vec<String>,
    /// Why this is only a part of the DICOM series, for example `TE 30`,
    /// `Phase 05` or `Part 2`. Empty when it is not split.
    pub split_label: String,
    pub series_number: Option<i32>,
    pub modality: String,
    pub description: String,
    pub protocol: String,
    /// `YYYYMMDD` or empty.
    pub date: String,
    /// `HHMMSS` or empty.
    pub time: String,
    pub comment: String,
    pub image_count: u32,
    /// 0 for reports and other objects without pixels.
    pub frame_count: u32,
    pub key_image_count: u32,
    /// Frame in the middle of the display order. `None` without pixels.
    pub representative: Option<FrameEntry>,
}

/// One frame of a series.
#[derive(Clone, PartialEq, Eq)]
pub struct FrameEntry {
    pub image: ImageId,
    pub source: FrameRef,
    pub instance_number: Option<i32>,
    pub key_image: bool,
}

/// There are only a few albums, so the size of the filter does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum AlbumKind {
    Manual,
    Smart(crate::StudyFilter),
    /// A smart album whose filter this version cannot read. It lists nothing.
    Unreadable,
}

/// One file of the library, with or without pixels, as needed to send it.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredFile {
    pub image: ImageId,
    pub series: SeriesId,
    pub study: StudyId,
    pub path: std::path::PathBuf,
    /// `None` when the file has none.
    pub sop_class_uid: Option<String>,
    /// `None` when the file has none.
    pub sop_instance_uid: Option<String>,
    pub transfer_syntax_uid: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    pub id: AlbumId,
    pub name: String,
    pub kind: AlbumKind,
    pub study_count: u32,
}

/// What [`crate::Library::delete_studies`] and the like have done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeleteReport {
    pub studies: u32,
    pub images: u32,
    /// Files removed from the library folder.
    pub files_removed: u32,
    /// Copies that could not be removed now, for example because they are
    /// open in another program. They are tried again later.
    pub files_pending: u32,
    /// Files indexed in place: forgotten, but left on disk.
    pub files_left: u32,
}

/// A file from the incoming folder or the network that could not be imported.
#[derive(Clone, PartialEq, Eq)]
pub struct QuarantineEntry {
    pub id: QuarantineId,
    pub path: std::path::PathBuf,
    /// Name when it arrived. May identify a patient.
    pub original_name: String,
    pub reason: String,
    pub date: UnixTime,
}

/// Small picture of a frame, RGBA with 4 bytes per pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

macro_rules! debug_id {
    ($($t:ident)*) => {$(
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($t)).field("id", &self.id).finish_non_exhaustive()
            }
        }
    )*};
}
debug_id!(StudyRow SeriesRow QuarantineEntry);

impl fmt::Debug for StoredFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredFile")
            .field("image", &self.image)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for FrameEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameEntry")
            .field("image", &self.image)
            .field("frame", &self.source.frame)
            .finish_non_exhaustive()
    }
}
