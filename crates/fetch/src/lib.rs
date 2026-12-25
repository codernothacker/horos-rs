//! Fetches one file from a web address that a person has typed, and unpacks a zip file.
//!
//! Nothing that arrives is trusted. Sizes, times, redirects and the number of files have
//! limits, and nothing is stored under a name that somebody else has chosen. An address can
//! hold an identifier of a patient, so no error text, `Debug` output or file name has a part
//! of it.
//!
//! The client is small on purpose: one GET with HTTP/1.1, no cookies, no cache, no proxy and
//! no content encoding. TLS is that of the PACS connections, always with a checked certificate.

mod address;
mod client;
mod line;
mod multipart;
#[cfg(test)]
mod tests;
mod trust;
mod unpack;

use std::io;
use std::time::Duration;

pub use address::Address;
#[cfg(feature = "fuzzing")]
pub use client::fuzz;
pub use client::{About, Ask, Fetch, Login, Sink};
pub use multipart::{Cannot, Parts, Split, boundary};
pub use trust::{Sha256, certificate_of};
pub use unpack::{Unpacked, is_zip, unpack};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("this is not a web address")]
    Address,
    #[error("the address has to begin with https:// or http://")]
    Scheme,
    #[error("a name and a password do not belong into the address. There are fields for them")]
    LoginInAddress,
    #[error("letters outside of ASCII are not possible in the name of a server")]
    HostLetters,
    #[error("the address is not protected, and nobody has agreed to that")]
    NotProtected,
    #[error("no server was found under this name")]
    NoServer,
    #[error("the server cannot be reached")]
    NotReached,
    #[error("the certificate of the server is not trusted by this computer")]
    Certificate,
    #[error("the protected connection could not be made")]
    Tls,
    #[error("the server does not speak HTTP in a way that is understood")]
    Http,
    #[error("the server asks for a user name and a password, or refuses them")]
    Login,
    #[error("the server answered with the error {0}")]
    Status(u16),
    #[error("the server passes on too often")]
    Redirects,
    #[error("the server passes on to an address without protection. That was refused")]
    RedirectNotProtected,
    #[error("the server passes on to another server. That was refused")]
    RedirectElsewhere,
    #[error("a public server passes on into the private network. That was refused")]
    RedirectInside,
    #[error("the answer is a web page and not images. Perhaps the server asks to log in")]
    WebPage,
    #[error("the answer is empty")]
    Empty,
    #[error("the answer is larger than {} GB", .0 / 1_000_000_000)]
    TooLarge(u64),
    #[error("it took too long")]
    TooSlow,
    #[error("the connection ended before everything was there")]
    CutOff,
    #[error(
        "the server does not say how much it sends, and without protection nobody can tell \
         whether everything has arrived. Try the address with https://"
    )]
    NoLength,
    #[error("the zip file is damaged")]
    Zip,
    #[error("the zip file is protected with a password")]
    ZipPassword,
    #[error("the zip file is packed in a way that is not understood")]
    ZipMethod,
    #[error("the zip file has more files than the limit")]
    ZipFiles,
    #[error("the zip file unpacks to more than {} GB", .0 / 1_000_000_000)]
    ZipTooLarge(u64),
    #[error("there is not enough free space on the drive")]
    DiskFull,
    #[error("cancelled")]
    Cancelled,
    #[error("the file could not be written: {}", .0.kind())]
    Io(io::Error),
}

impl Error {
    fn disk(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Io(e),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes that are fetched.
    pub download: u64,
    /// Bytes of all files of a zip file together.
    pub unpacked: u64,
    pub files: u64,
    /// Stays free on the drive.
    pub free: u64,
    pub connect: Duration,
    /// Without a single byte.
    pub idle: Duration,
    /// Fewer bytes than this in this time are as good as none.
    pub slow: (Duration, u64),
    /// For everything up to the last byte.
    pub total: Duration,
}

impl Default for Limits {
    /// Enough for a large study over a slow line.
    fn default() -> Self {
        Self {
            download: 16_000_000_000,
            unpacked: 32_000_000_000,
            files: 200_000,
            free: 1 << 30,
            connect: Duration::from_secs(20),
            idle: Duration::from_secs(60),
            // A kilobyte in a second: no study would ever arrive.
            slow: (Duration::from_secs(300), 300_000),
            total: Duration::from_secs(4 * 3600),
        }
    }
}
