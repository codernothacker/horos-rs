//! What straightened and stretched views have in common.

use viewer_mpr::SlabMode;
use viewer_types::Vec3;

use crate::math::{along, finite, length, sub};
use crate::measure::{Axes, Measurement, StraightMm};

/// Images with more pixels are refused. An image takes 5 bytes per pixel, so 80 MiB.
pub const MAX_PIXELS: u64 = 1 << 24;
/// No side of an image is longer, in pixels.
pub const MAX_SIDE: u32 = 16_384;

/// How far an end of a line may be from the centreline, or from the row of the other end, to
/// count as on it, in pixels.
pub(crate) const SNAP: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ViewError {
    #[error("the pixel size, the width, the slab or the angle is not a usable number")]
    BadNumber,
    #[error("the image would have too many pixels")]
    TooLarge,
    #[error("the path runs along the projection direction, so a stretched view shows nothing")]
    AlongProjection,
}

/// A slab of tissue behind and in front of the surface that a view shows. Distances in the
/// image are those on the surface: how deep in the slab a structure lies cannot be seen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CurvedSlab {
    pub mode: SlabMode,
    /// Between the outermost samples, mm. 0 is the surface alone.
    pub thickness: f64,
}

/// Where a patient point is in a curved view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Located {
    /// Column and row. May be out of the image.
    pub pixel: [f64; 2],
    /// Distance from the surface that the view shows, mm. The point is in the image only when
    /// this is within the slab.
    pub depth_mm: f64,
}

/// Size, scale and slab of a view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    pub size: [u32; 2],
    pub pixel: f64,
    pub slab: CurvedSlab,
    pub reduced: bool,
}

impl Sheet {
    /// `width` and `height` are to be covered, up to half a pixel at the upper and the lower
    /// edge.
    pub fn new(width: f64, height: f64, pixel: f64, slab: CurvedSlab) -> Result<Self, ViewError> {
        let good = |v: f64, least: f64| v.is_finite() && v >= least;
        if !good(pixel, 1e-6) || !good(width, 0.0) || !good(slab.thickness, 0.0) {
            return Err(ViewError::BadNumber);
        }
        // Rounding must not add or drop a pixel.
        let columns = (width / pixel - 1e-6).ceil().max(1.0);
        let rows = (height / pixel + 1e-6).floor() + 1.0;
        let side = f64::from(MAX_SIDE);
        if columns > side || rows > side || columns * rows > MAX_PIXELS as f64 {
            return Err(ViewError::TooLarge);
        }
        Ok(Self {
            size: [columns as u32, rows as u32],
            pixel,
            slab,
            reduced: false,
        })
    }

    /// Column of the middle of the image.
    pub fn middle(&self) -> f64 {
        (f64::from(self.size[0]) - 1.0) / 2.0
    }

    /// What is left of `height` above the first row and below the last one, mm.
    pub fn margin(&self, height: f64) -> f64 {
        (height - (f64::from(self.size[1]) - 1.0) * self.pixel) / 2.0
    }

    pub fn holds(&self, pixel: [f64; 2]) -> bool {
        (0..2).all(|i| pixel[i] >= -0.5 && pixel[i] <= f64::from(self.size[i]) - 0.5)
    }
}

/// A row of the image in patient space.
#[derive(Clone, Copy, Debug)]
pub struct RowLine {
    /// Centre of column 0.
    pub(crate) origin: Vec3,
    /// Unit vector along increasing column index.
    pub(crate) across: Vec3,
    /// Unit vector through the slab.
    pub(crate) depth: Vec3,
}

pub(crate) mod sealed {
    use super::{RowLine, Sheet};

    pub trait Surface {
        fn sheet(&self) -> &Sheet;
        /// `row` need not be a whole number and may be a little out of the image.
        fn line(&self, row: f64) -> RowLine;
    }
}

/// The geometry of a curved image: [`crate::Straightened`] or [`crate::Stretched`].
///
/// Pixel coordinates are `[column, row]`, whole at the centres of pixels. The path runs down
/// the image, so rows follow the path and columns go to the side. The values come from
/// [`crate::compute`].
pub trait CurvedView: sealed::Surface + Send + Sync {
    /// Which distances are true.
    fn axes(&self) -> Axes;

    /// The pixel of a position along the path, which is taken as the nearest end when it is
    /// beyond one.
    fn pixel_at(&self, arc: f64) -> [f64; 2];

    /// The position along the path of the centreline point that is drawn nearest to a pixel,
    /// and their distance in the image in pixels. `None` for a pixel that is not finite.
    fn arc_at(&self, pixel: [f64; 2]) -> Option<(f64, f64)>;

    /// The pixel of a patient point, moved onto the surface at a right angle. Where the
    /// surface passes the same place more than once it is the one nearest to the path. `None`
    /// for a point that is not finite.
    fn locate(&self, patient: Vec3) -> Option<Located>;

    /// What a line between two pixels measures. `None` when one is out of the image.
    fn measure(&self, a: [f64; 2], b: [f64; 2]) -> Option<Measurement>;

    /// The same view with a ninth of the pixels and at most half the samples through a slab,
    /// for dragging. It covers the same part of the path and the same width to about one of
    /// its own pixels, and has a pixel map of its own.
    fn draft(&self) -> Self
    where
        Self: Sized;

    /// Columns and rows.
    fn size(&self) -> [u32; 2] {
        self.sheet().size
    }

    fn mm_per_pixel(&self) -> f64 {
        self.sheet().pixel
    }

    fn slab(&self) -> CurvedSlab {
        self.sheet().slab
    }

    /// The patient point of a pixel, on the surface in the middle of the slab. `None` out of
    /// the image.
    fn to_patient(&self, pixel: [f64; 2]) -> Option<Vec3> {
        if !self.sheet().holds(pixel) {
            return None;
        }
        let line = self.line(pixel[1]);
        Some(along(
            line.origin,
            line.across,
            pixel[0] * self.mm_per_pixel(),
        ))
        .filter(|p| finite(*p))
    }

    /// Straight through the patient. `None` when a pixel is out of the image.
    fn straight_distance(&self, a: [f64; 2], b: [f64; 2]) -> Option<StraightMm> {
        let (a, b) = (self.to_patient(a)?, self.to_patient(b)?);
        Some(StraightMm(length(sub(a, b))))
    }
}

pub(crate) const DRAFT_PIXEL: f64 = 3.0;
