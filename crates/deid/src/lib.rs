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
//! Values that are longer than their attribute allows, or have characters that it does not
//! allow, are not kept: with a damaged length a value can hold whole elements, also the
//! patient's name. At the end the copy is searched for the names, numbers and the birth
//! date in the source. If one is found, there is no copy but [`Error::IdentityLeft`].
//! Names are found in their usual other spellings (Müller, Muller, Mueller). Those of two to
//! four letters count only as whole words, and initials do not. Not looked at are pixel data,
//! UIDs, and plain numbers and dates.
//!
//! Reports are emptied or left out. Whoever can make a new one that fits the copies, for
//! example with measurements, finds the new UIDs and dates in the [`Session`] and gives the
//! file to [`Session::seal`], which searches it in the same way.
//!
//! # Where the copy differs from the table
//!
//! The table leaves a choice where the attribute type is not known. The form
//! that is valid for all types is taken: empty for X/Z, a dummy value for X/D,
//! Z/D and X/Z/D. Referenced and Source Image Sequence (X/Z/U*) stay, with new
//! UIDs. Attributes that the table does not list are kept only if their value
//! can be checked; other text becomes `REMOVED`.

mod clean;
mod counts;
mod data;
mod dates;
mod error;
mod identity;
mod known;
mod mapping;
mod profile;
mod session;
mod spelling;
mod table;

pub use dicom_core::Tag;
pub use error::{Error, Result};
pub use identity::Identity;
pub use mapping::NewPatient;
pub use profile::{Dates, Profile};
pub use session::{Report, Session, Warning};
pub use table::EDITION;
