//! Saves ROIs as DICOM files and reads them back. No UI and no database.
//!
//! # What is written
//! [`save`] turns a [`RoiSet`] into complete files of the same study:
//! - one Comprehensive SR with TID 1500 "Imaging Measurement Report", in which every
//!   ROI is a measurement group with its coordinates and measured values;
//! - for brush ROIs, binary Segmentation objects, one segment for each ROI. The SR
//!   points to them. Images of another size or orientation need a file of their own.
//!
//! The SR is there even when all ROIs are brushes or none are left: it is the
//! *version* of the set. A changed set is a new SR that names the earlier one as its
//! predecessor; nothing is overwritten. [`lineages`] finds the newest and conflicts.
//!
//! # Coordinates
//! `viewer-roi` has 0 at the centre of the first pixel, DICOM has 0.5 there and allows
//! only 0 to the number of columns or rows. The parts of an ROI outside its image are
//! therefore drawn along the border in the public coordinates ([`Saved::clipped`]).
//!
//! # What only this program understands
//! Handles, smoothing, colour and the like have no place in the standard. They are in a
//! private element of the SR, with a version and a hash of each ROI's public
//! coordinates. If those were changed by another program they win, and
//! [`LoadedRoi::fidelity`] says so. Without the private element an ROI comes back as
//! its drawn outline.
//!
//! # Reading
//! [`read`] also takes measurement reports and segmentations of other programs, and the
//! ROI files of Horos and OsiriX (import only). All input is untrusted: damage gives a
//! [`ReadError`] or a [`Problem`], never a panic, and neither quotes values of the file.
//!
//! [`rtstruct`] reads the contours of an RT Structure Set.
//!
//! # Copies without identity
//! `viewer-deid` leaves reports out or empties them. [`RoiCopies`] makes new files for its
//! copies, with the same outlines on the copied images.
//!
//! [`csv`] writes a table for spreadsheets.

mod clip;
mod codes;
mod color;
mod copies;
mod csv;
mod data;
mod earlier;
mod geometry;
mod horos;
mod measure;
mod model;
mod private;
mod read;
pub mod rtstruct;
mod save;
mod seg;
mod sr;
mod version;

pub use codes::Code;
pub use copies::{Preview, RoiCopies, RoiCopy, StoredObject, Summary};
pub use csv::{CsvOptions, csv};
pub use earlier::restore_later_kinds;
pub use measure::{Measurement, measurements};
pub use model::{
    Header, ImageRef, ImageRois, RoiEntry, RoiSet, Software, SourceImage, Timestamp, ValueUnit,
};
pub use read::{
    Fidelity, LoadedImage, LoadedRoi, Origin, Problem, ReadError, Report, RoiError, is_roi_file,
    read,
};
pub use save::{NewFile, SaveError, Saved, save};
pub use version::{Lineage, Version, lineages};
