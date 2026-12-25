//! Curved reformation: a path along a vessel or a jaw, and the tissue around it as a flat
//! image. No UI and no GPU.
//!
//! 1. A [`PathEditor`] holds the points that the user sets, with undo. [`PathEditor::path`]
//!    lays a smooth [`Path`] through them.
//! 2. A [`Straightened`] or a [`Stretched`] is the geometry of an image of it, and
//!    [`compute`] fills in the values: a [`CurvedImage`]. While a point is dragged use
//!    [`CurvedView::draft`].
//! 3. A [`CrossSection`] is a plane at a right angle to the path, for the reslicer.
//! 4. [`find_centreline`] proposes the points between two places in a vessel with contrast.
//! 5. [`write_path`] and [`read_path`] keep a path in a file and check that it fits.
//!
//! Patient space is DICOM LPS in millimetres. Pixel coordinates are `[column, row]`, whole at
//! the centres. The path runs down the image; Horos draws it from left to right.
//!
//! # What can be measured
//!
//! | View | along the path | along a row | anything else |
//! |---|---|---|---|
//! | [`Straightened`] | [`CentrelineMm`], in the middle column | [`AcrossMm`]: a diameter | not true |
//! | [`Stretched`] | [`CentrelineMm`], along the drawn curve | [`ProjectionMm`]: true, no diameter | not true |
//! | [`CrossSection`] | - | [`AcrossMm`] | [`AcrossMm`] |
//!
//! [`CurvedView::measure`] decides for two pixels. Both the length and the diameter are only as
//! good as the path: a path that cuts corners is too short, and a cut that is not at a right
//! angle to the vessel makes it too wide.
//!
//! # Limits
//!
//! A path has at most [`MAX_POINTS`] points and [`MAX_LENGTH_MM`]. It is held in pieces of up
//! to 2 mm and 0.1 radians, about 100 bytes each: a few hundred kilobytes for a vessel, and
//! about 10 MB for the worst path that is accepted (tested: under 30 MB). An image has at most [`MAX_PIXELS`].

mod centreline;
mod compute;
mod editor;
mod file;
mod math;
mod measure;
mod path;
mod straightened;
mod stretched;
mod view;

pub use centreline::{Centreline, CentrelineError, CentrelineOptions, find_centreline};
pub use compute::{ComputeError, CurvedImage, compute, slab_samples};
pub use editor::{Edit, PathEditor};
pub use file::{
    EXTENSION, FileError, Fit, Images, MAX_FILE_BYTES, SavedPath, read as read_path,
    write as write_path,
};
pub use measure::{
    AcrossMm, Axes, AxisDistance, CentrelineMm, Measurement, ProjectionMm, StraightMm,
};
pub use path::{
    LENGTH_TOLERANCE_MM, MAX_COORDINATE_MM, MAX_LENGTH_MM, MAX_POINTS, MIN_BEND_RADIUS_MM,
    MIN_POINT_DISTANCE_MM, Path, PathError, PathFrame,
};
pub use straightened::{CrossSection, Straightened, StraightenedOptions};
pub use stretched::{Stretched, StretchedOptions};
pub use view::{CurvedSlab, CurvedView, Located, MAX_PIXELS, MAX_SIDE, ViewError};
