//! Rows handed to the user interface.
//!
//! `Debug` of types with patient data prints ids only, so that a stray
//! `{:?}` in a log line does no harm.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use viewer_types::FrameRef;

macro_rules! id {
    ($(#[$doc:meta])* $vis:vis $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        $vis struct $name(pub i64);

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

id!(pub PatientId);
id!(pub StudyId);
id!(
    /// A display series, see [`crate::grouping`]. Not a Series Instance UID.
    pub SeriesId
);
id!(
    /// One file. Never used again after the image is deleted.
    pub ImageId
);
id!(pub AlbumId);
id!(pub QuarantineId);
id!(
    /// Names a file in the library folder and its thumbnails. Taken from
    /// `pending`, as image and conflict ids are.
    pub(crate) FileId
);
id!(pub AttachmentId);
id!(
    /// A file kept next to an image with the same SOP Instance UID.
    pub ConflictId
);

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
    /// Studies of one patient share this id, also when the user has joined several, see
    /// [`crate::Library::join_patients`]. Name, ID, birth date and sex are those of this study.
    /// For what is listed and opened together.
    pub patient: PatientId,
    /// The patient as the files of this study name it: another one for each name, ID and birth
    /// date, also of patients that were joined. For all that puts images of several studies
    /// into one image or file, as that has the name of only one of them.
    pub patient_in_files: PatientId,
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
    pub performing_physician: String,
    pub institution: String,
    /// The Study ID of the files, not that of the library.
    pub study_id: String,
    pub modalities: Vec<String>,
    /// When the study was added, also when that was in another program that it was taken
    /// over from. Searching and sorting use this one.
    pub date_added: UnixTime,
    /// When it came into this library.
    pub date_arrived: UnixTime,
    pub date_opened: Option<UnixTime>,
    pub status: StudyStatus,
    pub comment: String,
    /// The second to the fourth.
    pub more_comments: [String; 3],
    /// Names of the albums that the study was put into by hand.
    pub albums: String,
    pub locked: bool,
    pub series_count: u32,
    pub image_count: u32,
    /// Frames of multi-frame files counted one by one.
    pub frame_count: u32,
    pub key_image_count: u32,
    /// Files waiting for a decision, see [`crate::Library::conflicts`].
    pub conflict_count: u32,
    /// Studies that were merged into this one, see [`crate::Library::merge_studies`]. The
    /// counts and modalities are those of all of them, the texts, dates and the state are its
    /// own.
    pub merged_count: u32,
    /// Whether one of those is of another patient, by name, ID or birth date. Also when the
    /// user has joined them: the files still say so.
    pub merged_patients: bool,
    /// Names or IDs that this patient has in other studies, see [`crate::Library::spellings`].
    pub other_spellings: u32,
}

/// A patient as the files of some studies have it.
#[derive(Clone, PartialEq, Eq)]
pub struct Spelling {
    /// For [`crate::Library::join_patients`] and [`crate::Library::part_patient`].
    pub patient: PatientId,
    pub name: String,
    pub patient_id: String,
    /// `YYYYMMDD` or empty.
    pub birth_date: String,
    pub sex: String,
    pub studies: u32,
}

impl std::fmt::Debug for Spelling {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Spelling({}, ..)", self.patient.0)
    }
}

/// A study that was merged into another one.
#[derive(Clone, Debug, PartialEq)]
pub struct StudyPart {
    /// With its own values and counts, without the parts of its own.
    pub study: StudyRow,
    pub merged: UnixTime,
    /// What had been merged into it before.
    pub parts: Vec<StudyPart>,
}

/// A text about a study from another program, for reading only. `Debug` prints no text.
#[derive(Clone, PartialEq, Eq)]
pub struct StudyNote {
    /// What it was there, such as `Comment 2`.
    pub title: String,
    pub text: String,
}

/// A point, a length or an angle in the patient, whatever images show the place.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceMeasure {
    /// Given by whoever makes it, and never used for another one.
    pub uid: String,
    /// Names the coordinate system, usually the Frame of Reference UID of the images.
    pub space: String,
    /// In the patient coordinates of DICOM, mm. Without a shape one is a point, two are the ends
    /// of a length, three are an angle with its corner in the middle.
    pub points: Vec<[f64; 3]>,
    /// The thickness of what was looked at, mm. 0 for a thin plane.
    pub slab: f64,
    /// Of a series in time, from 0.
    pub phase: Option<u32>,
    /// Given by the user, or empty. It can name a patient.
    pub name: String,
    /// `None` when the points were made in a plane.
    pub sight: Option<Sight>,
    /// `None` for a point, a length or an angle.
    pub shape: Option<SpaceShape>,
}

/// What is drawn through the points of a [`SpaceMeasure`]. All of them lie in one plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpaceShape {
    /// Four corners, one after the other.
    Rectangle,
    /// The corners of the rectangle that it touches.
    Oval,
    OpenPolygon,
    ClosedPolygon,
    /// An outline drawn by hand, closed.
    Pencil,
    /// Its name, at one point.
    Text,
    /// Head and tail.
    Arrow,
}

impl SpaceShape {
    /// How many points it can have.
    pub fn points(self) -> std::ops::RangeInclusive<usize> {
        match self {
            Self::Rectangle | Self::Oval => 4..=4,
            Self::OpenPolygon => 2..=MOST_POINTS,
            Self::ClosedPolygon | Self::Pencil => 3..=MOST_POINTS,
            Self::Text => 1..=1,
            Self::Arrow => 2..=2,
        }
    }
}

/// Of a [`SpaceMeasure`] with a shape.
pub const MOST_POINTS: usize = 4096;

/// About points that were found by looking into a volume from outside, as in 3D.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sight {
    /// In a projection of the largest or smallest value. Otherwise in a volume rendering.
    pub projection: bool,
    /// For each point between which places in the line of sight the thing lies that was
    /// clicked, mm. Both are the point itself when there is no doubt.
    pub reach: Vec<[[f64; 3]; 2]>,
}

/// A file that belongs to a study, for example a report as a text document.
#[derive(Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: AttachmentId,
    pub study: StudyId,
    /// Name when it was attached, without characters that a file system refuses. May
    /// identify a patient.
    pub name: String,
    pub size: u64,
    pub date: UnixTime,
    /// The stored file, with a name of the library. Do not let it be changed; see
    /// [`crate::Library::copy_attachment`].
    pub path: std::path::PathBuf,
}

/// One value for [`crate::Library::fill_in`].
#[derive(Clone, PartialEq)]
pub enum Annotation {
    /// When the study was added to another program.
    Added(StudyId, UnixTime),
    /// When it was opened there. The later time counts.
    Opened(StudyId, UnixTime),
    Status(StudyId, StudyStatus),
    StudyComment(StudyId, String),
    SeriesComment(SeriesId, String),
    Lock(StudyId),
    /// Image and frame.
    KeyImage(ImageId, u32),
    /// Into a manual album.
    InAlbum(AlbumId, StudyId),
    Note(StudyId, StudyNote),
}

/// What became of an [`Annotation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Filled {
    /// The library had this value, or one that makes it needless.
    Same,
    New,
    /// The library has another value, which stays.
    Kept,
    /// There is no such study, series, frame or manual album.
    NotFound,
}

/// One display series, see [`crate::grouping`].
#[derive(Clone, PartialEq)]
pub struct SeriesRow {
    pub id: SeriesId,
    /// The one that was asked for.
    pub study: StudyId,
    /// The study it belongs to when that was merged into the other one, see
    /// [`crate::Library::merge_studies`]. Its texts and its patient are the right ones for the
    /// images of the series.
    pub merged_from: Option<Arc<MergedFrom>>,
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

/// Where a series of a merged study comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct MergedFrom {
    pub study: StudyRow,
    /// Not the patient of the study that it is shown in.
    pub other_patient: bool,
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
    /// The study of the file, also when that is merged into the one that was asked for.
    pub study: StudyId,
    pub path: std::path::PathBuf,
    /// `None` when the file has none.
    pub sop_class_uid: Option<String>,
    /// `None` when the file has none.
    pub sop_instance_uid: Option<String>,
    pub transfer_syntax_uid: String,
    /// `None` when the file has none.
    pub study_instance_uid: Option<String>,
    /// False for reports, documents, presentation states and the like.
    pub has_pixels: bool,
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

/// How a conflicting file differs from the one in use. When several apply, the
/// first of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConflictKind {
    /// Attributes that say whose image it is: name, ID, birth date and sex of
    /// the patient, or UID, date, accession number and the like of the study.
    Identity,
    /// Other pixel values, or one of them is compressed with loss.
    Pixels,
    /// Only other attributes, private ones included.
    Attributes,
    /// The files could not be compared, for example because one is damaged.
    Unknown,
}

/// Where a conflicting file came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConflictOrigin {
    /// [`crate::Library::import`].
    Import,
    /// The network or the incoming folder.
    Received,
    /// It was the image in use until [`crate::Library::use_new`].
    Replaced,
}

/// A file with the SOP Instance UID of an image in the library, but with
/// different data. Kept until the user decides.
#[derive(Clone, PartialEq, Eq)]
pub struct Conflict {
    pub id: ConflictId,
    pub study: StudyId,
    /// The image in use.
    pub image: ImageId,
    pub path: std::path::PathBuf,
    /// Name when it arrived, empty when not known. May identify a patient.
    pub original_name: String,
    pub origin: ConflictOrigin,
    pub kind: ConflictKind,
    /// When it arrived or was replaced.
    pub date: UnixTime,
    /// Bytes. Space in the library folder unless `indexed`.
    pub size: u64,
    /// The file is not in the library folder and is never deleted.
    pub indexed: bool,
}

/// What [`crate::Library::differences`] has found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Differences {
    pub attributes: Vec<AttributeDifference>,
    /// Whether the pixel values are the same. `None` when they could not be
    /// compared, or when one of the files is compressed with loss.
    pub same_pixels: Option<bool>,
}

/// One attribute with its value in both files, as text for display. Long
/// values are cut. `Debug` prints the tag only.
#[derive(Clone, PartialEq, Eq)]
pub struct AttributeDifference {
    pub tag: (u16, u16),
    /// As `PatientName`, or `RequestAttributesSequence[1] > StudyID` inside
    /// sequences. Attributes that are not in the standard have their tag.
    pub name: String,
    /// In the image in use. `None` when it does not have the attribute.
    pub kept: Option<String>,
    /// In the conflicting file.
    pub new: Option<String>,
}

/// What [`crate::Library::use_new`] has done. Lists of series and frames that
/// were read before are out of date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replaced {
    pub study: StudyId,
    /// The image in use. It keeps its id, but the file has another path.
    pub image: ImageId,
    /// The file that was in use before. `None` when it was missing.
    pub conflict: Option<ConflictId>,
    /// The image is now in another display series.
    pub series_changed: bool,
    pub frame_count_changed: bool,
    /// Key frames that the new file does not have.
    pub key_images_dropped: u32,
}

/// Small picture of a frame, RGBA with 4 bytes per pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What is kept for a series by [`crate::Library::keep_large_picture`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LargePicture {
    Picture(Thumbnail),
    /// It was tried, and there can be none for these images.
    Impossible,
}

/// What [`crate::Library::series_thumbnail`] has found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesThumbnail {
    pub picture: Thumbnail,
    /// The image and frame it shows.
    pub image: ImageId,
    pub frame: u32,
    /// False when the middle of the series could not be decoded, and this is
    /// one of the frames next to it.
    pub is_middle: bool,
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
debug_id!(StudyRow Attachment SeriesRow QuarantineEntry Conflict);

impl fmt::Debug for AttributeDifference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (group, element) = self.tag;
        write!(f, "AttributeDifference({group:04X},{element:04X})")
    }
}

impl fmt::Debug for StudyNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StudyNote { .. }")
    }
}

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
