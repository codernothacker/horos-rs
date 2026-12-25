//! DICOM media: read and write a DICOMDIR, and export studies as a folder, an
//! ISO image or a zip file. No UI.
//!
//! ```no_run
//! use std::ops::ControlFlow;
//! use viewer_media::{Container, Dicomdir, Request, export};
//!
//! # fn main() -> viewer_media::Result<()> {
//! let request = Request {
//!     sources: vec![r"C:\Images\1.dcm".into()],
//!     target: r"E:\export.iso".into(),
//!     container: Container::Iso,
//!     ..Request::default()
//! };
//! let report = export(&request, None, &mut |_| ControlFlow::Continue(()))?;
//! println!("{} files, {} left out", report.files, report.left_out.len());
//!
//! if let Some(path) = Dicomdir::find(r"D:\".as_ref()) {
//!     let medium = Dicomdir::open(&path)?;
//!     // For `viewer_library::Library::import`.
//!     let files = [medium.found(), medium.unlisted].concat();
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Conformance
//!
//! The file set follows PS3.10, and the records have the keys that PS3.3
//! Annex F and the General Purpose profiles of PS3.11 (Annexes D and H) ask
//! for. What is not met:
//!
//! - With [`MediaProfile::KeepAll`] files can have transfer syntaxes that no
//!   profile allows. The report counts them.
//! - A profile wants the DICOMDIR in the root of the medium. That is so in an
//!   ISO image, but a folder is written where the caller says.
//! - A DVD or BD needs a UDF file system. The image has ISO 9660 only, which
//!   the profile for CD-R wants.
//! - Objects without a place below a series, such as hanging protocols, colour
//!   palettes and implant templates, are left out and reported.
//! - There are no icon images. No General Purpose profile asks for them.

mod convert;
mod dicomdir;
mod disk;
mod error;
mod export;
mod iso;
mod read;
mod recode;
mod record;
#[cfg(test)]
mod tests;
mod wire;

pub use dicom_core::Tag;
pub use disk::rename;
pub use error::{Error, Reasons, Result};
pub use export::{
    Add, Added, Container, Forbidden, LeftOut, MediaProfile, Note, OnProgress, Progress, Report,
    Request, Room, Stage, export, export_and_add, space, syntax_name,
};
pub use read::{Dicomdir, ListedFile, Location, Patient, Problem, Series, Study};
pub use recode::{Recode, Unsuitable};
pub use record::Change;
