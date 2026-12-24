use std::sync::Arc;

use viewer_types::{Vec3, cross, dot};

use crate::math::{along, finite, length, reject, sub, unit};
use crate::measure::{Axes, AxisDistance, CentrelineMm, Measurement, ProjectionMm};
use crate::path::{At, Path, PathFrame};
use crate::view::{
    CurvedSlab, CurvedView, DRAFT_PIXEL, Located, RowLine, SNAP, Sheet, ViewError, sealed::Surface,
};

/// The shadow of the path must have at least this part of its length.
const LEAST_SHADOW: f64 = 0.01;
/// Below this sine of the angle to the projection direction the path has no direction in the
/// image plane.
const NO_DIRECTION: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StretchedOptions {
    /// Size of the square pixels.
    pub pixel_mm: f64,
    /// The horizontal direction of the image in patient space, of any length. See
    /// [`Path::projection_direction`] for one that can be turned about the path.
    pub direction: Vec3,
    /// Added to the left and to the right of the path.
    pub margin_mm: f64,
    pub slab: CurvedSlab,
}

/// The surface that the path sweeps when it is moved along one direction, unrolled. The path is
/// a curve in the image, and its bends that can be seen from the side remain.
///
/// The direction is horizontal and the shadow of the path across it runs down the image. True:
/// lengths along the drawn path ([`CentrelineMm`]), and along a row ([`ProjectionMm`]). A row
/// is not at a right angle to the path, so nothing in this view is a diameter; use a
/// [`crate::CrossSection`] or a [`crate::Straightened`]. Lengths down the image and of oblique
/// lines are not true: they follow the bent surface.
///
/// The slab goes to both sides at a right angle to the surface. As in the straightened view the
/// outer edges are up to half a pixel beyond the ends of the path.
#[derive(Clone, Debug)]
pub struct Stretched {
    path: Arc<Path>,
    options: StretchedOptions,
    sheet: Sheet,
    direction: Vec3,
    /// For every knot: the length of the shadow up to it, the height along the direction, and
    /// the unit vector along the shadow.
    knots: Arc<[Shadow]>,
    /// Shadow at row 0.
    start: f64,
    /// Height in the middle of the image.
    height: f64,
}

#[derive(Clone, Copy, Debug)]
struct Shadow {
    length: f64,
    height: f64,
    heading: Vec3,
}

impl Stretched {
    pub fn new(path: Arc<Path>, options: StretchedOptions) -> Result<Self, ViewError> {
        let direction = Some(options.direction)
            .filter(|d| finite(*d))
            .and_then(unit)
            .ok_or(ViewError::BadNumber)?;
        if !(options.margin_mm.is_finite() && options.margin_mm >= 0.0) {
            return Err(ViewError::BadNumber);
        }
        let heading = |tangent: Vec3| {
            let flat = reject(tangent, direction);
            (length(flat) > NO_DIRECTION).then(|| unit(flat)).flatten()
        };
        let count = path.knot_count();
        // Where the path runs along the direction, the heading from before goes on.
        let mut last = (0..count)
            .find_map(|k| heading(path.knot(k).2))
            .ok_or(ViewError::AlongProjection)?;
        let mut shadow = 0.0;
        let mut knots = Vec::with_capacity(count);
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for k in 0..count {
            let (_, point, tangent) = path.knot(k);
            last = heading(tangent).unwrap_or(last);
            let height = dot(point, direction);
            (low, high) = (low.min(height), high.max(height));
            knots.push(Shadow {
                length: shadow,
                height,
                heading: last,
            });
            if k + 1 < count {
                shadow += path.projected_arc(path.piece_end(k), direction);
            }
        }
        // Also for a value that is not finite.
        if shadow.is_nan() || shadow < LEAST_SHADOW * path.end() {
            return Err(ViewError::AlongProjection);
        }
        let width = high - low + 2.0 * options.margin_mm;
        let sheet = Sheet::new(width, shadow, options.pixel_mm, options.slab)?;
        Ok(Self {
            start: sheet.margin(shadow),
            height: (low + high) / 2.0,
            path,
            options,
            sheet,
            direction,
            knots: knots.into(),
        })
    }

    pub fn path(&self) -> &Arc<Path> {
        &self.path
    }

    pub fn options(&self) -> &StretchedOptions {
        &self.options
    }

    fn shadow_end(&self) -> f64 {
        self.knots[self.knots.len() - 1].length
    }

    fn heading(&self, piece: usize, tangent: Vec3) -> Vec3 {
        let flat = reject(tangent, self.direction);
        if length(flat) > NO_DIRECTION {
            unit(flat).unwrap_or(self.knots[piece].heading)
        } else {
            self.knots[piece].heading
        }
    }

    fn pixel(&self, shadow: f64, height: f64) -> [f64; 2] {
        [
            self.sheet.middle() + (height - self.height) / self.sheet.pixel,
            (shadow - self.start) / self.sheet.pixel,
        ]
    }

    fn pixel_of(&self, at: At, frame: &PathFrame) -> [f64; 2] {
        let shadow = self.knots[at.piece].length + self.path.projected_arc(at, self.direction);
        self.pixel(shadow, dot(frame.point, self.direction))
    }

    /// The path as it is drawn, in pixels, with a point at least every 2 mm.
    pub fn centreline(&self) -> Vec<[f64; 2]> {
        self.knots
            .iter()
            .map(|k| self.pixel(k.length, k.height))
            .collect()
    }

    /// Along the path between the places on it that are drawn nearest to two pixels. `None`
    /// when a pixel is not finite.
    pub fn along(&self, a: [f64; 2], b: [f64; 2]) -> Option<CentrelineMm> {
        let (a, b) = (self.arc_at(a)?, self.arc_at(b)?);
        Some(self.path.length_between(a.0, b.0))
    }

    /// Between two columns of one row. No diameter. `None` for columns out of the image.
    pub fn along_projection(&self, a: f64, b: f64) -> Option<ProjectionMm> {
        let holds = |column| self.sheet.holds([column, 0.0]);
        (holds(a) && holds(b)).then(|| ProjectionMm((a - b).abs() * self.sheet.pixel))
    }
}

impl Surface for Stretched {
    fn sheet(&self) -> &Sheet {
        &self.sheet
    }

    fn line(&self, row: f64) -> RowLine {
        let shadow = self.start + row * self.sheet.pixel;
        let on = shadow.clamp(0.0, self.shadow_end());
        let piece = self
            .knots
            .partition_point(|k| k.length <= on)
            .saturating_sub(1)
            .min(self.knots.len() - 2);
        let before = self.knots[piece].length;
        let whole = self.knots[piece + 1].length - before;
        let at = self
            .path
            .find_projected(piece, on - before, whole, self.direction);
        let frame = self.path.frame(at);
        let heading = self.heading(piece, frame.tangent);
        let left =
            self.height - self.sheet.middle() * self.sheet.pixel - dot(frame.point, self.direction);
        RowLine {
            origin: along(
                along(frame.point, heading, shadow - on),
                self.direction,
                left,
            ),
            across: self.direction,
            depth: cross(heading, self.direction),
        }
    }
}

impl CurvedView for Stretched {
    fn axes(&self) -> Axes {
        Axes {
            mm_per_pixel: self.sheet.pixel,
            horizontal: AxisDistance::AlongProjection,
            vertical: AxisDistance::Neither,
        }
    }

    fn pixel_at(&self, arc: f64) -> [f64; 2] {
        let at = self.path.find(self.path.at(arc).arc);
        self.pixel_of(at, &self.path.frame(at))
    }

    fn arc_at(&self, pixel: [f64; 2]) -> Option<(f64, f64)> {
        if !pixel.iter().all(|v| v.is_finite()) {
            return None;
        }
        let places = self.centreline();
        (0..places.len() - 1)
            .map(|k| {
                let (a, b) = (places[k], places[k + 1]);
                let (step, to) = (
                    [b[0] - a[0], b[1] - a[1]],
                    [pixel[0] - a[0], pixel[1] - a[1]],
                );
                let square = step[0] * step[0] + step[1] * step[1];
                let t = ((step[0] * to[0] + step[1] * to[1]) / square).clamp(0.0, 1.0);
                // A piece without length has t = NaN.
                let t = if t.is_nan() { 0.0 } else { t };
                let away = (to[0] - t * step[0]).hypot(to[1] - t * step[1]);
                let (from, until) = (self.path.knot(k).0, self.path.knot(k + 1).0);
                (from + t * (until - from), away)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn locate(&self, patient: Vec3) -> Option<Located> {
        /// Shadows closer together than this are at the same place, mm.
        const SAME: f64 = 1e-3;
        if !finite(patient) {
            return None;
        }
        let last = self.knots.len() - 2;
        let found: Vec<_> = self
            .path
            .closest(patient, Some(self.direction))
            .into_iter()
            .map(|at| {
                let f = self.path.frame(at);
                let to = sub(patient, f.point);
                (length(reject(to, self.direction)), at, f, to)
            })
            .collect();
        let least = found.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
        found
            .into_iter()
            .filter(|c| c.0 <= least + SAME)
            .min_by(|a, b| length(a.3).total_cmp(&length(b.3)))
            .map(|(_, at, f, to)| {
                let heading = self.heading(at.piece, f.tangent);
                let mut pixel = self.pixel_of(at, &f);
                pixel[0] += dot(to, self.direction) / self.sheet.pixel;
                let ahead = dot(to, heading);
                let beyond = (at.piece == 0 && f.arc <= 0.0 && ahead < 0.0)
                    || (at.piece == last && f.arc >= self.path.end() && ahead > 0.0);
                if beyond {
                    pixel[1] += ahead / self.sheet.pixel;
                }
                Located {
                    pixel,
                    depth_mm: dot(to, cross(heading, self.direction)),
                }
            })
    }

    fn measure(&self, a: [f64; 2], b: [f64; 2]) -> Option<Measurement> {
        let straight = self.straight_distance(a, b)?;
        let (on_a, on_b) = (self.arc_at(a)?, self.arc_at(b)?);
        Some(if on_a.1 <= SNAP && on_b.1 <= SNAP {
            Measurement::Centreline(self.path.length_between(on_a.0, on_b.0))
        } else if (a[1] - b[1]).abs() <= SNAP {
            Measurement::Projection(self.along_projection(a[0], b[0])?)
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
