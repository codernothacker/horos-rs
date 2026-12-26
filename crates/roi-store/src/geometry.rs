//! Between the shapes of `viewer-roi` and the coordinates that DICOM knows.

use std::rc::Rc;

use sha2::{Digest, Sha256};
use viewer_roi::{Point, Roi, Shape, axes};

use crate::Code;
use crate::clip::clip;
use crate::codes;

/// DICOM has 0.5 where `viewer-roi` has 0, the centre of the first pixel.
const HALF: f64 = 0.5;
/// How far straight pieces may be from an ellipse, in pixels.
const ELLIPSE_TOLERANCE: f64 = 0.005;
/// Points of an ellipse that becomes a polygon.
pub(crate) const MAX_RING: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphicType {
    Point,
    Multipoint,
    Polyline,
    Circle,
    Ellipse,
}

impl GraphicType {
    pub fn term(self) -> &'static str {
        match self {
            GraphicType::Point => "POINT",
            GraphicType::Multipoint => "MULTIPOINT",
            GraphicType::Polyline => "POLYLINE",
            GraphicType::Circle => "CIRCLE",
            GraphicType::Ellipse => "ELLIPSE",
        }
    }

    pub fn parse(term: &str) -> Option<Self> {
        let all = [
            GraphicType::Point,
            GraphicType::Multipoint,
            GraphicType::Polyline,
            GraphicType::Circle,
            GraphicType::Ellipse,
        ];
        all.into_iter().find(|t| t.term() == term)
    }
}

/// One SCOORD content item. `points` are DICOM image coordinates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Graphic {
    pub kind: GraphicType,
    pub points: Vec<[f32; 2]>,
    /// Its concept name.
    pub purpose: Code,
}

/// The public coordinates of a shape other than a brush, and whether parts of it lie
/// outside the image. Points must be finite.
pub(crate) fn graphics(roi: &Roi, columns: u32, rows: u32) -> (Vec<Graphic>, bool) {
    let size = [f64::from(columns), f64::from(rows)];
    let mut clipped = false;
    let mut line = |points: &[Point], closed: bool, purpose: Code| {
        let ring = points.first().filter(|_| closed && points.len() > 1);
        let line: Vec<_> = points
            .iter()
            .chain(ring)
            .map(|p| [p.x + HALF, p.y + HALF])
            .collect();
        let cut = clip(&line, size);
        clipped |= cut.is_some();
        let line = cut.unwrap_or(line);
        Graphic {
            kind: match line.len() {
                1 => GraphicType::Point,
                _ => GraphicType::Polyline,
            },
            points: line.iter().map(|p| p.map(|v| v as f32)).collect(),
            purpose,
        }
    };
    let region = codes::IMAGE_REGION;
    let source = codes::SOURCE_OF_MEASUREMENT;
    let graphics = match roi.outline().as_ref() {
        Shape::Length { a, b } => vec![line(&[*a, *b], false, source)],
        Shape::Angle { a, vertex, b } => vec![line(&[*a, *vertex, *b], false, source)],
        Shape::Cobb { first, second } => {
            vec![
                line(first, false, codes::ARM),
                line(second, false, codes::ARM),
            ]
        }
        // The axes, and not the points that they were made of.
        Shape::Axis(p) => axes(p).map(|l| line(&l, false, source.clone())).to_vec(),
        Shape::Perpendicular { .. } => {
            let lines = roi.shape.segments().into_iter();
            lines.map(|l| line(&l, false, source.clone())).collect()
        }
        Shape::OpenPolygon(p) => vec![line(p, false, source)],
        // A vector goes from its first to its second point.
        Shape::Arrow { head, tail } => vec![line(&[*tail, *head], false, codes::VECTOR)],
        Shape::Rect { .. } => vec![line(&roi.shape.handles(), true, region)],
        Shape::ClosedPolygon(p) | Shape::Pencil(p) => vec![line(p, true, region)],
        Shape::Point(p) | Shape::Text { at: p, .. } => vec![line(&[*p], false, region)],
        Shape::Oval { center, rx, ry } => {
            let (rx, ry) = (rx.abs(), ry.abs());
            let x = [(rx, 0.0), (-rx, 0.0)];
            let y = [(0.0, ry), (0.0, -ry)];
            // The major axis comes first.
            let [major, minor] = if rx >= ry { [x, y] } else { [y, x] };
            let axes: Vec<[f64; 2]> = [major, minor]
                .concat()
                .iter()
                .map(|(dx, dy)| [center.x + HALF + dx, center.y + HALF + dy])
                .collect();
            if clip(&axes, size).is_some() {
                let ring = ellipse_ring(*center, [rx, 0.0], [0.0, ry]);
                vec![line(&ring, true, region)]
            } else {
                vec![Graphic {
                    kind: GraphicType::Ellipse,
                    points: axes.iter().map(|p| p.map(|v| v as f32)).collect(),
                    purpose: region,
                }]
            }
        }
        // Only where it lies.
        Shape::Layer(layer) => vec![line(&layer.corners, true, region)],
        Shape::Brush(_) => Vec::new(),
    };
    (graphics, clipped)
}

/// Points on an ellipse given by its two half axes.
fn ellipse_ring(center: Point, u: [f64; 2], v: [f64; 2]) -> Vec<Point> {
    let r = u[0].hypot(u[1]).max(v[0].hypot(v[1]));
    let n = std::f64::consts::PI / (2.0 * ELLIPSE_TOLERANCE / r).sqrt();
    let n = n.ceil().clamp(16.0, MAX_RING as f64) as u32;
    (0..n)
        .map(|i| {
            let (s, c) = (std::f64::consts::TAU * f64::from(i) / f64::from(n)).sin_cos();
            Point::new(
                center.x + c * u[0] + s * v[0],
                center.y + c * u[1] + s * v[1],
            )
        })
        .collect()
}

/// Identifies public coordinates, bit by bit.
pub(crate) fn digest<'a>(graphics: impl IntoIterator<Item = &'a Graphic>) -> String {
    let mut hash = Sha256::new();
    for g in graphics {
        hash.update(g.kind.term());
        hash.update((g.points.len() as u64).to_le_bytes());
        for v in g.points.iter().flatten() {
            hash.update(v.to_le_bytes());
        }
    }
    hex(hash)
}

/// Of all that belongs to one ROI. The same coordinates count once, as when they are read: two
/// lines can end up the same at the border of the image.
pub(crate) fn digest_of_group(graphics: &[Graphic]) -> String {
    let mut seen = std::collections::HashSet::new();
    digest(graphics.iter().filter(|g| seen.insert(digest([*g]))))
}

/// The same for a frame of a segmentation: `pixels` has 0 or 1 for each pixel.
pub(crate) fn mask_digest(pixels: &[u8], columns: u32, rows: u32) -> String {
    let mut hash = Sha256::new();
    hash.update("SEGMENT");
    hash.update(columns.to_le_bytes());
    hash.update(rows.to_le_bytes());
    hash.update(pixels);
    hex(hash)
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A graphic from a file, with the concept name of the measurement it belongs to.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    pub graphic: Graphic,
    pub measurement: Option<Rc<Code>>,
}

fn point([x, y]: [f32; 2]) -> Point {
    Point::new(f64::from(x) - HALF, f64::from(y) - HALF)
}

/// Whether two graphics together are the lines of a Cobb angle.
pub(crate) fn are_arms(first: &Found, second: &Found) -> bool {
    let arm = |f: &Found| {
        let named = f.graphic.purpose.is(&codes::ARM)
            || f.measurement
                .as_ref()
                .is_some_and(|m| m.is(&codes::COBB_ANGLE) || m.is(&codes::ANGLE));
        named && f.graphic.kind == GraphicType::Polyline && f.graphic.points.len() == 2
    };
    arm(first) && arm(second)
}

pub(crate) fn cobb(first: &Graphic, second: &Graphic) -> Option<Shape> {
    let line = |g: &Graphic| <[_; 2]>::try_from(g.points.as_slice()).ok();
    Some(Shape::Cobb {
        first: line(first)?.map(point),
        second: line(second)?.map(point),
    })
}

/// The shapes of one graphic. More than one only for MULTIPOINT; none if the number of
/// points does not fit the type or a coordinate is not a number.
pub(crate) fn shapes(found: &Found) -> Vec<Shape> {
    let Graphic {
        kind,
        points,
        purpose,
    } = &found.graphic;
    if !points.iter().flatten().all(|v| v.is_finite()) {
        return Vec::new();
    }
    let measures = |code: &Code| found.measurement.as_ref().is_some_and(|m| m.is(code));
    let p: Vec<Point> = points.iter().map(|&p| point(p)).collect();
    let one = match (kind, p.as_slice()) {
        (GraphicType::Point, &[p]) if measures(&codes::PATH_LENGTH) => Shape::OpenPolygon(vec![p]),
        (GraphicType::Point, &[p]) => Shape::Point(p),
        (GraphicType::Multipoint, all) => return all.iter().map(|&p| Shape::Point(p)).collect(),
        (GraphicType::Circle, &[center, on]) => {
            let r = (on.x - center.x).hypot(on.y - center.y);
            Shape::Oval {
                center,
                rx: r,
                ry: r,
            }
        }
        (GraphicType::Ellipse, &[a, b, c, d]) => ellipse([a, b], [c, d]),
        (GraphicType::Polyline, &[tail, head]) if purpose.is(&codes::VECTOR) => {
            Shape::Arrow { head, tail }
        }
        (GraphicType::Polyline, [_, _, ..]) if measures(&codes::PATH_LENGTH) => {
            Shape::OpenPolygon(p)
        }
        (GraphicType::Polyline, [ring @ .., _])
            if ring.len() > 1 && points[0] == points[p.len() - 1] =>
        {
            Shape::ClosedPolygon(ring.to_vec())
        }
        (GraphicType::Polyline, &[a, b]) => Shape::Length { a, b },
        (GraphicType::Polyline, &[a, vertex, b])
            if measures(&codes::ANGLE) || measures(&codes::COBB_ANGLE) =>
        {
            Shape::Angle { a, vertex, b }
        }
        (GraphicType::Polyline, [_, _, ..]) => Shape::OpenPolygon(p),
        _ => return Vec::new(),
    };
    vec![one]
}

fn ellipse(major: [Point; 2], minor: [Point; 2]) -> Shape {
    let half = |[a, b]: [Point; 2]| [(b.x - a.x) / 2.0, (b.y - a.y) / 2.0];
    let (u, v) = (half(major), half(minor));
    let center = Point::new(
        (major[0].x + major[1].x) / 2.0,
        (major[0].y + major[1].y) / 2.0,
    );
    // 32-bit coordinates are not exact, so an axis can seem to lean by a trace.
    const LEAN: f64 = 1e-3;
    let along = |a: f64, b: f64| a.abs() <= LEAN && b.abs() <= LEAN;
    if along(u[1], v[0]) {
        let (rx, ry) = (u[0].abs(), v[1].abs());
        Shape::Oval { center, rx, ry }
    } else if along(u[0], v[1]) {
        let (rx, ry) = (v[0].abs(), u[1].abs());
        Shape::Oval { center, rx, ry }
    } else {
        // `viewer-roi` has no rotated oval.
        Shape::ClosedPolygon(ellipse_ring(center, u, v))
    }
}
