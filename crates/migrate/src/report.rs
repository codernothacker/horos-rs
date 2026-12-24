//! What an import has done. `Debug` leaves out paths and texts, which may name patients.

use std::fmt;
use std::path::PathBuf;

use viewer_library::{AlbumId, FileProblem, StopReason, StudyId};
use viewer_roi_store::Problem;

use crate::predicate::NotExact;

/// What became of the things of one kind. [`Self::adds_up`] always holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// In the database of Horos.
    pub found: u64,
    /// New in the library.
    pub taken: u64,
    /// The library had the same already, or it was taken over by an earlier import. In the
    /// second case the user may have changed it since, which is left so.
    pub present: u64,
    /// The library had something else, which was kept. Each is an [`Issue`].
    pub kept: u64,
    /// What it belongs to is not in the library, for example because its file is missing.
    pub without_target: u64,
    /// Damaged or not possible. Each is an [`Issue`].
    pub failed: u64,
    /// The import was stopped before.
    pub not_done: u64,
}

impl Tally {
    pub fn adds_up(&self) -> bool {
        let sum = self.taken + self.present + self.kept + self.without_target + self.failed;
        self.found == sum + self.not_done
    }
}

/// Files with images and other objects. An image of several frames has several rows in the
/// database but is one file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileTally {
    /// Different files that the database names.
    pub found: u64,
    pub missing: u64,
    /// Files that Horos only pointed to, or that a link leads to. They are not in the
    /// folder and were not touched. The user can import them like any other file.
    pub outside: u64,
    /// The database names no usable file.
    pub no_path: u64,
    pub unreadable: u64,
    pub imported: u64,
    /// The library had the same data already.
    pub duplicates: u64,
    /// The file in the library was gone or damaged and was replaced.
    pub restored: u64,
    /// The library has another file with the same UID. Both are kept, see
    /// [`viewer_library::Library::conflicts`].
    pub conflicts: u64,
    /// Damaged, or not DICOM.
    pub failed: u64,
    pub not_done: u64,
}

impl FileTally {
    pub fn adds_up(&self) -> bool {
        self.found
            == self.missing
                + self.outside
                + self.no_path
                + self.unreadable
                + self.imported
                + self.duplicates
                + self.restored
                + self.conflicts
                + self.failed
                + self.not_done
    }
}

/// Files in the folder that the database does not name. They are not imported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Strays {
    /// In `DATABASE.noindex`.
    pub images: u64,
    /// Received, but not yet taken in by Horos.
    pub waiting: u64,
    /// In `NOT READABLE`.
    pub refused: u64,
    /// In `REPORTS`.
    pub reports: u64,
    /// In `ROIs`, where very old versions kept the files with ROIs.
    pub old_rois: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoiTally {
    /// Single ROIs in all files that could be read.
    pub found: u64,
    /// In the library, with their image, and readable there.
    pub usable: u64,
    /// The image is not in the library.
    pub without_image: u64,
    /// Kept in the file. This program cannot show them, as it does not have the kind.
    pub other_kind: u64,
    /// Kept in the file, but damaged, or without what this program needs to show them.
    pub unreadable: u64,
    /// Horos has changed their file since an earlier import. The library uses the one that it
    /// had, and keeps this one as a conflict.
    pub changed_in_horos: u64,
    /// Among the usable ones: shown on all images of the series in Horos, here on one.
    pub on_whole_series: u64,
}

impl RoiTally {
    pub(crate) fn add(&mut self, t: &Self) {
        self.found += t.found;
        self.usable += t.usable;
        self.without_image += t.without_image;
        self.other_kind += t.other_kind;
        self.unreadable += t.unreadable;
        self.changed_in_horos += t.changed_in_horos;
        self.on_whole_series += t.on_whole_series;
    }

    pub fn adds_up(&self) -> bool {
        self.found
            == self.usable
                + self.without_image
                + self.other_kind
                + self.unreadable
                + self.changed_in_horos
    }
}

/// What the library has no place for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NotTaken {
    /// Comments of images.
    ImageComments,
    /// Of series and images. The library has a state for studies only.
    SeriesStates,
    /// Window, zoom and rotation of series.
    ViewSettings,
    /// Studies with stored windows of Horos.
    WindowStates,
    /// Studies with a link to a dictation.
    Dictations,
    /// Files in `3DSTATE`.
    ThreeDStates,
    /// Templates for reports and web pages.
    Templates,
    /// Entries of the network log.
    LogEntries,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IssueKind {
    // Source
    /// The database is damaged. What could be read was taken over.
    DatabaseDamaged,
    /// Fields with a value that cannot be, `count` of them.
    FieldDamaged,
    /// Rows whose series, study or album does not exist, `count` of them. Files of such
    /// images are imported all the same.
    WithoutParent,
    /// Horos kept the images in another folder, whose path on the Mac is the text. Let the
    /// user choose it, see [`crate::OpenOptions::data_folder`].
    DataElsewhere,
    // Files
    FileMissing,
    FileOutside,
    NoPath,
    FileUnreadable(std::io::ErrorKind),
    FileFailed(FileProblem),
    // Annotations. The text is that of Horos.
    StudyComment,
    SeriesComment,
    Status,
    BadStatus,
    /// It lies in the future, or is no date at all.
    BadDate,
    /// The file in the library does not have this frame.
    KeyFrame,
    // ROIs
    RoiFile(String),
    Roi(Problem),
    /// ROIs whose image is not in the library, `count` of them.
    RoiWithoutImage,
    /// Horos has changed this file with `count` ROIs since an earlier import. The one that is
    /// here stays in use.
    RoisChanged,
    // Reports
    /// An address on the web, not a file.
    ReportIsLink,
    ReportMissing,
    /// It is not in the folder of the database.
    ReportOutside,
    ReportFailed(std::io::ErrorKind),
}

/// One thing that did not go as the user expects.
#[derive(Clone, PartialEq, Eq)]
pub struct Issue {
    pub kind: IssueKind,
    /// The file, as found or as the database names it.
    pub path: Option<PathBuf>,
    pub study: Option<StudyId>,
    /// What Horos has, when it was not taken over.
    pub text: Option<String>,
    pub count: u64,
}

impl Issue {
    pub(crate) fn new(kind: IssueKind) -> Self {
        Self {
            kind,
            path: None,
            study: None,
            text: None,
            count: 1,
        }
    }
}

impl fmt::Debug for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Issue({:?}, {})", self.kind, self.count)
    }
}

/// Issues in the order they were found. A database without its images could have millions,
/// so the list has a limit; the counts in [`Report`] are complete all the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Issues {
    pub list: Vec<Issue>,
    /// Not in the list.
    pub omitted: u64,
}

impl Issues {
    pub const MAX: usize = 100_000;

    pub(crate) fn add(&mut self, issue: Issue) {
        if self.list.len() < Self::MAX {
            self.list.push(issue);
        } else {
            self.omitted += 1;
        }
    }

    pub(crate) fn add_many(&mut self, kind: IssueKind, count: u64) {
        if count > 0 {
            let mut issue = Issue::new(kind);
            issue.count = count;
            self.add(issue);
        }
    }

    pub(crate) fn add_path(&mut self, kind: IssueKind, path: impl Into<PathBuf>) {
        let mut issue = Issue::new(kind);
        issue.path = Some(path.into());
        self.add(issue);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlbumOutcome {
    /// An ordinary album.
    Album(AlbumId),
    /// A smart album that finds the same studies as in Horos.
    Smart(AlbumId),
    /// A smart album whose rule cannot be kept. It became an ordinary album with the
    /// studies that Horos would show now.
    Snapshot(AlbumId, NotExact),
    /// No album was made, because it would be empty, its content is not known, or the rule
    /// goes by the current time. The rule is kept, see [`crate::Records::albums`].
    OnlyRule(NotExact),
    /// An earlier import made it and the user has deleted it.
    Deleted,
    /// Stopped before.
    NotDone,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AlbumResult {
    /// In Horos. The library has another one when the name was taken.
    pub name: String,
    /// The rule of a smart album as Horos has it.
    pub predicate: Option<String>,
    pub outcome: AlbumOutcome,
    /// The album was there before this import.
    pub existing: bool,
    /// Studies that the user put into it, or that the rule of a snapshot finds.
    pub studies: Tally,
}

impl fmt::Debug for AlbumResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlbumResult")
            .field("outcome", &self.outcome)
            .field("studies", &self.studies)
            .finish_non_exhaustive()
    }
}

/// The result of [`crate::migrate`].
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub files: FileTally,
    pub strays: Strays,
    /// `taken` when the study gained images.
    pub studies: Tally,
    pub study_comments: Tally,
    /// Horos fills them from the images when it imports.
    pub series_comments: Tally,
    /// Comments 2 to 4 of studies and series: notes of the study.
    pub more_comments: Tally,
    /// When a study was added to Horos. The library shows this date, and keeps apart when
    /// the study arrived here, see [`viewer_library::StudyRow::date_arrived`].
    pub dates_added: Tally,
    /// When a study was last opened. The later date wins.
    pub dates_opened: Tally,
    /// States other than "empty".
    pub statuses: Tally,
    pub locks: Tally,
    pub key_images: Tally,
    pub roi_files: Tally,
    pub rois: RoiTally,
    /// Attached to their studies. A folder of Pages becomes a zip file.
    pub reports: Tally,
    /// In the order of Horos.
    pub albums: Vec<AlbumResult>,
    pub not_taken: Vec<(NotTaken, u64)>,
    /// Files that Horos made for its own data: ROIs, annotations, reports and window
    /// states. They are among the files and are in the library as documents.
    pub internal_files: u64,
    pub issues: Issues,
    /// `None` when all was dealt with. Else repeat the import to do the rest.
    pub stopped: Option<StopReason>,
    /// The database has the same bytes as before.
    pub source_unchanged: bool,
}

impl Report {
    /// Whether everything that was found is accounted for.
    pub fn adds_up(&self) -> bool {
        let tallies = [
            &self.studies,
            &self.study_comments,
            &self.series_comments,
            &self.more_comments,
            &self.dates_added,
            &self.dates_opened,
            &self.statuses,
            &self.locks,
            &self.key_images,
            &self.roi_files,
            &self.reports,
        ];
        let albums = self.albums.iter().map(|a| &a.studies);
        self.files.adds_up()
            && self.rois.adds_up()
            && tallies.into_iter().chain(albums).all(Tally::adds_up)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Looking for the files of the database.
    Finding,
    /// Copying them. Takes nearly all of the time.
    Files,
    /// Comments, states, locks and key images.
    Annotations,
    Albums,
    Rois,
    Reports,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}
