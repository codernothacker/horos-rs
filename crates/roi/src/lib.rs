//! ROI model, measurements and import of Horos ROI archives. No UI code.
//!
//! # Coordinates
//! Points are `(column, row)` with an integer at the *centre* of a pixel, as in
//! `viewer-types`. Horos puts an integer at the pixel's top-left corner, so
//! [`horos::ArchivedRoi::to_roi`] subtracts 0.5 from both coordinates. Brush masks
//! are indexed by whole pixels in both programs and are not shifted.
//!
//! # Pixel-inclusion rule
//! A pixel belongs to an ROI when its **centre** is inside the outline.
//! - Polygons, pencil and rectangle: even-odd fill. A centre exactly on a left or
//!   top edge is in, on a right or bottom edge is out, so two ROIs that share an
//!   edge never both count a pixel.
//! - Oval: a centre exactly on the ellipse is in.
//! - Open polygon: filled as if closed by a straight segment (as Horos does).
//! - Brush: the stored pixels. Point: the pixel that contains it.
//! - Pixels outside the frame are ignored.
//!
//! Expected difference from Horos: `ras_FillPolygon` (`DCMPix.m`) truncates each
//! vertex to the pixel containing it, then fills runs *including* both ends, so
//! it also takes most pixels the outline only touches. It is larger by roughly
//! half the perimeter and leans half a pixel right and down. Compiling that
//! function unchanged gave 66 pixels for a 10 x 5 rectangle (here 50) and 95 for
//! a circle of radius 5 (here 81; area 78.5); see `tests/measure.rs`. Mean, SD,
//! min and max can therefore differ at ROI borders, most for small ROIs. Horos
//! ovals are also filled as a 200-point polygon. The *area* of vector shapes is
//! geometric in both programs and does not depend on this rule.

mod fill;
pub mod horos;
mod mask;
mod measure;
mod shape;
pub mod typedstream;
mod volume;

pub use mask::Mask;
pub use measure::{
    LengthUnit, Spacing, Stats, StatsError, angle_degrees, area, format_length_mm, length,
    length_3d_mm, perimeter, statistics,
};
pub use shape::{Hit, HitParams, Point, Roi, Shape, hit_test};
pub use volume::{SliceArea, VolumeError, VolumeEstimate, volume_from_areas, volume_from_slices};
