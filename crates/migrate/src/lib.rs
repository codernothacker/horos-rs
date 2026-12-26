//! Takes over a database of Horos: images, albums, smart albums, comments, states, locks,
//! key images, ROIs and reports. No UI.
//!
//! ```no_run
//! use std::sync::atomic::AtomicBool;
//! use viewer_library::Library;
//! use viewer_migrate::{OpenOptions, Options, Source, migrate, records_dir};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let library = Library::open(r"C:\Images\Library")?;
//! let cancel = AtomicBool::new(false);
//! let folder = std::path::Path::new(r"E:\Horos Data");
//! let source = Source::open(folder, &records_dir(&library), &OpenOptions::default())?;
//! let preview = source.preview(&library, &cancel, &mut |_| {})?;
//! println!("{} files, {} missing", preview.files.found, preview.files.missing);
//! let report = migrate(&source, &library, &Options::default(), &cancel, &mut |_| {})?;
//! assert!(report.adds_up());
//! # Ok(())
//! # }
//! ```
//!
//! # The source
//! Nothing is ever written to it. `Database.sql` and what SQLite may have left beside it
//! are copied and only the copy is opened, because even reading a database with a `-wal`
//! writes next to it. The copy is deleted as soon as it is read. What the database says is
//! not trusted: paths are looked up name by name in the listings of the chosen folder, so
//! none can lead out of it, and every text and number of rows has a limit.
//!
//! # Repeating
//! The library compares the files, so an image is never there twice. Everything else that
//! was taken over is noted in a small database of our own ([`Records`]). What is noted is
//! not applied again, so a comment, key image or album that the user has changed or removed
//! since stays as it is. A value that the library has already always wins over that of
//! Horos; the difference is listed.
//!
//! # ROIs
//! Horos keeps ROIs in DICOM files of the study. They are imported like the images, and
//! `viewer_roi_store::read` reads them there, all files of an image as Horos does. They are
//! not converted: that would show each
//! ROI twice. The first change that a user saves becomes a new version that names the file
//! of Horos as its predecessor. A file that Horos has written again since an earlier import
//! is kept as a conflict for the user to decide, and the one that is here stays in use.

mod albums;
mod error;
mod files;
mod folder;
mod migrate;
mod plist;
mod predicate;
mod preview;
mod records;
mod report;
mod roi_xml;
mod rois;
mod source;
mod store;
mod tables;

#[cfg(feature = "fuzzing")]
pub use albums::fuzz_albums;
pub use albums::{
    AlbumComing, AlbumFile, AlbumStep, AlbumsSaved, add_albums, compare_albums, read_albums,
    save_albums,
};
pub use error::{Error, Result, UseSign};
pub use migrate::{Options, migrate, records_dir};
pub use predicate::NotExact;
pub use preview::{AlbumPlan, Preview};
pub use records::{KeptAlbum, Records};
pub use report::*;
#[cfg(feature = "fuzzing")]
pub use roi_xml::fuzz_roi_xml;
pub use roi_xml::{LARGEST_ROI_XML, RoiXml, RoiXmlError, XmlRoi, read_roi_xml, write_roi_xml};
pub use source::{OpenOptions, Source};
pub use tables::{LARGEST_TABLES, Tables, read_tables, write_color_table};
