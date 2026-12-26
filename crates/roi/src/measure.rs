use crate::{Point, Shape, axes};
use std::f64::consts::PI;
use viewer_dicom_core::{PixelSpacing, SpacingSource};
use viewer_types::{Frame, PlaneGeometry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthUnit {
    Millimetre,
    /// The image has no usable pixel spacing.
    Pixel,
}

/// Where a [`Spacing`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpacingOrigin {
    /// Image without calibration.
    None,
    /// Given as numbers, by the caller or the user.
    Given,
    /// Position of the image in the patient.
    Plane,
    /// [`Frame::pixel_spacing`], which does not say whether it was measured in the
    /// patient or at the detector.
    Frame,
    /// Pixel Spacing (0028,0030).
    PixelSpacing,
    /// Imager Pixel Spacing (0018,1164), measured at the detector.
    Detector,
    /// A region of (0018,6011).
    Ultrasound,
    /// Calibrated by hand, with a length that is known in the patient.
    ByHand,
    /// Calibrated by hand, and it is the size at the detector.
    ByHandAtDetector,
}

/// Pixel size used by the measurements. Results are in `unit` (areas in its square).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    /// Distance between columns (x).
    col: f64,
    /// Distance between rows (y).
    row: f64,
    unit: LengthUnit,
    origin: SpacingOrigin,
}

impl Spacing {
    /// For images without calibration: measures in pixels.
    pub const PIXELS: Spacing = Spacing {
        col: 1.0,
        row: 1.0,
        unit: LengthUnit::Pixel,
        origin: SpacingOrigin::None,
    };

    /// `None` unless both values are finite and positive.
    pub fn millimetres(col: f64, row: f64) -> Option<Self> {
        Self::from_origin(col, row, SpacingOrigin::Given)
    }

    pub(crate) fn from_origin(col: f64, row: f64, origin: SpacingOrigin) -> Option<Self> {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        (ok(col) && ok(row)).then_some(Spacing {
            col,
            row,
            unit: LengthUnit::Millimetre,
            origin,
        })
    }

    /// Spacing of the geometry, else [`Frame::pixel_spacing`], else
    /// [`Spacing::PIXELS`]. Check [`Spacing::unit`] before showing mm and
    /// [`Spacing::may_be_magnified`] before calling it a size in the patient. For an
    /// image with ultrasound regions use [`Spacing::of_us_regions`] instead.
    pub fn of_frame(frame: &Frame) -> Self {
        let plane = frame.geometry.as_ref().and_then(Self::of_plane);
        let other = || {
            let [col, row] = frame.pixel_spacing?;
            Self::from_origin(col, row, SpacingOrigin::Frame)
        };
        plane.or_else(other).unwrap_or(Self::PIXELS)
    }

    pub fn of_plane(g: &PlaneGeometry) -> Option<Self> {
        Self::from_origin(g.col_spacing, g.row_spacing, SpacingOrigin::Plane)
    }

    /// From the header of the file, which knows more than the frame: where the
    /// spacing was measured.
    pub fn of_header(spacing: &PixelSpacing) -> Option<Self> {
        let origin = match spacing.source {
            SpacingSource::PixelSpacing => SpacingOrigin::PixelSpacing,
            SpacingSource::ImagerPixelSpacing => SpacingOrigin::Detector,
        };
        Self::from_origin(spacing.column, spacing.row, origin)
    }

    /// Somebody has said how large a pixel is. Everything that is measured with it has to say
    /// so.
    pub fn by_hand(col: f64, row: f64, at_detector: bool) -> Option<Self> {
        let origin = if at_detector {
            SpacingOrigin::ByHandAtDetector
        } else {
            SpacingOrigin::ByHand
        };
        Self::from_origin(col, row, origin)
    }

    pub fn is_by_hand(&self) -> bool {
        matches!(
            self.origin,
            SpacingOrigin::ByHand | SpacingOrigin::ByHandAtDetector
        )
    }

    /// Size of a pixel in the unit of [`Self::unit`]: between columns, between rows.
    pub fn pixel(&self) -> [f64; 2] {
        [self.col, self.row]
    }

    pub fn origin(&self) -> SpacingOrigin {
        self.origin
    }

    /// `true` if the spacing was, or may have been, measured at the detector. Lengths
    /// in the patient are then smaller, by the unknown magnification of the X-ray
    /// beam. Say so beside the value.
    pub fn may_be_magnified(&self) -> bool {
        matches!(
            self.origin,
            SpacingOrigin::Frame | SpacingOrigin::Detector | SpacingOrigin::ByHandAtDetector
        )
    }

    pub fn unit(&self) -> LengthUnit {
        self.unit
    }

    fn vector(&self, [a, b]: [Point; 2]) -> (f64, f64) {
        ((b.x - a.x) * self.col, (b.y - a.y) * self.row)
    }

    pub(crate) fn distance(&self, segment: [Point; 2]) -> f64 {
        let (x, y) = self.vector(segment);
        x.hypot(y)
    }
}

/// "Calibrate Resolution": the pixel size with which `line` is `mm` long, between columns and
/// between rows. The ratio of both stays as in `before`. `None` for a line without a length or
/// a length that is none.
///
/// Horos divides by the length in pixels as if they were square, so there a line that is not
/// horizontal gets another length than the typed one when they are not. Here the line always
/// has it.
pub fn calibrated(line: [Point; 2], mm: f64, before: Spacing) -> Option<[f64; 2]> {
    let aspect = before.row / before.col;
    let (dx, dy) = (line[1].x - line[0].x, line[1].y - line[0].y);
    let pixels = dx.hypot(dy * aspect);
    let ok = |v: &f64| v.is_finite() && *v > 0.0;
    let col = Some(mm / pixels).filter(|v| ok(v) && ok(&mm) && pixels >= 1.0)?;
    Some([col, col * aspect]).filter(|s| s.iter().all(ok))
}

/// Length of a line or arrow, or along an open polygon (without the closing gap).
pub fn length(shape: &Shape, spacing: Spacing) -> Option<f64> {
    match shape {
        Shape::Length { .. } | Shape::Arrow { .. } | Shape::OpenPolygon(_) => Some(
            shape
                .segments()
                .into_iter()
                .map(|s| spacing.distance(s))
                .sum(),
        ),
        _ => None,
    }
}

/// Length in mm of an open polygon whose vertices lie on different slices.
/// `z_mm` is the slice position of each vertex. `None` if the counts differ or
/// `spacing` is not in mm.
///
/// Horos (`ROI.m`, "3D Length") shows this value 10 times too large when the 2D
/// length is below 1 cm: it holds mm but is scaled like the 2D length, in cm.
/// Here lengths are always mm and [`format_length_mm`] picks the unit from the
/// value it prints.
pub fn length_3d_mm(points: &[Point], z_mm: &[f64], spacing: Spacing) -> Option<f64> {
    if points.len() != z_mm.len() || spacing.unit != LengthUnit::Millimetre {
        return None;
    }
    let steps = points.windows(2).zip(z_mm.windows(2));
    Some(
        steps
            .map(|(p, z)| spacing.distance([p[0], p[1]]).hypot(z[1] - z[0]))
            .sum(),
    )
}

/// Below 0.1 mm in µm, below 1 cm in mm, else in cm (the units Horos chooses).
pub fn format_length_mm(mm: f64) -> String {
    match mm.abs() {
        v if v < 0.1 => format!("{:.1} \u{b5}m", mm * 1000.0),
        v if v < 10.0 => format!("{mm:.3} mm"),
        _ => format!("{:.3} cm", mm / 10.0),
    }
}

/// The lengths of a shape with several lines, each with what it is called: the two axes of
/// [`Shape::Axis`]; or the line, the two that stand on it, and how far apart these are along it.
/// Empty for others.
pub fn parts(shape: &Shape, spacing: Spacing) -> Vec<(&'static str, f64)> {
    let lines = match shape {
        Shape::Axis(points) => {
            let [first, second] = axes(points);
            vec![("Axis 1", first), ("Axis 2", second)]
        }
        Shape::Perpendicular { line, ends, .. } => {
            let feet = shape.feet().unwrap_or(*ends);
            vec![
                ("A", *line),
                ("B", [feet[0], ends[0]]),
                ("C", [feet[1], ends[1]]),
                ("B-C", feet),
            ]
        }
        _ => Vec::new(),
    };
    let long = |(name, line)| (name, spacing.distance(line));
    lines.into_iter().map(long).collect()
}

/// Angle in degrees: 0..=180 at the vertex, or for Cobb and for the
/// two axes the acute angle (0..=90) between the two lines whatever way they were drawn, as in
/// Horos. `None` for
/// other shapes and when a side has no length.
pub fn angle_degrees(shape: &Shape, spacing: Spacing) -> Option<f64> {
    let (u, v, acute) = match shape {
        Shape::Angle { a, vertex, b } => (
            spacing.vector([*vertex, *a]),
            spacing.vector([*vertex, *b]),
            false,
        ),
        Shape::Cobb { first, second } => (spacing.vector(*first), spacing.vector(*second), true),
        Shape::Axis(points) => {
            let [first, second] = axes(points);
            (spacing.vector(first), spacing.vector(second), true)
        }
        _ => return None,
    };
    if u.0.hypot(u.1) == 0.0 || v.0.hypot(v.1) == 0.0 {
        return None;
    }
    let (dot, cross) = (u.0 * v.0 + u.1 * v.1, u.0 * v.1 - u.1 * v.0);
    Some(
        cross
            .abs()
            .atan2(if acute { dot.abs() } else { dot })
            .to_degrees(),
    )
}

/// Geometric area; for a brush, the painted pixels. An open polygon is closed by a
/// straight segment, as in Horos. For outlines that cross themselves this is the
/// net signed area (as in Horos), which can be smaller than the filled pixels.
pub fn area(shape: &Shape, spacing: Spacing) -> Option<f64> {
    let pixels = match shape {
        Shape::Rect { a, b } => ((b.x - a.x) * (b.y - a.y)).abs(),
        Shape::Oval { rx, ry, .. } => PI * (rx * ry).abs(),
        Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => shoelace(p),
        Shape::Brush(m) => m.count() as f64,
        _ => return None,
    };
    Some(pixels * spacing.col * spacing.row)
}

/// Length of a closed outline. For a brush it follows the pixel edges, so it
/// overestimates smooth borders (a digital disc measures 8r, not 2 pi r).
pub fn perimeter(shape: &Shape, spacing: Spacing) -> Option<f64> {
    match shape {
        Shape::Rect { .. } | Shape::ClosedPolygon(_) | Shape::Pencil(_) => Some(
            shape
                .segments()
                .into_iter()
                .map(|s| spacing.distance(s))
                .sum(),
        ),
        Shape::Oval { rx, ry, .. } => Some(ellipse_perimeter(
            (rx * spacing.col).abs(),
            (ry * spacing.row).abs(),
        )),
        Shape::Brush(m) => {
            let (h, v) = m.border_edges();
            Some(h as f64 * spacing.col + v as f64 * spacing.row)
        }
        _ => None,
    }
}

fn shoelace(p: &[Point]) -> f64 {
    let Some(&o) = p.first() else { return 0.0 };
    // Relative to the first point, to keep precision far from the origin.
    let cross = |w: &[Point]| (w[0].x - o.x) * (w[1].y - o.y) - (w[1].x - o.x) * (w[0].y - o.y);
    p.windows(2).map(cross).sum::<f64>().abs() / 2.0
}

/// Exact, by the arithmetic-geometric mean.
fn ellipse_perimeter(rx: f64, ry: f64) -> f64 {
    if rx == 0.0 || ry == 0.0 {
        return 4.0 * (rx + ry);
    }
    let (mut a, mut b) = (rx.max(ry), rx.min(ry));
    let mut sum = a * a - (a * a - b * b) / 2.0;
    let mut weight = 1.0;
    for _ in 0..40 {
        let c = (a - b) / 2.0;
        if c <= a * 1e-16 {
            break;
        }
        sum -= weight * c * c;
        weight *= 2.0;
        (a, b) = ((a + b) / 2.0, (a * b).sqrt());
    }
    2.0 * PI * sum / a
}
