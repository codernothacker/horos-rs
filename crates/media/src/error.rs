use std::fmt;
use std::io;
use std::path::PathBuf;

use viewer_dicom_core::bounded::BoundedError;

use crate::export::LeftOut;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why nothing was written, or why a DICOMDIR cannot be used. The texts never
/// hold paths or values from a file, so they are safe to log.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("cannot {action}: {kind}")]
    Io {
        action: &'static str,
        kind: io::ErrorKind,
    },
    #[error("there is something with the name of the target already")]
    TargetExists,
    #[error("the target needs a name and a folder that exists")]
    BadTarget,
    #[error("the export needs {needed} bytes and only {available} are free")]
    DiskFull { needed: u64, available: u64 },
    #[error("none of the files can be exported")]
    NothingToExport(Reasons),
    #[error("the export was cancelled")]
    Cancelled,
    /// The disk gave back something else than was written.
    #[error("the written data is damaged")]
    Damaged,
    #[error("{0}")]
    Limit(&'static str),
    #[error("a password cannot be empty")]
    EmptyPassword,
    #[error("the system gave no random numbers")]
    Random,
    #[error("the file is not a DICOMDIR")]
    NotADicomdir,
    #[error("malformed DICOMDIR at byte {offset}")]
    Malformed { offset: u64 },
}

/// Why each source was left out. `Debug` leaves out the paths, because they may
/// name patients.
pub struct Reasons(pub Vec<(PathBuf, LeftOut)>);

impl fmt::Debug for Reasons {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.iter().map(|r| &r.1)).finish()
    }
}

impl Error {
    /// For `map_err`: names the step that failed.
    pub(crate) fn io(action: &'static str) -> impl Fn(io::Error) -> Self {
        move |e| Self::Io {
            action,
            kind: e.kind(),
        }
    }
}

impl From<BoundedError> for Error {
    fn from(e: BoundedError) -> Self {
        let offset = match e {
            BoundedError::Io(e) => return Self::io("read the DICOMDIR")(e),
            BoundedError::End { offset }
            | BoundedError::TooLong { offset }
            | BoundedError::TooDeep { offset }
            | BoundedError::TooMany { offset } => offset,
            _ => 0,
        };
        Self::Malformed { offset }
    }
}
