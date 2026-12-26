use std::io;

use dicom_core::Tag;
use viewer_dicom_core::bounded::BoundedError;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why no copy was made. The texts never hold attribute values or paths, so
/// they are safe to log.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The source error is reduced to its kind because its text can hold a
    /// path, and paths often hold patient names.
    #[error("cannot {action}: {kind}")]
    Io {
        action: &'static str,
        kind: io::ErrorKind,
    },
    #[error("not a DICOM file")]
    NotDicom,
    #[error("malformed data at byte {offset}: {reason}")]
    Malformed { offset: usize, reason: &'static str },
    #[error("the data set is too large")]
    TooLarge,
    #[error("the file does not say what kind of object it is (no SOP Class UID)")]
    MissingSopClass,
    #[error("a DICOMDIR cannot be de-identified; make a new one from the copies")]
    Dicomdir,
    #[error("structured reports are refused unless the profile allows them")]
    StructuredReport,
    #[error("encapsulated documents are refused unless the profile allows them")]
    EncapsulatedDocument,
    #[error(
        "videos are refused unless the profile allows them: a name in the pictures, the sound or \
         the text inside a video cannot be found"
    )]
    Video,
    /// Found when the finished copy was searched.
    #[error(
        "the copy would still hold a name, number or birth date of the patient, in {tag}; \
         the file may be damaged"
    )]
    IdentityLeft { tag: Tag },
    /// The user has chosen what the copies call the patient.
    #[error("the new name or ID says who the patient is; choose another one")]
    NewNameTells,
    #[error("the target file already exists")]
    TargetExists,
    #[error("no value can be chosen for {tag}: {reason}")]
    Replacement { tag: Tag, reason: &'static str },
    #[error("line {line} of the mapping file is not valid")]
    Mapping { line: usize },
    #[error("the system gave no random numbers")]
    Random,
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
        let (offset, reason) = match e {
            BoundedError::Io(e) => return Self::io("read the data set")(e),
            BoundedError::TooLarge | BoundedError::TooMany { .. } => return Self::TooLarge,
            BoundedError::End { offset } => (offset, "unexpected end of data"),
            BoundedError::TooLong { offset } => {
                (offset, "an element is longer than the data that holds it")
            }
            BoundedError::TooDeep { offset } => (offset, "sequences are nested too deeply"),
            _ => (0, "the data cannot be parsed"),
        };
        Self::Malformed {
            offset: offset as usize,
            reason,
        }
    }
}
