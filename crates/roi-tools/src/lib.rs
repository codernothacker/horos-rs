//! Tools for ROIs, without UI: a document with undo, drawing and editing with the
//! pointer, copy and propagation, region growing and morphology.
//!
//! # Conventions
//! As in `viewer-roi`: an integer coordinate is the *centre* of a pixel, and an ROI
//! holds the pixels whose centre is inside. Patient space is LPS in mm.
//!
//! # Parts
//! - [`Document`] holds the ROIs of any number of images. All changes go through
//!   [`Document::apply`], and one call is one undo step.
//! - [`Editor`] turns pointer and key events into changes. While the user drags, the
//!   document stays as it is and [`Editor::shown`] gives what to draw.
//! - [`edit`] has the commands that need no pointer, and [`Clipboard`] copies ROIs to
//!   other images by patient position.
//! - [`grow`] and [`morphology`] work on voxels and masks and know no document.
//!
//! Coordinates that are not finite or far too large never cause a panic. They are ignored
//! or refused with a [`Refusal`].

mod clipboard;
mod document;
pub mod edit;
mod editor;
pub mod grow;
mod image;
pub mod morphology;
mod repulsor;
mod transform;

pub use clipboard::{Clipboard, Pasted, Placed, Placement, propagate};
pub use document::{Applied, Change, Document, ImageKey, Limits, RoiId};
pub use editor::{Editor, Event, Modifiers, Outcome, Pointer, Settings, Shown, Style, Tool, View};
pub use image::{ImageInfo, Radius, Refusal};
pub use transform::{Affine, bounds};
