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
        "the folder of the library is on a disk where passwords and keys cannot be kept from others"
    )]
    Open,
    #[error("the system gives no random numbers")]
    Random,
    #[error("could not start: {}", .0.kind())]
    Start(io::Error),
}
