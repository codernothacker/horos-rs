use viewer_roi::{LengthUnit, Point, Shape, Spacing, length};
use viewer_types::{Frame, PlaneGeometry, dot};

use crate::ImageKey;

/// Largest mask that is made, in pixels: 256 MB.
pub(crate) const MAX_PIXELS: u64 = 1 << 28;

/// Why something was not done. The texts are for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    #[error("The image has no position in the patient.")]
    NoGeometry,
    #[error("The images are not parallel.")]
    NotParallel,
    #[error("The images do not share a coordinate system.")]
    DifferentFrameOfReference,
    #[error("The images differ in size.")]
    DifferentSize,
    #[error("The ROI would lie outside the image.")]
    OutsideImage,
    #[error("The ROI is locked.")]
    Locked,
    #[error("The outline needs more points.")]
    TooFewPoints,
    #[error("The ROI has no such point.")]
    NoSuchPoint,
    #[error("The ROI is too small.")]
    TooSmall,
    #[error("The ROI is empty.")]
    Empty,
    #[error("The image has no pixel spacing in mm.")]
    NoSpacing,
    #[error("The radius is not valid.")]
    BadRadius,
    #[error("Only brush ROIs can be changed this way.")]
    NotABrush,
    #[error("This brush has too many parts for polygons.")]
    TooManyParts,
    #[error("This kind of ROI has no area.")]
    NoArea,
    #[error("The image is too large.")]
    TooLarge,
    #[error("A coordinate is not valid.")]
    NotFinite,
    #[error("The ROI no longer exists.")]
    NoSuchRoi,
    #[error("The ROI was changed in the meantime.")]
    Changed,
    #[error("The drawing was started on another image.")]
    OtherImage,
    #[error("Select two or more ROIs on one image.")]
    OneAlone,
    #[error("Select two or more brush ROIs on one image.")]
    OneBrush,
    /// Of the repulsor. The words of Horos.
    #[error(
        "The Repulsor tool works only if ROIs (Length ROI, Opened and Closed Polygon ROI and \
         Pencil ROI) are on the image."
    )]
    NoLine,
    #[error("No image between these ROIs is without one.")]
    NothingMissing,
}

/// What the tools need to know of an image.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageInfo {
    pub key: ImageKey,
    pub width: u32,
    pub height: u32,
    pub spacing: Spacing,
    pub plane: Option<PlaneGeometry>,
    /// Frame of Reference UID (0020,0052). Two images whose values are known and differ
    /// have no common position. Give it whenever ROIs may go to another series.
    pub frame_of_reference: Option<String>,
}

impl ImageInfo {
    /// The frame of reference is not known here.
    pub fn of_frame(key: ImageKey, frame: &Frame) -> Self {
        ImageInfo {
            key,
            width: frame.width,
            height: frame.height,
            spacing: Spacing::of_frame(frame),
            plane: frame.geometry,
            frame_of_reference: None,
        }
    }

    pub(crate) fn usable_plane(&self) -> Result<&PlaneGeometry, Refusal> {
        let ok = |g: &&PlaneGeometry| {
            let unit = |v| (dot(v, v) - 1.0).abs() < 1e-3;
            let size = |v: f64| v.is_finite() && v > 0.0;
            g.origin.iter().all(|v| v.is_finite())
                && unit(g.row_dir)
                && unit(g.col_dir)
                && dot(g.row_dir, g.col_dir).abs() < 1e-3
                && size(g.col_spacing)
                && size(g.row_spacing)
        };
        self.plane.as_ref().filter(ok).ok_or(Refusal::NoGeometry)
    }

    /// Whether a box `[left, top, right, bottom]` meets the image.
    pub(crate) fn meets(&self, [left, top, right, bottom]: [f64; 4]) -> bool {
        left < f64::from(self.width) - 0.5
            && top < f64::from(self.height) - 0.5
            && right >= -0.5
            && bottom >= -0.5
    }
}

/// Distance between columns and between rows, in the unit of the spacing.
pub(crate) fn pixel_size(spacing: Spacing) -> [f64; 2] {
    let to = |x, y| Shape::Length {
        a: Point::new(0.0, 0.0),
        b: Point::new(x, y),
    };
    [to(1.0, 0.0), to(0.0, 1.0)].map(|l| length(&l, spacing).unwrap_or(1.0))
}

/// Radius of a brush or of a morphology step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Radius {
    /// Round in the patient, so an ellipse where pixels are not square.
    Millimetres(f64),
    /// The same number of pixels in both directions.
    Pixels(f64),
}

impl Radius {
    /// The radius, and the pixel size in the same unit.
    pub(crate) fn metric(self, spacing: Spacing) -> Result<(f64, [f64; 2]), Refusal> {
        let (r, size) = match self {
            Radius::Pixels(r) => (r, [1.0; 2]),
            Radius::Millimetres(r) if spacing.unit() == LengthUnit::Millimetre => {
                (r, pixel_size(spacing))
            }
            Radius::Millimetres(_) => return Err(Refusal::NoSpacing),
        };
        if !(r >= 0.0 && r.is_finite()) {
            return Err(Refusal::BadRadius);
        }
        Ok((r, size))
    }

    /// In columns and in rows.
    pub(crate) fn in_pixels(self, spacing: Spacing) -> Result<(f64, f64), Refusal> {
        let (r, [col, row]) = self.metric(spacing)?;
        Ok((r / col, r / row))
    }
}
