use dicom_core::Tag;

use crate::bounded::{BoundedError, MAX_INFLATED};
use crate::codec::unsupported_name;

pub type Result<T, E = DicomError> = std::result::Result<T, E>;

/// Why a file, frame or attribute could not be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DicomError {
    #[error("could not read the file: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a DICOM file")]
    NotDicom,
    #[error("malformed DICOM data at byte {offset}: {reason}")]
    Malformed { offset: u64, reason: &'static str },
    #[error("the DICOM data set could not be parsed: {0}")]
    DataSet(String),
    #[error("missing attribute {name} {tag}")]
    Missing { tag: Tag, name: &'static str },
    #[error("invalid attribute {name} {tag}: {value}")]
    Invalid {
        tag: Tag,
        name: &'static str,
        value: String,
    },
    #[error("the file has no pixel data")]
    NoPixelData,
    #[error("frame {frame} is out of range, the file has {count}")]
    FrameOutOfRange { frame: u32, count: u32 },
    #[error("pixel data is truncated: {needed} bytes needed, {available} available")]
    Truncated { needed: u64, available: u64 },
    #[error("cannot tell which of the {fragments} fragments belong to the {frames} frames")]
    AmbiguousFragments { fragments: usize, frames: u32 },
    #[error("the frame needs {needed} bytes or samples, more than the limit of {limit}")]
    TooLarge { needed: u64, limit: u64 },
    #[error("unsupported transfer syntax {0}{names}", names = named(.0))]
    UnsupportedTransferSyntax(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("{codec} decoding failed: {message}")]
    Codec {
        codec: &'static str,
        message: String,
    },
    #[error("the {codec} image does not match the file header: {detail}")]
    CodestreamMismatch { codec: &'static str, detail: String },
}

fn named(uid: &str) -> String {
    unsupported_name(uid).map_or_else(String::new, |n| format!(" ({n})"))
}

impl From<BoundedError> for DicomError {
    fn from(e: BoundedError) -> Self {
        let (offset, reason) = match e {
            BoundedError::Io(e) => return Self::Io(e),
            BoundedError::Syntax(text) => return Self::DataSet(text),
            BoundedError::TooLarge => {
                return Self::TooLarge {
                    needed: MAX_INFLATED + 1,
                    limit: MAX_INFLATED,
                };
            }
            BoundedError::End { offset } => (offset, "unexpected end of data"),
            BoundedError::TooLong { offset } => {
                (offset, "an element is longer than the data that holds it")
            }
            BoundedError::TooDeep { offset } => (offset, "sequences are nested too deeply"),
            BoundedError::TooMany { offset } => (offset, "too many elements"),
        };
        Self::Malformed { offset, reason }
    }
}

impl DicomError {
    pub(crate) fn codec(codec: &'static str, message: impl ToString) -> Self {
        Self::Codec {
            codec,
            message: message.to_string(),
        }
    }
}

/// Run third-party code so that a panic inside it becomes an error.
/// This has no effect in a build with `panic = "abort"`.
pub(crate) fn contain<T>(what: &'static str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(DicomError::codec(what, "internal panic")))
}
