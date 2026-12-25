use std::io;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a call failed. The text never holds patient data, passwords or paths.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("the {0} does not exist")]
    NotFound(&'static str),
    #[error(
        "the settings were made by a newer version (schema {found}, this program knows {known})"
    )]
    NewerVersion { found: i64, known: i64 },
    #[error("database error ({:?})", .0.sqlite_error_code())]
    Database(#[from] rusqlite::Error),
    #[error("a setting could not be stored or read")]
    Format(#[from] serde_json::Error),
    #[error("library: {0}")]
    Library(#[from] viewer_library::Error),
    #[error("a file could not be read or written: {}", .0.kind())]
    File(#[from] io::Error),
    #[error("the certificate or its key cannot be used")]
    Certificate,
    #[error(
        "the library is on a disk that keeps no rights of single users (FAT, exFAT, or some network \
         drives), so passwords and keys could be read by others. A library on a disk with NTFS \
         can have a web server"
    )]
    Open,
    #[error(
        "the folder \"web\" of the library, or a file in it, belongs to somebody else or leads \
         elsewhere, so its accounts and passwords are not used. Look at it, and move it away if \
         it is not yours"
    )]
    Foreign,
    #[error("the system gives no random numbers")]
    Random,
    #[error("could not start: {}", .0.kind())]
    Start(io::Error),
}
