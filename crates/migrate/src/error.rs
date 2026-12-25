use std::io;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a database could be in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseSign {
    /// SQLite has left a `-wal`, `-shm` or `-journal` beside the database. Horos may be
    /// running, or it has crashed. Core Data also leaves them after a normal end.
    OpenJournal,
    /// Horos marks with this file that it is loading the database.
    Loading,
    /// Another program has it open for writing. Only noticed on Windows.
    Locked,
}

/// The texts (`Display`) hold no patient data and no paths.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("the folder holds no Horos database")]
    NotHoros,
    /// We would write into the source, or import from ourselves.
    #[error("the library and the Horos database are in the same folder")]
    Nested,
    /// Ask the user to quit Horos. See [`crate::OpenOptions::horos_is_closed`].
    #[error("the database may be in use by Horos")]
    MayBeInUse(Vec<UseSign>),
    /// It is in use for certain.
    #[error("the database changed while it was copied")]
    Changed,
    #[error("the database could not be read: it is damaged or encrypted")]
    Damaged,
    #[error("this kind of Horos database is not known: it has no {0}")]
    UnknownModel(&'static str),
    #[error("the disk is full")]
    DiskFull,
    #[error("could not {action}: {kind}")]
    Io {
        action: &'static str,
        kind: io::ErrorKind,
    },
    #[error(transparent)]
    Library(#[from] viewer_library::Error),
    #[error("the notes about earlier imports could not be read or written ({:?})", .0.sqlite_error_code())]
    Records(rusqlite::Error),
    #[error("the notes about earlier imports were made by a newer version")]
    NewerRecords,
    #[error("this is not a file with albums, or it is damaged")]
    NotAlbums,
    #[error("cancelled")]
    Cancelled,
}

impl Error {
    pub(crate) fn io(action: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |e| match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            kind => Self::Io { action, kind },
        }
    }
}
