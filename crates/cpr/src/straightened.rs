use std::ops::Range;
use std::sync::Arc;

use viewer_types::{PlaneGeometry, Vec3, dot};

use crate::math::{along, finite, length, scale, sub, turn};
use crate::measure::{AcrossMm, Axes, AxisDistance, CentrelineMm, Measurement};
use crate::path::{Path, PathFrame};
use crate::view::{
    CurvedSlab, CurvedView, DRAFT_PIXEL, Located, MAX_PIXELS, MAX_SIDE, RowLine, SNAP, Sheet,
    ViewError, sealed::Surface,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StraightenedOptions {
    /// Size of the square pixels. See [`Straightened::pixel_mm_for_rows`].
    pub pixel_mm: f64,
    /// Width of the image, with the path in the middle.
    pub width_mm: f64,
    /// Turns the cut about the path, radians, right-handed about its direction. At 0 the
    /// horizontal direction is the normal of the path.
    pub turn: f64,
    pub slab: CurvedSlab,
}

/// The path as a straight line down the middle column. Every row is a line across the path.
///
/// True: lengths along the middle column ([`CentrelineMm`]) and along every row ([`AcrossMm`]),
/// such as a diameter. Not true: all others, also along a column beside the middle one, see
/// [`Self::scale_beside`]. The slab goes to both sides at a right angle to path and row.
///
/// Rows run from the start of the path to its end; what does not fill a pixel is shared by both
/// ends, so the outer edges of the image are up to half a pixel beyond the ends of the path.
#[derive(Clone, Debug)]
pub struct Straightened {
    path: Arc<Path>,
    options: StraightenedOptions,
    sheet: Sheet,
    /// Position of row 0 along the path.
    start: f64,
}

impl Straightened {
    pub fn new(path: Arc<Path>, options: StraightenedOptions) -> Result<Self, ViewError> {
        if !options.turn.is_finite() {
            return Err(ViewError::BadNumber);
        }
        let sheet = Sheet::new(options.width_mm, path.end(), options.pixel_mm, options.slab)?;
        Ok(Self {
            start: sheet.margin(path.end()),
            path,
            options,
            sheet,
        })
    }

    /// The pixel size with which the whole path takes this many rows.
    pub fn pixel_mm_for_rows(path: &Path, rows: u32) -> f64 {
        path.end() / f64::from(rows.max(2) - 1)
    }

    pub fn path(&self) -> &Arc<Path> {
        &self.path
    }

    pub fn options(&self) -> &StraightenedOptions {
        &self.options
    }

    /// The frame of the path at a row, turned as the view, and how far the row is beyond an
    /// end of the path, mm.
    fn frame(&self, row: f64) -> (PathFrame, f64) {
        let arc = self.start + row * self.sheet.pixel;
        let mut frame = self.path.at(arc);
        frame.normal = turn(frame.normal, frame.tangent, self.options.turn);
        frame.binormal = turn(frame.binormal, frame.tangent, self.options.turn);
        (frame, arc - arc.clamp(0.0, self.path.end()))
    }

    /// Between two columns of one row. `None` for columns out of the image.
    pub fn across(&self, a: f64, b: f64) -> Option<AcrossMm> {
        let holds = |column| self.sheet.holds([column, 0.0]);
        (holds(a) && holds(b)).then(|| AcrossMm((a - b).abs() * self.sheet.pixel))
    }

    /// Along the path between two rows. `None` for rows out of the image.
    pub fn along(&self, a: f64, b: f64) -> Option<CentrelineMm> {
        let holds = |row| self.sheet.holds([0.0, row]);
        let arc = |row: f64| self.start + row * self.sheet.pixel;
        (holds(a) && holds(b)).then(|| self.path.length_between(arc(a), arc(b)))
    }

    /// Millimetres of tissue in one millimetre of the image, going down the image at this
    /// pixel. 1 on the path, more on the outer side of a bend, less on the inner side. Zero or
    /// less is beyond the centre of the bend: the picture there repeats tissue that other rows
    /// show, the wrong way round, and must not be read. `None` out of the image.
    pub fn scale_beside(&self, pixel: [f64; 2]) -> Option<f64> {
        if !self.sheet.holds(pixel) {
            return None;
        }
        let (frame, _) = self.frame(pixel[1]);
        let side = (pixel[0] - self.sheet.middle()) * self.sheet.pixel;
        Some(1.0 - side * dot(frame.curvature, frame.normal))
    }

    /// Rows in which some pixels are beyond the centre of the bend, see [`Self::scale_beside`].
    pub fn folded_rows(&self) -> Vec<Range<u32>> {
        let mut found: Vec<Range<u32>> = Vec::new();
        let last = f64::from(self.sheet.size[0]) - 1.0;
        for row in 0..self.sheet.size[1] {
            let folded = [0.0, last].into_iter().any(|column| {
                self.scale_beside([column, f64::from(row)])
                    .is_some_and(|s| s <= 0.0)
            });
            if !folded {
                continue;
            }
            match found.last_mut() {
                Some(range) if range.end == row => range.end = row + 1,
                _ => found.push(row..row + 1),
            }
        }
        found
    }
}

impl Surface for Straightened {
    fn sheet(&self) -> &Sheet {
        &self.sheet
    }

    fn line(&self, row: f64) -> RowLine {
        let (frame, beyond) = self.frame(row);
        let center = along(frame.point, frame.tangent, beyond);
        let left = -self.sheet.middle() * self.sheet.pixel;
        RowLine {
            origin: along(center, frame.normal, left),
            across: frame.normal,
            depth: frame.binormal,
        }
    }
}

impl CurvedView for Straightened {
    fn axes(&self) -> Axes {
        Axes {
            mm_per_pixel: self.sheet.pixel,
            horizontal: AxisDistance::Across,
            vertical: AxisDistance::OnCentreline,
        }
    }

    fn pixel_at(&self, arc: f64) -> [f64; 2] {
        let arc = self.path.at(arc).arc;
        [self.sheet.middle(), (arc - self.start) / self.sheet.pixel]
    }

    fn arc_at(&self, pixel: [f64; 2]) -> Option<(f64, f64)> {
        if !pixel.iter().all(|v| v.is_finite()) {
            return None;
        }
        let arc = self.start + pixel[1] * self.sheet.pixel;
        let on = arc.clamp(0.0, self.path.end());
        let side = pixel[0] - self.sheet.middle();
        Some((on, side.hypot((arc - on) / self.sheet.pixel)))
    }

    fn locate(&self, patient: Vec3) -> Option<Located> {
        if !finite(patient) {
            return None;
        }
        self.path
            .closest(patient, None)
            .into_iter()
            .map(|at| {
                let f = self.path.frame(at);
                let to = sub(patient, f.point);
                (length(to), f, to)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, f, to)| {
                let normal = turn(f.normal, f.tangent, self.options.turn);
                let binormal = turn(f.binormal, f.tangent, self.options.turn);
                // Not zero only beyond an end of the path.
                let arc = f.arc + dot(to, f.tangent);
                Located {
                    pixel: [
                        self.sheet.middle() + dot(to, normal) / self.sheet.pixel,
                        (arc - self.start) / self.sheet.pixel,
                    ],
                    depth_mm: dot(to, binormal),
                }
            })
    }

    fn measure(&self, a: [f64; 2], b: [f64; 2]) -> Option<Measurement> {
        let straight = self.straight_distance(a, b)?;
        let [columns, rows] = [(a[0] - b[0]).abs(), (a[1] - b[1]).abs()];
        let on_path = |p: [f64; 2]| (p[0] - self.sheet.middle()).abs() <= SNAP;
        Some(if on_path(a) && on_path(b) && rows >= columns {
            Measurement::Centreline(self.along(a[1], b[1])?)
        } else if rows <= SNAP {
            Measurement::Across(self.across(a[0], b[0])?)
        } else {
            Measurement::NotTrue { straight }
        })
    }

    fn draft(&self) -> Self {
        let mut options = self.options;
        options.pixel_mm *= DRAFT_PIXEL;
        let mut draft = Self::new(Arc::clone(&self.path), options).unwrap_or_else(|_| self.clone());
        draft.sheet.reduced = true;
        draft
    }
}

/// A plane at a right angle to the path, for the reslicer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossSection {
    /// Position along the path, mm.
    pub arc: f64,
    /// Thin, with the path in the middle. Columns go the same way as in a [`Straightened`]
    /// with the same turn, rows go along the slab of that view, and the normal goes along the
    /// path.
    pub plane: PlaneGeometry,
    pub size: [u32; 2],
}

impl CrossSection {
    /// `arc` is taken as the nearest end when it is beyond one.
    pub fn new(
        path: &Path,
        arc: f64,
        turned: f64,
        size: [u32; 2],
        pixel_mm: f64,
    ) -> Result<Self, ViewError> {
        if !turned.is_finite() || !(pixel_mm.is_finite() && pixel_mm >= 1e-6) {
            return Err(ViewError::BadNumber);
        }
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        if size.contains(&0) || size.iter().any(|n| *n > MAX_SIDE) || pixels > MAX_PIXELS {
            return Err(ViewError::TooLarge);
        }
        let f = path.at(arc);
        let row_dir = turn(f.normal, f.tangent, turned);
        let col_dir = turn(f.binormal, f.tangent, turned);
        let half = size.map(|n| (f64::from(n) - 1.0) / 2.0 * pixel_mm);
        let corner = along(scale(row_dir, -half[0]), col_dir, -half[1]);
        Ok(Self {
            arc: f.arc,
            plane: PlaneGeometry {
                origin: along(f.point, corner, 1.0),
                row_dir,
                col_dir,
                col_spacing: pixel_mm,
                row_spacing: pixel_mm,
            },
            size,
        })
    }

    /// Every distance in a cross section is true and at a right angle to the path. `None` for
    /// pixels that are not finite.
    pub fn distance(&self, a: [f64; 2], b: [f64; 2]) -> Option<AcrossMm> {
        let mm = (a[0] - b[0]).hypot(a[1] - b[1]) * self.plane.col_spacing;
        mm.is_finite().then_some(AcrossMm(mm))
    }
}
