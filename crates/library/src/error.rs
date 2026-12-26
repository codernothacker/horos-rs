use std::io;

use crate::model::StudyId;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a library call failed. Its text (`Display`) never holds patient data or paths, so
/// it can be logged. `Debug` can: SQLite names the file of the database and quotes values.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("the disk is full")]
    DiskFull,
    #[error("could not {action}: {}", .source.kind())]
    Io {
        action: &'static str,
        source: io::Error,
    },
    /// The text of SQLite can hold the path of the library, so only its code is shown.
    #[error("database error ({:?})", .0.sqlite_error_code())]
    Database(rusqlite::Error),
    /// See [`crate::Library::loss`]. Nothing was changed.
    #[error("the library is open for reading only, because its database is not complete")]
    ReadOnly,
    /// Another process has this library open.
    #[error("the library is open in another program")]
    InUse,
    #[error("the library was made by a newer version (schema {found}, this program knows {known})")]
    NewerVersion { found: i64, known: i64 },
    /// The library is of an older version and was not changed. See
    /// [`crate::Library::open_without_copy`].
    #[error(
        "the library is of an older version, and there is no room for a copy of its database \
         before it is upgraded ({} MB needed, {} MB free)", .needed.div_ceil(1 << 20), .free >> 20
    )]
    NoRoomForCopy { needed: u64, free: u64 },
    /// The same for another reason.
    #[error(
        "the library is of an older version, and a copy of its database could not be made \
         before it is upgraded: {0}"
    )]
    NoCopy(Box<Error>),
    #[error("the {0} is not in the library")]
    NotFound(&'static str),
    /// Nothing was changed.
    #[error("{} locked studies cannot be deleted or merged", .0.len())]
    Locked(Vec<StudyId>),
    /// Less than two studies, or they are merged already.
    #[error("there are no two studies to merge")]
    NothingToMerge,
    /// Less than two, or they are one person already.
    #[error("there are no two patients to join")]
    NothingToJoin,
    /// Nothing was changed.
    #[error("a patient has other names by now that were not asked about")]
    MoreSpellings,
    /// Nothing was changed.
    #[error("a study without a patient name and ID cannot be joined with a patient")]
    Nameless,
    /// Manual and smart albums take different calls.
    #[error("this does not work with this kind of album")]
    WrongAlbumKind,
    #[error("the smart album filter could not be stored or read")]
    Filter,
    #[error("the image could not be decoded")]
    Decode,
    /// Nothing about its single frames is known.
    #[error("the video could not be played")]
    Video,
    /// Nothing was changed.
    #[error("a stored file is damaged or was changed")]
    Damaged,
}

impl Error {
    pub(crate) fn io(action: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| {
            if is_disk_full(&source) {
                Self::DiskFull
            } else {
                Self::Io { action, source }
            }
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => Self::DiskFull,
            _ => Self::Database(e),
        }
    }
}

pub(crate) fn is_disk_full(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}
