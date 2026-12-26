//! The library in a browser, and for other programs over DICOMweb.
//!
//! [`WebServer`] is off until somebody switches it on, listens on 127.0.0.1 only until somebody
//! lets other computers in, and that only with TLS. It has no account of its own.
//!
//! # What keeps patients' data in
//!
//! * `parse`: only requests for one of our own names are answered (against DNS rebinding), and
//!   none that come from other sites. There are no headers that let other sites read (CORS).
//! * `session`: random tokens, kept as hashes and in memory only. A cookie that scripts cannot
//!   read (`HttpOnly`, `Secure`, `SameSite=Strict`) and a second token that every request has in
//!   a header; one without the other is worth nothing. Guessing passwords gets slower.
//! * `password`: Argon2id.
//! * `site`: every study is checked against the albums of the account, with each request.
//!   Numbers and UIDs are only looked up in the library; no file name comes from a request.
//! * `body`: a strict Content-Security-Policy, and nothing is kept by the browser. The pages
//!   put text in as text, never as HTML.
//! * `rights`: what is stored is for this user of the computer alone.
//! * `server`: limits for connections, sizes and times.
//! * The access log names accounts and numbers of studies, never patients.
//!
//! `upload` lets an account bring files with our page, if the user has allowed that to this
//! account. STOW-RS is left out: other programs store with the DICOM listener.

mod api;
mod body;
mod certificate;
mod dicomweb;
mod error;
mod journal;
mod model;
mod parse;
mod password;
mod picture;
mod rights;
mod route;
mod server;
mod session;
mod site;
mod store;
#[cfg(test)]
mod tests;
mod upload;

pub use certificate::{create_certificate, fingerprint, own_address};
pub use error::{Error, Result};
pub use model::*;
#[cfg(feature = "fuzzing")]
pub use parse::fuzz;
pub use password::check as check_password;
pub use server::WebServer;
