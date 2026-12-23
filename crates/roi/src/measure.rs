use crate::{Point, Shape, fill};
use std::f64::consts::PI;
use viewer_types::{Frame, Pixels, PlaneGeometry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthUnit {
    Millimetre,
    /// The image has no usable pixel spacing.
    Pixel,
}

/// Pixel size used by the measurements. Results are in `unit` (areas in its square).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    /// Distance between columns (x).
    col: f64,
    /// Distance between rows (y).
    row: f64,
    unit: LengthUnit,
}

impl Spacing {
    /// For images without calibration: measures in pixels.
    pub const PIXELS: Spacing = Spacing {
        col: 1.0,
        row: 1.0,
        unit: LengthUnit::Pixel,
    };

    /// `None` unless both values are finite and positive.
    pub fn millimetres(col: f64, row: f64) -> Option<Self> {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        (ok(col) && ok(row)).then_some(Spacing {
            col,
            row,
            unit: LengthUnit::Millimetre,
        })
    }

    /// Falls back to [`Spacing::PIXELS`]; check [`Spacing::unit`] before showing mm.
    pub fn of_frame(frame: &Frame) -> Self {
        frame
            .geometry
            .as_ref()
            .and_then(Self::of_plane)
            .unwrap_or(Self::PIXELS)
    }

    pub fn of_plane(g: &PlaneGeometry) -> Option<Self> {
        Self::millimetres(g.col_spacing, g.row_spacing)
    }

    pub fn unit(&self) -> LengthUnit {
        self.unit
    }

    fn vector(&self, [a, b]: [Point; 2]) -> (f64, f64) {
        ((b.x - a.x) * self.col, (b.y - a.y) * self.row)
    }

    fn distance(&self, segment: [Point; 2]) -> f64 {
        let (x, y) = self.vector(segment);
        x.hypot(y)
    }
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

/// Angle in degrees: 0..=180 at the vertex, or for Cobb the acute angle (0..=90)
/// between the two lines whatever way they were drawn, as in Horos. `None` for
/// other shapes and when a side has no length.
pub fn angle_degrees(shape: &Shape, spacing: Spacing) -> Option<f64> {
    let (u, v, acute) = match shape {
        Shape::Angle { a, vertex, b } => (
            spacing.vector([*vertex, *a]),
            spacing.vector([*vertex, *b]),
            false,
        ),
        Shape::Cobb { first, second } => (spacing.vector(*first), spacing.vector(*second), true),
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

/// Statistics of the pixels inside an ROI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    /// Pixels used. Pixels with a NaN or infinite value are not used.
    pub count: usize,
    pub mean: f64,
    /// Sample standard deviation (divisor `count - 1`, as Horos). `None` for one pixel.
    pub sd: Option<f64>,
    pub min: f64,
    pub max: f64,
    pub sum: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatsError {
    /// Length, angle, Cobb, arrow and text have no pixels.
    NoArea,
    /// No usable pixel: outside the frame, or smaller than a pixel.
    NoPixels,
    /// The pixel buffer does not match the frame size.
    BadFrame,
}

impl std::fmt::Display for StatsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            StatsError::NoArea => "this kind of ROI has no area",
            StatsError::NoPixels => "no pixel centre lies inside the ROI",
            StatsError::BadFrame => "pixel buffer does not match the frame size",
        })
    }
}

impl std::error::Error for StatsError {}

/// Statistics over the pixels chosen by the crate's inclusion rule. For colour
/// frames the value of a pixel is the mean of R, G and B.
pub fn statistics(shape: &Shape, frame: &Frame) -> Result<Stats, StatsError> {
    let len = (frame.width as usize).checked_mul(frame.height as usize);
    let have = match &frame.pixels {
        Pixels::Gray(p) => Some(p.len()),
        Pixels::Rgba8(p) => (p.len() % 4 == 0).then_some(p.len() / 4),
    };
    if len.is_none() || len != have {
        return Err(StatsError::BadFrame);
    }
    let value = |i: usize| match &frame.pixels {
        Pixels::Gray(p) => f64::from(p[i]),
        Pixels::Rgba8(p) => {
            p[4 * i..4 * i + 3]
                .iter()
                .map(|&v| f64::from(v))
                .sum::<f64>()
                / 3.0
        }
    };

    // Welford's method: stable, and one pass.
    let (mut count, mut mean, mut m2, mut sum) = (0usize, 0.0, 0.0, 0.0);
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    let has_area = fill::for_each_run(shape, frame.width, frame.height, |row, cols| {
        let start = row as usize * frame.width as usize;
        for v in cols
            .map(|c| value(start + c as usize))
            .filter(|v| v.is_finite())
        {
            count += 1;
            let d = v - mean;
            mean += d / count as f64;
            m2 += d * (v - mean);
            sum += v;
            min = min.min(v);
            max = max.max(v);
        }
    });
    match (has_area, count) {
        (false, _) => Err(StatsError::NoArea),
        (true, 0) => Err(StatsError::NoPixels),
        _ => {
            let sd = (count > 1).then(|| (m2 / (count - 1) as f64).sqrt());
            Ok(Stats {
                count,
                mean,
                sd,
                min,
                max,
                sum,
            })
        }
    }
}
