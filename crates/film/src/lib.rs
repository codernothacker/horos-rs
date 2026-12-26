//! Pages with images for paper. No UI and no printer.
//!
//! ```no_run
//! # fn main() -> viewer_film::Result<()> {
//! # let (pictures, source) = (Vec::new(), viewer_engine::DicomSource::new(true));
//! use viewer_film::{Film, Layout, Paper, PdfWriter, Typesetter};
//!
//! let film = Film::new(Paper::new([210.0, 297.0]), Layout::default(), pictures)?;
//! let mut texts = Typesetter::default();
//! let surface = film.paper().surface([300.0; 2]);
//! let mut pdf = PdfWriter::new(std::io::sink())?;
//! for page in 0..film.pages() {
//!     pdf.begin_page(&surface)?;
//!     film.render(page, &surface, &source, &mut texts, &Default::default(), 128, &mut |band| {
//!         pdf.band(band.rgb)
//!     })?;
//!     pdf.end_page()?;
//! }
//! pdf.finish()?;
//! # Ok(())
//! # }
//! ```
//!
//! # What a page says
//!
//! - Everything is placed in millimetres on the paper. The [`Surface`] only says which dots of
//!   a printer or screen are where, so a preview has the same lines of text and the same parts
//!   of the images as the printed page.
//! - Patient and study at the top come from the headers of the images on this page. Images of
//!   another patient or study begin a new page. When a file turns out to have another header
//!   than the one the page was planned with, its image is left out and the page says so.
//! - [`Scaling::TrueSize`] needs a known pixel spacing. An image without one is fitted, and is
//!   marked as not to scale. A spacing at the detector is called that.
//! - Side letters, scale bar, and the notes about scale and cut-off parts cannot be turned off.
//!
//! Images are drawn by [`viewer_render::reference`], with the window, colours, turns and flips
//! of the [`Viewport`](viewer_engine::Viewport) they are shown in.

mod cell;
mod draw;
mod error;
mod leaders;
mod marks;
mod page;
mod paper;
mod pdf;
mod text;

pub use cell::Picture;
pub use error::{Error, Result};
pub use marks::{Ends, Mark, Unseen};
pub use page::{Band, Film, Layout, Outcome, Scale, Scaling};
pub use paper::{Paper, Rect, Surface};
pub use pdf::PdfWriter;
pub use text::Typesetter;

#[cfg(test)]
extern crate self as viewer_film;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
#[cfg(test)]
mod notes_tests;
