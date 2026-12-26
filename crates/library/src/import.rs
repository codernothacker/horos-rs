//! Import of files and folders.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::model::{ConflictId, ImageId, StudyId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportMode {
    /// Copy into the library folder. The sources are not touched.
    Copy,
    /// Only remember where the file is. It is never moved or deleted.
    Index,
}

/// Folder beside the database for files that the program has made itself and that are to be
/// imported. The library passes over all of its other folders in an import.
pub const MADE: &str = "made";

#[derive(Clone, Debug)]
pub struct ImportOptions {
    pub mode: ImportMode,
    /// Files parsed and copied at the same time. 0 picks a number.
    pub workers: usize,
    /// Stop with [`StopReason::DiskFull`] before a copy would leave less.
    pub min_free_bytes: u64,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            mode: ImportMode::Copy,
            workers: 0,
            min_free_bytes: 512 << 20,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WatchOptions {
    pub workers: usize,
    pub min_free_bytes: u64,
    /// Time between two looks at the folder.
    pub interval: Duration,
    /// How long size and date of a file have to stay the same before it is
    /// taken to be complete.
    pub settle: Duration,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            workers: 0,
            min_free_bytes: 512 << 20,
            interval: Duration::from_secs(2),
            settle: Duration::from_secs(2),
        }
    }
}

/// Why one file was not imported. The text holds no patient data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FileProblem {
    #[error("the file is not DICOM")]
    NotDicom,
    #[error("the file is DICOM but holds no object that can be stored, for example a DICOMDIR")]
    NotAnObject,
    #[error("the file is damaged or cut off")]
    Damaged,
    #[error("the file uses an unsupported DICOM encoding")]
    Unsupported,
    #[error("the description of the image is missing or not usable")]
    BadImage,
    /// Not quarantined, because it may be readable later.
    #[error("the file or folder could not be read: {0}")]
    Io(std::io::ErrorKind),
    /// Not quarantined.
    #[error("the file changed while it was read")]
    Changed,
    /// Only with [`ImportMode::Index`].
    #[error("the path is not valid Unicode and cannot be stored")]
    PathNotUnicode,
}

impl FileProblem {
    /// Trying again would not help, so the file can be quarantined.
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Io(_) | Self::Changed | Self::PathNotUnicode)
    }
}

/// A file or folder with a problem. `Debug` leaves out the path, because
/// paths may name patients.
#[derive(Clone, PartialEq, Eq)]
pub struct FileIssue {
    pub path: PathBuf,
    pub problem: FileProblem,
}

impl fmt::Debug for FileIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileIssue({:?})", self.problem)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImportEvent {
    /// Sent a few times per second.
    Progress {
        /// Files found so far. Grows until `scanning` is false.
        found: u64,
        /// Files dealt with, whatever the outcome.
        done: u64,
        scanning: bool,
    },
    /// Images that are new in the library, up to a hundred at a time. Sent
    /// after they were recorded. Duplicates, conflicts and restored files are
    /// not in it.
    Imported(Vec<(ImageId, StudyId)>),
    FileFailed(FileIssue),
    /// A file in a folder that is not DICOM. That is no fault, and it is only left out.
    LeftOut(FileIssue),
    /// A file differs from the one with its SOP Instance UID that is already
    /// in the study. Both are kept, see [`crate::Library::conflicts`].
    Conflict {
        image: ImageId,
        study: StudyId,
        conflict: ConflictId,
    },
    /// An import ends with exactly one of these. A watch sends one for each
    /// batch of files.
    Finished(ImportSummary),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    Cancelled,
    /// Nothing was deleted: sources and incoming files are all still there.
    DiskFull,
    /// Text without patient data.
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub imported: u64,
    /// Already in the library with the same data: every attribute and every
    /// pixel was compared, and only the encoding may differ. Also files that
    /// are already kept as a conflict.
    ///
    /// A file with a known SOP Instance UID but different data, or that could
    /// not be compared, is never counted here but in `conflicts`.
    pub duplicates: u64,
    /// Already in the library, but the file was gone or damaged and is now
    /// replaced, or a file indexed in place has changed on disk.
    pub restored: u64,
    /// The SOP Instance UID is in the study already, with different data. The
    /// first file stays in use and this one is kept next to it.
    pub conflicts: u64,
    pub not_dicom: u64,
    pub failed: u64,
    /// Studies that gained images.
    pub studies: Vec<StudyId>,
    /// `None` when everything was dealt with. Files imported before the stop
    /// stay in the library; the import can simply be repeated.
    pub stopped: Option<StopReason>,
}

impl ImportSummary {
    /// Files dealt with, whatever the outcome.
    pub fn done(&self) -> u64 {
        self.imported
            + self.duplicates
            + self.restored
            + self.conflicts
            + self.not_dicom
            + self.failed
    }
}

/// Outcome of [`crate::Library::import_received`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Received {
    Imported {
        image: ImageId,
        study: StudyId,
    },
    /// The library has the same data already, as this image or as a conflict
    /// with it. The received file is deleted.
    Duplicate {
        image: ImageId,
        study: StudyId,
    },
    /// The SOP Instance UID is in the study already, with different data.
    /// `image` stays in use and the received file is safely kept as
    /// `conflict`, so the sender can be told that it was stored. When it comes
    /// again it is a duplicate.
    Conflict {
        image: ImageId,
        study: StudyId,
        conflict: ConflictId,
    },
    /// Moved to the quarantine folder.
    Quarantined(FileProblem),
    /// The watch of the incoming folder has dealt with the file.
    AlreadyTaken,
}

/// A running import or watch.
///
/// Dropping it does not stop the work, and unread events do not block it.
pub struct ImportJob {
    /// Closed when the job has ended.
    pub events: Receiver<ImportEvent>,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) thread: JoinHandle<()>,
}

impl ImportJob {
    /// Stop soon. Files already copied are still recorded.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Wait for the end and return the last summary.
    pub fn wait(self) -> Option<ImportSummary> {
        let last = self.events.iter().fold(None, |last, event| match event {
            ImportEvent::Finished(summary) => Some(summary),
            _ => last,
        });
        let _ = self.thread.join();
        last
    }
}
