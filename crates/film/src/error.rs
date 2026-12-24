use std::io;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why there is no page. The texts hold no patient data and no paths.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("there are no images to print")]
    Empty,
    #[error("the paper is too small for this many images")]
    NoRoom,
    #[error("the size or the resolution of the paper makes no sense")]
    BadPaper,
    #[error("cancelled")]
    Cancelled,
    #[error("the page cannot be written: {0}")]
    Output(String),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Output(e.kind().to_string())
    }
}
