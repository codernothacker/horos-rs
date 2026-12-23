//! De-identified copies of DICOM files.
//!
//! Follows the Basic Application Level Confidentiality Profile of DICOM
//! PS3.15 Annex E, with the action table of edition [`EDITION`].
//!
//! ```no_run
//! # fn main() -> viewer_deid::Result<()> {
//! use viewer_deid::{Dates, Profile, Session};
//!
//! let mut profile = Profile::default();
//! profile.dates = Dates::Shift;
//! let mut session = Session::new(profile);
//! let report = session.deidentify_file("in.dcm".as_ref(), "out.dcm".as_ref())?;
//! for warning in &report.warnings {
//!     println!("{warning}");
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Use one [`Session`] for all files that belong together: it keeps the
//! references between them. The pixel data is copied as it is. Text that is
//! burnt into it cannot be found reliably, so [`Report::warnings`] names the
//! files that a person should look at.
//!
//! # Where the copy differs from the table
//!
//! The table leaves a choice where the attribute type is not known. The form
//! that is valid for all types is taken: empty for X/Z, a dummy value for X/D,
//! Z/D and X/Z/D. Referenced and Source Image Sequence (X/Z/U*) stay, with new
//! UIDs. Attributes that the table does not list are kept only if their value
//! can be checked; other text becomes `REMOVED`.

mod clean;
mod data;
mod dates;
mod error;
mod mapping;
mod profile;
mod session;
mod table;

pub use dicom_core::Tag;
pub use error::{Error, Result};
pub use profile::{Dates, Profile};
pub use session::{Report, Session, Warning};
pub use table::EDITION;
