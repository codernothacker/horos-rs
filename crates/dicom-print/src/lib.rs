//! Printing on DICOM printers: Print Management as SCU (PS3.4 Annex H).
//!
//! A [`Job`] is a film session on one association. Each page is a film of its own with a single
//! image box, `STANDARD\1,1`, that has the whole page in it. So the printer can neither leave
//! out what stands around the images nor set them in another way than the preview has shown.
//!
//! Everything here blocks, and none of it for longer than the time limits of [`viewer_net`]
//! once the caller wants to stop.
//!
//! # Grey values
//!
//! The dots are what the screen shows, so they are presentation values: the printer is asked for
//! a Presentation LUT with the shape `IDENTITY`, and gets `MONOCHROME2` with the polarity
//! `NORMAL`. A printer that knows no such LUT prints with its own curve, and [`Note::OwnGreys`]
//! says so.
//!
//! # Privacy
//!
//! Pages show patients, and nothing else does: no attribute that is sent names one, and neither
//! errors nor notes repeat what a printer has written.

mod job;
mod printer;
mod status;

pub use job::{Done, Job, Page, Printed, Stop, about};
pub use printer::{
    About, Color, Destination, FilmSize, Identity, Magnification, Medium, Printer, Priority, Tls,
};
pub use status::{Error, Failed, Note, Step};
