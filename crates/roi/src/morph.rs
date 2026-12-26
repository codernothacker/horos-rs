//! ROIs for the slices between two that have one, as "Generate Missing ROIs" of Horos.
//!
//! Horos takes a third more points than the outline with the most has, spreads them evenly
//! along both and joins them by their number. That cuts corners, and an outline that was
//! started at another place gets twisted. Here every corner of both outlines stays, and the
//! start is where the outlines fit best. Between two ovals there is an oval, and between two
//! rectangles a rectangle, which Horos leaves out.
//!
//! Brushes can have holes and several parts. There the distance to the border is
//! interpolated, after the middles of both were laid on each other, so that a structure that
//! runs through the slices at an angle is followed.

use crate::{Mask, Point, Roi, Shape};
use std::collections::BTreeMap;

/// What Horos writes into the comments of these ROIs. It deletes and replaces the ones that
/// have it, so this mark also holds after an export there and back.
pub const GENERATED: &str = "morphing generated";

/// More points than this are not joined one by one.
const MANY: usize = 4000;
/// Places along the outline that decide where it starts.
const SAMPLES: usize = 128;
/// Largest number of pixels of a box around two brushes: about 268 million values.
const LARGEST: usize = 1 << 28;
/// Slices closer than this are at the same position, as for a volume.
const SAME: f64 = 1e-4;

impl Roi {
    /// Made between two others by [`missing_rois`], and not changed by hand since.
    pub fn is_generated(&self) -> bool {
        self.comments == GENERATED
    }

    /// Kinds between which others can be made: those with an area.
    pub fn has_area(&self) -> bool {
        matches!(
            self.shape,
            Shape::Rect { .. }
                | Shape::Oval { .. }
                | Shape::ClosedPolygon(_)
                | Shape::OpenPolygon(_)
                | Shape::Pencil(_)
                | Shape::Brush(_)
        )
    }
}

/// The ROIs that are missing between the first and the last slice with one.
///
/// `positions` are the places of the slices along their normal, or simply their numbers when
/// they have none. They need not be in order. `rois` are ROIs of one structure with the index
/// of their slice. `size` is that of the images. Of several images at one position only the
/// first gets an ROI, or none when another one has it. Everything but the shape comes from
/// the ROI before.
pub fn missing_rois(
    positions: &[f64],
    rois: &[(usize, &Roi)],
    size: [u32; 2],
) -> Vec<(usize, Roi)> {
    let mut order: Vec<(f64, usize)> = positions
        .iter()
        .enumerate()
        .map(|(i, p)| (*p, i))
        .filter(|(p, _)| p.is_finite())
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut on: BTreeMap<usize, Vec<&Roi>> = BTreeMap::new();
    for (slice, roi) in rois.iter().filter(|(_, r)| r.has_area()) {
        on.entry(*slice).or_default().push(roi);
    }
    let marked: Vec<usize> = (0..order.len())
        .filter(|n| on.contains_key(&order[*n].1))
        .collect();
    let mut made = Vec::new();
    for pair in marked.windows(2) {
        let [(from, a), (to, b)] = [order[pair[0]], order[pair[1]]];
        let mut last = from;
        let mut places = Vec::new();
        for (at, slice) in &order[pair[0] + 1..pair[1]] {
            if at - last >= SAME && to - at >= SAME {
                places.push((*slice, (at - from) / (to - from)));
                last = *at;
            }
        }
        if places.is_empty() {
            continue;
        }
        for between in pairs(&on[&a], &on[&b], size) {
            let shapes = places.iter().map(|(slice, t)| (*slice, between.at(*t)));
            made.extend(shapes.filter_map(|(slice, roi)| Some((slice, roi?))));
        }
    }
    made
}

/// Which one belongs to which: the nearest ones when there are as many on both slices.
/// Otherwise the structure divides, and all of a slice become one.
fn pairs(a: &[&Roi], b: &[&Roi], size: [u32; 2]) -> Vec<Between> {
    if a.len() != b.len() {
        let all = |rois: &[&Roi]| Mask::union(rois.iter().filter_map(|r| r.mask(size[0], size[1])));
        let between = Outlines::masks(&all(a), &all(b));
        let between = between.map(|shape| Between::new(a[0], shape));
        return between.into_iter().collect();
    }
    let mut left: Vec<&Roi> = b.to_vec();
    let mut found = Vec::new();
    for one in a {
        let from = middle(one);
        let far = |other: &&Roi| {
            let to = middle(other);
            (from.x - to.x).hypot(from.y - to.y)
        };
        let nearest = (0..left.len()).min_by(|i, j| far(&left[*i]).total_cmp(&far(&left[*j])));
        if let Some(nearest) = nearest {
            let other = left.remove(nearest);
            found.extend(Between::rois(one, other, size));
        }
    }
    found
}

fn middle(roi: &Roi) -> Point {
    match &roi.shape {
        Shape::Brush(mask) => centre(mask).unwrap_or(Point::new(0.0, 0.0)),
        _ => mean(&corners(&roi.outline())),
    }
}

struct Between {
    like: Roi,
    shape: Outlines,
}

impl Between {
    fn new(like: &Roi, shape: Outlines) -> Self {
        let like = Roi {
            comments: GENERATED.into(),
            // These points are the outline itself.
            smooth: Some(false),
            locked: false,
            group: None,
            shape: Shape::Point(Point::new(0.0, 0.0)),
            ..like.clone()
        };
        Self { like, shape }
    }

    fn rois(a: &Roi, b: &Roi, size: [u32; 2]) -> Option<Self> {
        let shape = match (&a.shape, &b.shape) {
            (Shape::Rect { .. }, Shape::Rect { .. }) | (Shape::Oval { .. }, Shape::Oval { .. }) => {
                Outlines::Same(a.shape.clone(), b.shape.clone())
            }
            (Shape::Brush(a), Shape::Brush(b)) => Outlines::masks(a, b)?,
            (Shape::Brush(_), _) | (_, Shape::Brush(_)) => {
                let mask = |roi: &Roi| roi.mask(size[0], size[1]);
                Outlines::masks(&mask(a)?, &mask(b)?)?
            }
            _ => Outlines::points(&a.outline(), &b.outline())?,
        };
        Some(Self::new(a, shape))
    }

    fn at(&self, t: f64) -> Option<Roi> {
        Some(Roi {
            shape: self.shape.at(t)?,
            ..self.like.clone()
        })
    }
}

enum Outlines {
    /// Two rectangles or two ovals.
    Same(Shape, Shape),
    /// Point for point.
    Points {
        a: Vec<Point>,
        b: Vec<Point>,
        open: bool,
    },
    Masks(Distances),
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn mixed(a: Point, b: Point, t: f64) -> Point {
    Point::new(mix(a.x, b.x, t), mix(a.y, b.y, t))
}

impl Outlines {
    fn masks(a: &Mask, b: &Mask) -> Option<Self> {
        Distances::new(a, b).map(Self::Masks)
    }

    fn points(a: &Shape, b: &Shape) -> Option<Self> {
        let open = |s: &Shape| matches!(s, Shape::OpenPolygon(_));
        let open = open(a) && open(b);
        let (a, b) = (Path::new(corners(a), open)?, Path::new(corners(b), open)?);
        let b = b.fitted_to(&a);
        // Where one of them has a corner. Both begin at 0.
        let mut stops: Vec<f64> = if a.at.len() + b.at.len() > MANY {
            (0..=MANY).map(|i| i as f64 / MANY as f64).collect()
        } else {
            a.at.iter().chain(&b.at).copied().collect()
        };
        stops.sort_by(f64::total_cmp);
        stops.dedup_by(|b, a| *b - *a < 1e-9);
        if !open {
            // The end is the start.
            stops.retain(|s| *s < 1.0 - 1e-9);
        }
        let [a, b] = [a, b].map(|path| stops.iter().map(|s| path.point(*s)).collect());
        Some(Self::Points { a, b, open })
    }

    fn at(&self, t: f64) -> Option<Shape> {
        Some(match self {
            Self::Same(Shape::Rect { a, b }, Shape::Rect { a: c, b: d }) => {
                // Drawn from any corner.
                let low = |a: &Point, b: &Point| Point::new(a.x.min(b.x), a.y.min(b.y));
                let high = |a: &Point, b: &Point| Point::new(a.x.max(b.x), a.y.max(b.y));
                Shape::Rect {
                    a: mixed(low(a, b), low(c, d), t),
                    b: mixed(high(a, b), high(c, d), t),
                }
            }
            Self::Same(
                Shape::Oval { center, rx, ry },
                Shape::Oval {
                    center: c,
                    rx: x,
                    ry: y,
                },
            ) => Shape::Oval {
                center: mixed(*center, *c, t),
                rx: mix(rx.abs(), x.abs(), t),
                ry: mix(ry.abs(), y.abs(), t),
            },
            Self::Same(..) => return None,
            Self::Points { a, b, open } => {
                let points = a.iter().zip(b).map(|(a, b)| mixed(*a, *b, t)).collect();
                if *open {
                    Shape::OpenPolygon(points)
                } else {
                    Shape::ClosedPolygon(points)
                }
            }
            Self::Masks(distances) => Shape::Brush(distances.at(t)?),
        })
    }
}

/// The corners of an outline that is no brush.
fn corners(shape: &Shape) -> Vec<Point> {
    match shape {
        Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => p.clone(),
        Shape::Rect { a, b } => vec![*a, Point::new(b.x, a.y), *b, Point::new(a.x, b.y)],
        Shape::Oval { center, rx, ry } => {
            let point = |i: u32| {
                let (sin, cos) = (std::f64::consts::TAU * f64::from(i) / 180.0).sin_cos();
                Point::new(center.x + rx * cos, center.y + ry * sin)
            };
            (0..180).map(point).collect()
        }
        _ => Vec::new(),
    }
}

fn mean(points: &[Point]) -> Point {
    let n = points.len().max(1) as f64;
    let sum = |v: fn(&Point) -> f64| points.iter().map(v).sum::<f64>() / n;
    Point::new(sum(|p| p.x), sum(|p| p.y))
}

/// An outline, and the part of its length before each point: from 0 to 1.
struct Path {
    points: Vec<Point>,
    at: Vec<f64>,
    open: bool,
}

impl Path {
    fn new(mut points: Vec<Point>, open: bool) -> Option<Self> {
        if !points.iter().all(Point::is_finite) {
            return None;
        }
        points.dedup();
        if !open {
            // Back to the start.
            let first = *points.first()?;
            if points.last() != Some(&first) {
                points.push(first);
            }
        }
        let mut at = vec![0.0];
        let mut length = 0.0;
        for w in points.windows(2) {
            length += (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
            at.push(length);
        }
        if length <= 0.0 || !length.is_finite() {
            return None;
        }
        at.iter_mut().for_each(|v| *v /= length);
        Some(Self { points, at, open })
    }

    fn point(&self, s: f64) -> Point {
        let next = self.at.partition_point(|v| *v <= s);
        let next = next.clamp(1, self.points.len() - 1);
        let (from, to) = (self.at[next - 1], self.at[next]);
        let part = if to > from {
            ((s - from) / (to - from)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        mixed(self.points[next - 1], self.points[next], part)
    }

    fn reversed(&self) -> Self {
        Self {
            points: self.points.iter().rev().copied().collect(),
            at: self.at.iter().rev().map(|v| 1.0 - v).collect(),
            open: self.open,
        }
    }

    /// Goes around in the direction in which x turns to y.
    fn turns_right(&self) -> bool {
        let first = self.points[0];
        let cross = |w: &[Point]| {
            (w[0].x - first.x) * (w[1].y - first.y) - (w[1].x - first.x) * (w[0].y - first.y)
        };
        self.points.windows(2).map(cross).sum::<f64>() >= 0.0
    }

    /// The same outline from another start, a part of the length further on.
    fn begun_at(&self, start: f64) -> Self {
        let start = start.rem_euclid(1.0);
        let count = self.points.len() - 1;
        let moved = |i: &usize| (self.at[*i] - start).rem_euclid(1.0);
        let mut order: Vec<usize> = (0..count).collect();
        order.sort_by(|i, j| moved(i).total_cmp(&moved(j)));
        let (mut points, mut at) = (vec![self.point(start)], vec![0.0]);
        for i in order.iter().filter(|i| moved(i) > 0.0) {
            points.push(self.points[*i]);
            at.push(moved(i));
        }
        points.push(points[0]);
        at.push(1.0);
        Self {
            points,
            at,
            open: false,
        }
    }

    /// Turned and begun so that its points are nearest to those of `other`, not counting that
    /// it lies elsewhere.
    fn fitted_to(self, other: &Self) -> Self {
        let far = |path: &Self, start: f64| {
            let at = |i: usize| i as f64 / SAMPLES as f64;
            let points = |p: &Self, start: f64| -> Vec<Point> {
                let place = |s: f64| if p.open { s } else { s.rem_euclid(1.0) };
                (0..SAMPLES)
                    .map(|i| p.point(place(at(i) + start)))
                    .collect()
            };
            let (a, b) = (points(other, 0.0), points(path, start));
            let (m, n) = (mean(&a), mean(&b));
            let one = |(a, b): (&Point, &Point)| {
                let (x, y) = (a.x - m.x - b.x + n.x, a.y - m.y - b.y + n.y);
                x * x + y * y
            };
            a.iter().zip(&b).map(one).sum::<f64>()
        };
        if self.open {
            let back = self.reversed();
            return if far(&back, 0.0) < far(&self, 0.0) {
                back
            } else {
                self
            };
        }
        let path = if self.turns_right() == other.turns_right() {
            self
        } else {
            self.reversed()
        };
        let step = 1.0 / SAMPLES as f64;
        let starts = (0..SAMPLES).map(|i| i as f64 * step);
        let costs = starts.map(|s| (far(&path, s), s));
        let best = costs.min_by(|a, b| a.0.total_cmp(&b.0));
        let best = best.map_or(0.0, |b| b.1);
        // Between the neighbours of the best one there is one minimum.
        let (mut low, mut high) = (best - step, best + step);
        for _ in 0..40 {
            let third = (high - low) / 3.0;
            if far(&path, low + third) <= far(&path, high - third) {
                high -= third;
            } else {
                low += third;
            }
        }
        path.begun_at((low + high) / 2.0)
    }
}

/// Middle of the pixels.
fn centre(mask: &Mask) -> Option<Point> {
    let (x, y, width, _) = mask.bounds();
    let (mut count, mut sum) = (0.0, [0.0; 2]);
    for (i, _) in mask.data().iter().enumerate().filter(|(_, v)| **v != 0) {
        count += 1.0;
        sum[0] += (i % width as usize) as f64;
        sum[1] += (i / width as usize) as f64;
    }
    (count > 0.0).then(|| Point::new(f64::from(x) + sum[0] / count, f64::from(y) + sum[1] / count))
}

/// How deep each pixel of two brushes is inside, in pixels, negative outside. The second one
/// is moved over the first.
struct Distances {
    a: Vec<f32>,
    b: Vec<f32>,
    x: i64,
    y: i64,
    width: usize,
    height: usize,
    /// From the middle of the first to that of the second.
    way: Point,
}

impl Distances {
    fn new(a: &Mask, b: &Mask) -> Option<Self> {
        let (from, to) = (centre(a)?, centre(b)?);
        let way = Point::new(to.x - from.x, to.y - from.y);
        let back = [-way.x.round() as i64, -way.y.round() as i64];
        let edges = |m: &Mask, [dx, dy]: [i64; 2]| {
            let (x, y, w, h) = m.bounds();
            let (x, y) = (i64::from(x) + dx, i64::from(y) + dy);
            [x, y, x + i64::from(w), y + i64::from(h)]
        };
        let (p, q) = (edges(a, [0, 0]), edges(b, back));
        // Outside there is one pixel at least on each side.
        let (x, y) = (p[0].min(q[0]) - 1, p[1].min(q[1]) - 1);
        let width = usize::try_from(p[2].max(q[2]) + 1 - x).ok()?;
        let height = usize::try_from(p[3].max(q[3]) + 1 - y).ok()?;
        if width.checked_mul(height).is_none_or(|n| n > LARGEST) {
            return None;
        }
        let depth = |mask: &Mask, by: [i64; 2]| {
            let mut inside = vec![false; width * height];
            let edges = edges(mask, by);
            let wide = mask.bounds().2 as usize;
            for (i, _) in mask.data().iter().enumerate().filter(|(_, v)| **v != 0) {
                let column = (edges[0] - x) as usize + i % wide;
                let row = (edges[1] - y) as usize + i / wide;
                inside[row * width + column] = true;
            }
            depth(&inside, width, height)
        };
        Some(Self {
            a: depth(a, [0, 0]),
            b: depth(b, back),
            x,
            y,
            width,
            height,
            way,
        })
    }

    fn at(&self, t: f64) -> Option<Mask> {
        let on = |(a, b): (&f32, &f32)| u8::from(mix(f64::from(*a), f64::from(*b), t) > 0.0);
        let data: Vec<u8> = self.a.iter().zip(&self.b).map(on).collect();
        let place = |start: i64, way: f64| i32::try_from(start + (way * t).round() as i64).ok();
        let (x, y) = (place(self.x, self.way.x)?, place(self.y, self.way.y)?);
        let (width, height) = (self.width as u32, self.height as u32);
        let mask = Mask::new(x, y, width, height, data)?;
        (mask.count() > 0).then(|| mask.cropped())
    }
}

/// Distance of each pixel to the border: half a pixel for the ones beside it.
fn depth(inside: &[bool], width: usize, height: usize) -> Vec<f32> {
    let to = |wanted: bool| distances(inside, wanted, width, height);
    let (to_outside, to_inside) = (to(false), to(true));
    let both = inside.iter().zip(to_outside.iter().zip(&to_inside));
    both.map(|(on, (out, within))| if *on { out - 0.5 } else { 0.5 - within })
        .collect()
}

/// Distance of each pixel to the nearest one that is `wanted`, by the exact method of
/// Felzenszwalb and Huttenlocher: first along the columns, then along the rows.
fn distances(inside: &[bool], wanted: bool, width: usize, height: usize) -> Vec<f32> {
    let far = ((width + height) as f64).powi(2);
    let start = |v: &bool| if *v == wanted { 0.0 } else { far };
    let mut squares: Vec<f64> = inside.iter().map(start).collect();
    let mut line = Vec::new();
    let mut work = Lower::default();
    for x in 0..width {
        line.clear();
        line.extend((0..height).map(|y| squares[y * width + x]));
        for (y, v) in work.transform(&line).iter().enumerate() {
            squares[y * width + x] = *v;
        }
    }
    for row in squares.chunks_exact_mut(width) {
        line.clear();
        line.extend_from_slice(row);
        row.copy_from_slice(work.transform(&line));
    }
    squares.into_iter().map(|v| v.sqrt() as f32).collect()
}

/// The lowest of many parabolas.
#[derive(Default)]
pub(crate) struct Lower {
    tops: Vec<usize>,
    from: Vec<f64>,
    out: Vec<f64>,
}

impl Lower {
    pub(crate) fn transform(&mut self, f: &[f64]) -> &[f64] {
        self.tops.clear();
        self.from.clear();
        for q in 0..f.len() {
            let square = |i: usize| f[i] + (i * i) as f64;
            let meet = |v: usize| (square(q) - square(v)) / (2 * (q - v)) as f64;
            while let (Some(v), Some(from)) = (self.tops.last(), self.from.last()) {
                if meet(*v) > *from {
                    break;
                }
                self.tops.pop();
                self.from.pop();
            }
            let from = self.tops.last().map_or(f64::NEG_INFINITY, |v| meet(*v));
            self.tops.push(q);
            self.from.push(from);
        }
        self.out.clear();
        let mut k = 0;
        for q in 0..f.len() {
            while self.from.get(k + 1).is_some_and(|v| *v < q as f64) {
                k += 1;
            }
            let v = self.tops[k];
            self.out.push(f[v] + (q.abs_diff(v) as f64).powi(2));
        }
        &self.out
    }
}
