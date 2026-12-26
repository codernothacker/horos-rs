//! The outlines of measurements in the planes: rectangles, ovals, polygons and the like. Their
//! size is that in the patient, and their values are read from the volume between its voxels.

use std::sync::Arc;
use viewer_library::{SpaceMeasure, SpaceShape};
use viewer_mpr::Sample;
use viewer_roi::{Channel, Point, Shape, Spacing, Stats, area, length, perimeter, statistics};
use viewer_types::{Frame, Pixels, Vec3, VoiFunction, cross, dot};

/// Values that are read inside one outline, at most.
const MOST: f64 = 65536.0;
/// Pieces of the outline of an oval.
const PIECES: usize = 72;

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn along(at: Vec3, way: Vec3, by: f64) -> Vec3 {
    std::array::from_fn(|i| at[i] + way[i] * by)
}

fn unit(a: Vec3) -> Option<Vec3> {
    let l = dot(a, a).sqrt();
    (l > 1e-9).then(|| a.map(|v| v / l))
}

/// The plane that points lie in, with two directions perpendicular to each other.
#[derive(Clone, Copy, Debug)]
struct Flat {
    origin: Vec3,
    u: Vec3,
    v: Vec3,
}

impl Flat {
    /// `None` for points on one line. The sides of a rectangle are the directions.
    fn of(points: &[Vec3], sides: bool) -> Option<Self> {
        let origin = *points.first()?;
        let far = |d: &dyn Fn(Vec3) -> f64| {
            let all = points.iter().map(|p| sub(*p, origin));
            all.max_by(|a, b| d(*a).total_cmp(&d(*b)))
        };
        let first = match sides {
            true => sub(*points.get(1)?, origin),
            false => far(&|p| dot(p, p))?,
        };
        let u = unit(first)?;
        let beside = |p: Vec3| along(p, u, -dot(p, u));
        let v = unit(beside(far(&|p| dot(beside(p), beside(p)))?))?;
        Some(Self { origin, u, v })
    }

    fn to(&self, p: Vec3) -> [f64; 2] {
        let p = sub(p, self.origin);
        [dot(p, self.u), dot(p, self.v)]
    }

    fn back(&self, [x, y]: [f64; 2]) -> Vec3 {
        along(along(self.origin, self.u, x), self.v, y)
    }
}

/// Two directions in the plane through all points, as long as they are not on one line.
pub fn directions(points: &[Vec3]) -> Option<[Vec3; 2]> {
    Flat::of(points, false).map(|f| [f.u, f.v])
}

/// Of the same plane.
pub fn normal(points: &[Vec3]) -> Option<Vec3> {
    directions(points).map(|[u, v]| cross(u, v))
}

fn has_sides(shape: SpaceShape) -> bool {
    matches!(shape, SpaceShape::Rectangle | SpaceShape::Oval)
}

/// With an area, and values in it.
pub fn is_area(shape: SpaceShape) -> bool {
    use SpaceShape as S;
    has_sides(shape) || matches!(shape, S::ClosedPolygon | S::Pencil)
}

/// As the same thing on an image with pixels of `side` mm.
fn on_image(shape: SpaceShape, points: &[Vec3], flat: &Flat, side: f64) -> Option<Shape> {
    let to = |p: &Vec3| {
        let [x, y] = flat.to(*p).map(|v| v / side);
        Point::new(x, y)
    };
    let all = || points.iter().map(to).collect();
    Some(match (shape, points) {
        (SpaceShape::Rectangle, [a, _, b, _]) => Shape::Rect { a: to(a), b: to(b) },
        (SpaceShape::Oval, [a, _, b, _]) => {
            let (a, b) = (to(a), to(b));
            Shape::Oval {
                center: Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0),
                rx: (a.x - b.x).abs() / 2.0,
                ry: (a.y - b.y).abs() / 2.0,
            }
        }
        (SpaceShape::ClosedPolygon, _) => Shape::ClosedPolygon(all()),
        (SpaceShape::Pencil, _) => Shape::Pencil(all()),
        _ => return None,
    })
}

/// mm, or square mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Length(f64),
    Area { area: f64, around: f64 },
}

/// In the patient. `None` for what has no size.
pub fn size(shape: SpaceShape, points: &[Vec3]) -> Option<Size> {
    let mm = Spacing::millimetres(1.0, 1.0)?;
    if shape == SpaceShape::OpenPolygon {
        let pieces = points.windows(2).map(|w| {
            let by = sub(w[1], w[0]);
            dot(by, by).sqrt()
        });
        return Some(Size::Length(pieces.sum()));
    }
    let flat = Flat::of(points, has_sides(shape))?;
    let shape = on_image(shape, points, &flat, 1.0)?;
    Some(Size::Area {
        area: area(&shape, mm)?,
        around: perimeter(&shape, mm).or_else(|| length(&shape, mm))?,
    })
}

/// The values inside an outline.
#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    pub stats: Stats,
    /// One place of the volume that was read.
    pub one: Sample,
    /// mm between two places.
    pub side: f64,
    /// Places inside the outline that are not in the images.
    pub outside: usize,
}

/// Reads the volume in the plane of the outline every `side` mm, or less often when that would
/// be too many places. `None` when nothing of it is in the images.
pub fn values(
    m: &SpaceMeasure,
    side: f64,
    sample: impl Fn(Vec3) -> Option<Sample>,
) -> Option<Values> {
    let shape = m.shape.filter(|s| is_area(*s))?;
    let flat = Flat::of(&m.points, has_sides(shape))?;
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for p in m.points.iter().map(|p| flat.to(*p)) {
        for i in 0..2 {
            (low[i], high[i]) = (low[i].min(p[i]), high[i].max(p[i]));
        }
    }
    let wide = [high[0] - low[0], high[1] - low[1]];
    let side = side.max((wide[0] * wide[1] / MOST).sqrt());
    // Of an outline that is very narrow, too.
    let side = side.max(wide[0].max(wide[1]) / MOST);
    if !(side.is_finite() && side > 0.0) {
        return None;
    }
    // Half a step from the edges, so that all of the values count for the same area.
    let count = wide.map(|w| (w / side).round().max(1.0));
    let start: [f64; 2] =
        std::array::from_fn(|i| (low[i] + high[i] - (count[i] - 1.0) * side) / 2.0);
    let flat = Flat {
        origin: flat.back(start),
        ..flat
    };
    let on = on_image(shape, &m.points, &flat, side)?;
    let [width, height] = count.map(|n| n as u32);
    let mut one = None;
    let mut read = Vec::with_capacity(width as usize * height as usize);
    for y in 0..height {
        for x in 0..width {
            let at = [f64::from(x), f64::from(y)];
            let found = sample(flat.back(at.map(|v| v * side)));
            read.push(found.as_ref().map_or(f32::NAN, |s| s.value as f32));
            one = one.or(found);
        }
    }
    let all = vec![0.0; read.len()];
    let frame = |pixels: Vec<f32>| Frame {
        width,
        height,
        pixels: Pixels::Gray(Arc::from(pixels)),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::default(),
        voi_lut: None,
    };
    let of = |pixels| statistics(&on, &frame(pixels), Channel::Value).ok();
    let (inside, stats) = (of(all)?, of(read)?);
    Some(Values {
        stats,
        one: one?,
        side,
        outside: inside.count - stats.count,
    })
}

/// The line through the points, as it is drawn.
pub fn line(m: &SpaceMeasure) -> Vec<Vec3> {
    let mut line = m.points.clone();
    match (m.shape, &m.points[..]) {
        (Some(SpaceShape::Oval), &[a, b, c, d]) => {
            let middle: Vec3 = std::array::from_fn(|i| (a[i] + c[i]) / 2.0);
            let [u, v] = [sub(b, a), sub(d, a)];
            let turn = std::f64::consts::TAU / PIECES as f64;
            let at = |i: usize| {
                let (sin, cos) = (i as f64 * turn).sin_cos();
                along(along(middle, u, cos / 2.0), v, sin / 2.0)
            };
            return (0..=PIECES).map(at).collect();
        }
        (Some(shape), &[first, ..]) if is_area(shape) => line.push(first),
        _ => {}
    }
    line
}

/// The points with one of them somewhere else. A rectangle stays one, and so does an oval: the
/// corner on the other side stays where it is.
pub fn with_point_at(m: &SpaceMeasure, which: usize, to: Vec3) -> Option<Vec<Vec3>> {
    let mut points = m.points.clone();
    *points.get_mut(which)? = to;
    if !m.shape.is_some_and(has_sides) {
        return Some(points);
    }
    let flat = Flat::of(&m.points, true)?;
    let stays = m.points[(which + 2) % 4];
    let ([x, y], [left, top]) = (flat.to(to), flat.to(stays));
    // Not a line, which has no sides any more.
    let apart = |v: f64, from: f64| match v - from {
        d if d.abs() >= 0.01 => v,
        d => from + 0.01f64.copysign(d),
    };
    let (x, y) = (apart(x, left), apart(y, top));
    let next = |p: Vec3| {
        let [a, b] = flat.to(p);
        // It shared one side with the corner that moves, and the other one with that which stays.
        match (a - left).abs() < (b - top).abs() {
            true => flat.back([left, y]),
            false => flat.back([x, top]),
        }
    };
    for i in [(which + 1) % 4, (which + 3) % 4] {
        points[i] = next(m.points[i]);
    }
    points[which] = flat.back([x, y]);
    Some(points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn plane() -> Flat {
        let u = unit([2.0, 1.0, -1.0]).unwrap();
        let v = unit(cross(u, [0.0, 0.3, 1.0])).unwrap();
        Flat {
            origin: [10.0, -20.0, 30.0],
            u,
            v,
        }
    }

    /// Points that are given in an oblique plane, in mm.
    fn made(shape: SpaceShape, points: &[[f64; 2]]) -> SpaceMeasure {
        SpaceMeasure {
            uid: String::new(),
            space: String::new(),
            points: points.iter().map(|p| plane().back(*p)).collect(),
            slab: 0.0,
            phase: None,
            name: String::new(),
            sight: None,
            shape: Some(shape),
        }
    }

    /// `100 + 3 x - 2 y`, which has these values in the plane.
    fn ramp(p: Vec3) -> Option<Sample> {
        let [x, y] = plane().to(p);
        Some(Sample {
            value: 100.0 + 3.0 * x - 2.0 * y,
            unit: Default::default(),
            suv: None,
            interpolated: false,
        })
    }

    fn corners([x, y]: [f64; 2], [w, h]: [f64; 2]) -> [[f64; 2]; 4] {
        [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
    }

    fn area_of(m: &SpaceMeasure) -> [f64; 2] {
        match size(m.shape.unwrap(), &m.points) {
            Some(Size::Area { area, around }) => [area, around],
            other => panic!("{other:?}"),
        }
    }

    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() <= by, "{a} {b}");
    }

    #[test]
    fn sizes_are_those_of_the_formulas_on_an_oblique_plane() {
        let rectangle = made(SpaceShape::Rectangle, &corners([-3.0, 4.0], [40.0, 25.0]));
        let [area, around] = area_of(&rectangle);
        near(area, 1000.0, 1e-9);
        near(around, 130.0, 1e-9);
        let oval = made(SpaceShape::Oval, &corners([1.0, 2.0], [30.0, 30.0]));
        let [area, around] = area_of(&oval);
        near(area, PI * 225.0, 1e-9);
        near(around, PI * 30.0, 1e-3);
        for kind in [SpaceShape::ClosedPolygon, SpaceShape::Pencil] {
            let triangle = made(kind, &[[0.0, 0.0], [30.0, 0.0], [0.0, 40.0]]);
            let [area, around] = area_of(&triangle);
            near(area, 600.0, 1e-9);
            near(around, 120.0, 1e-9);
        }
        let open = made(
            SpaceShape::OpenPolygon,
            &[[0.0, 0.0], [3.0, 4.0], [3.0, 16.0]],
        );
        let Some(Size::Length(mm)) = size(SpaceShape::OpenPolygon, &open.points) else {
            panic!("a line has a length");
        };
        near(mm, 17.0, 1e-9);
        let arrow = made(SpaceShape::Arrow, &[[0.0, 0.0], [3.0, 4.0]]);
        assert_eq!(size(SpaceShape::Arrow, &arrow.points), None);
    }

    /// The mean of a ramp is its value in the middle, and its deviation follows from the shape.
    #[test]
    fn values_are_those_of_a_ramp() {
        let slope = 3f64.hypot(2.0);
        let rectangle = made(SpaceShape::Rectangle, &corners([-10.0, 5.0], [40.0, 24.0]));
        let found = values(&rectangle, 0.5, ramp).unwrap();
        assert_eq!((found.stats.count, found.outside), (80 * 48, 0));
        near(found.stats.mean, 100.0 + 3.0 * 10.0 - 2.0 * 17.0, 1e-3);
        let sd = ((3.0f64 * 40.0).powi(2) / 12.0 + (2.0f64 * 24.0).powi(2) / 12.0).sqrt();
        near(found.stats.sd.unwrap(), sd, 0.02);
        let oval = made(SpaceShape::Oval, &corners([0.0, 0.0], [20.0, 20.0]));
        let found = values(&oval, 0.25, ramp).unwrap();
        near(found.stats.mean, 100.0 + 30.0 - 20.0, 1e-3);
        near(found.stats.sd.unwrap(), slope * 10.0 / 2.0, 0.05);
        near(found.stats.max, 110.0 + slope * 10.0, 1.0);
        // The corners of the triangle count a third each.
        let triangle = made(
            SpaceShape::ClosedPolygon,
            &[[0.0, 0.0], [30.0, 0.0], [0.0, 60.0]],
        );
        let found = values(&triangle, 0.25, ramp).unwrap();
        near(found.stats.mean, 100.0 + 30.0 - 40.0, 0.5);

        // A part that is outside the images does not count, and is known.
        let half = |p: Vec3| ramp(p).filter(|_| plane().to(p)[0] < 10.0);
        let found = values(&rectangle, 0.5, half).unwrap();
        assert_eq!((found.stats.count, found.outside), (40 * 48, 40 * 48));
        assert_eq!(values(&rectangle, 0.5, |_| None), None);

        // Never more than there is time for.
        let large = made(SpaceShape::Rectangle, &corners([0.0, 0.0], [900.0, 700.0]));
        let found = values(&large, 0.1, ramp).unwrap();
        assert!(found.stats.count <= 66_000 && found.side > 3.0, "{found:?}");
        near(found.stats.mean, 100.0 + 1350.0 - 700.0, 0.1);
        let narrow = made(SpaceShape::Rectangle, &corners([0.0, 0.0], [900.0, 0.02]));
        assert!(values(&narrow, 1e-6, ramp).unwrap().stats.count <= 70_000);
    }

    #[test]
    fn a_corner_that_moves_leaves_a_rectangle() {
        let m = made(SpaceShape::Rectangle, &corners([0.0, 0.0], [40.0, 25.0]));
        for (which, to, [area, around]) in [
            (0, [-10.0, -5.0], [50.0 * 30.0, 160.0]),
            (1, [50.0, 5.0], [50.0 * 20.0, 140.0]),
            // Through the corner on the other side.
            (2, [-10.0, -20.0], [200.0, 60.0]),
            (3, [0.0, 30.0], [1200.0, 140.0]),
        ] {
            let points = with_point_at(&m, which, plane().back(to)).unwrap();
            assert_eq!(points[(which + 2) % 4], m.points[(which + 2) % 4]);
            let after = SpaceMeasure {
                points,
                ..m.clone()
            };
            let [a, b] = area_of(&after);
            near(a, area, 1e-6);
            near(b, around, 1e-6);
            assert_eq!(plane().to(after.points[which]).map(f64::round), to);
        }
        // Onto the line of a side, and it can still be moved.
        let points = with_point_at(&m, 2, plane().back([40.0, 0.0])).unwrap();
        let thin = SpaceMeasure {
            points,
            ..m.clone()
        };
        let points = with_point_at(&thin, 2, plane().back([40.0, 25.0])).unwrap();
        let again = SpaceMeasure { points, ..m };
        near(area_of(&again)[0], 1000.0, 1e-6);
        let oval = made(SpaceShape::Oval, &corners([0.0, 0.0], [20.0, 10.0]));
        for p in line(&oval).iter().map(|p| plane().to(*p)) {
            let r = ((p[0] - 10.0) / 10.0).hypot((p[1] - 5.0) / 5.0);
            near(r, 1.0, 1e-9);
        }
    }
}
