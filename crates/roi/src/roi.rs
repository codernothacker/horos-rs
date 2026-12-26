use crate::spline::{Curve, curve};
use crate::{
    Channel, Histogram, HistogramSpec, Hit, HitParams, LengthUnit, Mask, Point, Profile, Shape,
    Spacing, Stats, StatsError, UsSpacingError,
};
use crate::{measure, profile, shape, stats};
use std::borrow::Cow;
use viewer_dicom_core::UsRegion;
use viewer_types::Frame;

/// A shape with the properties the user can set.
///
/// `shape` holds the control points. Draw and measure with the methods of `Roi`, or
/// with [`Roi::outline`], not with `shape` itself: they all use the same outline,
/// which is smooth for polygons and pencil unless `smooth` is `Some(false)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Roi {
    pub shape: Shape,
    /// Smooth curve through the points of a polygon or pencil. Other kinds ignore it.
    /// `None`: the source does not say, see [`Roi::smoothing_unknown`].
    pub smooth: Option<bool>,
    pub name: String,
    pub comments: String,
    /// RGB, 0..=1.
    pub color: [f32; 3],
    pub opacity: f32,
    pub thickness: f32,
    pub locked: bool,
    pub selectable: bool,
    /// ROIs of one image with the same number are selected, moved and deleted together.
    pub group: Option<u64>,
}

impl Roi {
    /// Smooth, as new ROIs are in Horos.
    pub fn new(shape: Shape) -> Self {
        Roi {
            shape,
            smooth: Some(true),
            name: String::new(),
            comments: String::new(),
            color: [0.0, 1.0, 0.0],
            opacity: 1.0,
            thickness: 2.0,
            locked: false,
            selectable: true,
            group: None,
        }
    }

    /// The source did not say whether this outline is smooth, and it matters. It is
    /// then taken as smooth, the default setting of Horos; the program that saved it
    /// may have shown other values. Tell the user.
    pub fn smoothing_unknown(&self) -> bool {
        self.smooth.is_none() && self.control_points().is_some_and(|(p, _)| p.len() > 2)
    }

    /// What is drawn and measured. The points of a smooth outline lie within
    /// [`crate::CURVE_TOLERANCE`] of the curve. Same kind as `shape`, but its points
    /// are not the handles.
    pub fn outline(&self) -> Cow<'_, Shape> {
        let Some(Curve { points, .. }) = self.curve() else {
            return Cow::Borrowed(&self.shape);
        };
        Cow::Owned(match self.shape {
            Shape::OpenPolygon(_) => Shape::OpenPolygon(points),
            Shape::Pencil(_) => Shape::Pencil(points),
            _ => Shape::ClosedPolygon(points),
        })
    }

    /// With further control points on the outline of a polygon or pencil, where it is within
    /// `reach` of `center`: there no two neighbours are further apart than `step`. All in columns,
    /// and a row is as high as `row` columns. The outline stays where it was, but for a smooth one
    /// by far less than a pixel. A straight line between two points becomes an open polygon when it
    /// gets more. `None` when there is nothing to add, or there would be more than `most` points.
    pub fn refined(
        &self,
        center: Point,
        reach: f64,
        step: f64,
        row: f64,
        most: usize,
    ) -> Option<Roi> {
        let points = match &self.shape {
            Shape::Length { a, b } => vec![*a, *b],
            _ => self.control_points()?.0.to_vec(),
        };
        let outline = self.outline();
        let from = self.curve().map(|c| c.from);
        let distance = |a: Point, b: Point| (b.x - a.x).hypot((b.y - a.y) * row);
        // The pieces of the outline between two control points, one after the other.
        let segments = outline.segments();
        let of = |i: usize| from.as_ref().and_then(|f| f.get(i)).copied().unwrap_or(i);
        let mut out = Vec::new();
        let mut start = 0;
        for (i, point) in points.iter().enumerate() {
            out.push(*point);
            let count = segments[start..]
                .iter()
                .enumerate()
                .take_while(|(k, _)| of(start + k) == i)
                .count();
            let pieces = &segments[start..start + count];
            start += count;
            let length: f64 = pieces.iter().map(|[a, b]| distance(*a, *b)).sum();
            let near = |[a, b]: &[Point; 2]| {
                let (ax, ay) = (a.x - center.x, (a.y - center.y) * row);
                let (dx, dy) = (b.x - a.x, (b.y - a.y) * row);
                let t = -(ax * dx + ay * dy) / (dx * dx + dy * dy);
                let t = if t.is_finite() {
                    t.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (ax + t * dx).hypot(ay + t * dy) <= reach
            };
            let parts = (length / step).ceil();
            if !(parts > 1.0 && pieces.iter().any(near)) {
                continue;
            }
            if parts > (most.saturating_sub(out.len())) as f64 {
                return None;
            }
            let part = length / parts;
            let (mut next, mut before) = (part, 0.0);
            for &[a, b] in pieces {
                let d = distance(a, b);
                while next <= before + d && next < length - part / 2.0 {
                    let t = (next - before) / d;
                    out.push(Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t));
                    next += part;
                }
                before += d;
            }
        }
        if out.len() == points.len() || out.len() > most {
            return None;
        }
        let shape = match &self.shape {
            Shape::ClosedPolygon(_) => Shape::ClosedPolygon(out),
            Shape::Pencil(_) => Shape::Pencil(out),
            _ => Shape::OpenPolygon(out),
        };
        Some(Roi {
            shape,
            // It was one.
            smooth: match self.shape {
                Shape::Length { .. } => Some(false),
                _ => self.smooth,
            },
            ..self.clone()
        })
    }

    /// See [`Shape::contains`].
    pub fn contains(&self, p: Point) -> bool {
        self.outline().contains(p)
    }

    /// See [`crate::area`].
    pub fn area(&self, spacing: Spacing) -> Option<f64> {
        measure::area(&self.outline(), spacing)
    }

    /// See [`crate::length`].
    pub fn length(&self, spacing: Spacing) -> Option<f64> {
        measure::length(&self.outline(), spacing)
    }

    /// See [`crate::perimeter`].
    pub fn perimeter(&self, spacing: Spacing) -> Option<f64> {
        measure::perimeter(&self.outline(), spacing)
    }

    /// Length in mm of an open polygon whose control points lie on different slices.
    /// `z_mm` is the slice position of each control point; between two of them it
    /// changes evenly with the length along the curve. `None` for other kinds, if the counts differ,
    /// or if `spacing` is not in mm. Horos joins the control points by straight lines
    /// here, so its 3D length of a curve can be shorter than its 2D length.
    pub fn length_3d_mm(&self, z_mm: &[f64], spacing: Spacing) -> Option<f64> {
        let Shape::OpenPolygon(points) = &self.shape else {
            return None;
        };
        if points.len() != z_mm.len() || spacing.unit() != LengthUnit::Millimetre {
            return None;
        }
        let Some(curve) = self.curve() else {
            return measure::length_3d_mm(points, z_mm, spacing);
        };
        // Even slope: each part unrolls to a straight line.
        let mut parts = vec![0.0; points.len()];
        for (w, &i) in curve.points.windows(2).zip(&curve.from) {
            parts[i] += spacing.distance([w[0], w[1]]);
        }
        let rises = z_mm.windows(2).map(|z| z[1] - z[0]);
        Some(parts.iter().zip(rises).map(|(l, z)| l.hypot(z)).sum())
    }

    /// See [`Mask::from_shape`].
    pub fn mask(&self, width: u32, height: u32) -> Option<Mask> {
        Mask::from_shape(&self.outline(), width, height)
    }

    /// See [`crate::statistics`].
    pub fn statistics(&self, frame: &Frame, channel: Channel) -> Result<Stats, StatsError> {
        stats::statistics(&self.outline(), frame, channel)
    }

    /// See [`crate::histogram`].
    pub fn histogram(
        &self,
        frame: &Frame,
        channel: Channel,
        spec: HistogramSpec,
    ) -> Result<Histogram, StatsError> {
        stats::histogram(&self.outline(), frame, channel, spec)
    }

    /// See [`crate::profile`].
    pub fn profile(
        &self,
        frame: &Frame,
        channel: Channel,
        spacing: Spacing,
    ) -> Result<Profile, StatsError> {
        profile::profile(&self.outline(), frame, channel, spacing)
    }

    /// See [`Spacing::of_us_regions`].
    pub fn us_spacing(&self, regions: &[UsRegion]) -> Result<Spacing, UsSpacingError> {
        Spacing::of_us_regions(&self.outline(), regions)
    }

    /// As [`crate::hit_test`] on the outline. [`Hit::Handle`] is a control point, and
    /// [`Hit::Edge`] the control point where that part of the outline starts, as
    /// [`Shape::with_point_inserted`] needs it.
    pub fn hit_test(&self, p: Point, params: HitParams) -> Option<Hit> {
        let Some(curve) = self.curve() else {
            return shape::hit_test(&self.shape, p, params);
        };
        if let Some(i) = shape::nearest_handle(&self.shape, p, params) {
            return Some(Hit::Handle(i));
        }
        let outline = self.outline();
        shape::nearest_edge(&outline, p, params)
            .and_then(|i| curve.from.get(i))
            .map(|&i| Hit::Edge(i))
            .or_else(|| outline.contains(p).then_some(Hit::Inside))
    }

    /// Whether a line that is drawn is in reach. Corners of the box around an oval lie on none.
    pub fn is_on_outline(&self, p: Point, params: HitParams) -> bool {
        shape::nearest_edge(&self.outline(), p, params).is_some()
    }

    fn control_points(&self) -> Option<(&[Point], bool)> {
        match &self.shape {
            Shape::ClosedPolygon(p) | Shape::Pencil(p) => Some((p, true)),
            Shape::OpenPolygon(p) => Some((p, false)),
            _ => None,
        }
    }

    fn curve(&self) -> Option<Curve> {
        let (points, closed) = self
            .control_points()
            .filter(|_| self.smooth != Some(false))?;
        curve(points, closed)
    }
}
