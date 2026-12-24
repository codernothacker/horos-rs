//! Reports of studies. No UI and no database.
//!
//! A report begins as a template: an OpenDocument text (`.odt`) with fields such as
//! `«name»`, as Horos has them. [`fill`] puts the values in and gives a document that the
//! user edits in a program of their own. [`default_template`] is ours.
//!
//! A template is untrusted. [`fill`] takes over only what a text needs, leaves out macros,
//! embedded objects and links to other files, and says so in [`Filled::removed`].
//!
//! [`Drafts`] keeps the documents that are being edited, with a copy of each saved state.
//!
//! A finished report is a PDF that the user or LibreOffice has made of the document, see
//! [`Office`]. [`compare`] tells whether it names the patient of the study.
//! [`finish`] puts it into a DICOM object of the study. Each version is a new object that
//! names the ones before. None of them is signed, and each says so.

mod compare;
mod disk;
mod draft;
mod error;
mod fields;
mod object;
mod office;
mod package;
mod pdf_text;
mod table;
mod template;
mod text;
mod xml;

pub use compare::{Compared, Found, compare};
pub use draft::{
    Draft, DraftError, Drafts, Finished, InUse, Kept, Listed, RoiMark, Rois, Shared, State,
    Subject, Watch,
};
pub use error::{Error, Result};
pub use fields::{DateFormat, Day, FIELDS, KEY_IMAGES, MEASUREMENTS, study_fields};
pub use object::{
    ENCAPSULATED_PDF, MAX_PDF, NewReport, ObjectError, Reference, Version, check_pdf, finish,
    pdf_of,
};
pub use office::{Office, OfficeError, TIME_LIMIT};
pub use package::Removed;
pub use table::{Table, measurement_table};
pub use template::{Content, Filled, KeyImage, default_template, fill};
