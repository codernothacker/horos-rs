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
//!
//! `examples/measure_horos_export.rs` measures the ROIs of a Horos export with both
//! rules, and `tools/compare_horos_measures.py` compares the results with Horos.
//!
//! `viewer-roi-store/tests/horos_session.rs` does so for 28 ROIs of all kinds that Horos
//! 4.0.1 wrote and measured, also open, on colour and partly outside: its rule gives
//! every one of its values. Brush and point ROIs have the same pixels in both programs.
//! The SD has the divisor n - 1 in both. The "Length" that Horos exports for a smooth or
//! brush ROI is another one than here: along the control points, and along a contour
//! that cuts the corners of the pixels. What it *shows* for a smooth one is the curve.
//!
//! # Smooth outlines
//! Horos draws and measures polygons and pencil outlines as a smooth curve through
//! their points, unless the user turns that off. [`Roi::smooth`] says so, and the
//! methods of [`Roi`] use the curve for everything. The functions that take a
//! [`Shape`] take it as it is, straight between its points.

mod archiver;
mod body;
mod fill;
pub mod horos;
mod layer;
mod mask;
mod measure;
mod morph;
mod profile;
mod roi;
mod shape;
mod spline;
mod stats;
mod trace;
pub mod typedstream;
mod ultrasound;
mod volume;

pub use body::{Bodies, MOST_BODIES, bodies};
pub use layer::{Layer, Picture, PictureError};
pub use mask::Mask;
pub use measure::{
    LengthUnit, Spacing, SpacingOrigin, angle_degrees, area, calibrated, format_length_mm, length,
    length_3d_mm, parts, perimeter,
};
pub use morph::{GENERATED, missing_rois};
pub use profile::{Profile, Sample, profile};
pub use roi::Roi;
pub use shape::{Flip, Hit, HitParams, Point, Shape, axes, hit_test};
pub use spline::CURVE_TOLERANCE;
pub use stats::{
    Channel, Histogram, HistogramSpec, Stats, StatsError, histogram, pixel_values, statistics,
};
pub use trace::{outlines, with_holes};
pub use ultrasound::UsSpacingError;
pub use volume::{
    SeriesVolume, SliceArea, VolumeError, VolumeEstimate, volume_from_areas, volume_from_slices,
    volume_over_series,
};
