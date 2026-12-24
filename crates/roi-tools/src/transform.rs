use crate::image::{MAX_PIXELS, pixel_size};
use crate::{ImageInfo, Refusal};
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_types::dot;

/// Off-diagonal parts below this count as zero: 0.05 pixel over 512 pixels.
const ALIGNED: f64 = 1e-4;
/// Corners of the polygon that stands for a turned ellipse. Its area is 0.04 % smaller.
const ELLIPSE_POINTS: u32 = 128;
/// Rounding of patient positions must not decide between two pixels.
const TIE: f64 = 1e-7;

/// Maps pixel coordinates: `x' = m[0][0] x + m[0][1] y + t[0]`, and `y'` with row 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub m: [[f64; 2]; 2],
    pub t: [f64; 2],
}

impl Affine {
    /// Larger by these factors, or mirrored if negative. `center` stays where it is.
    pub fn scaling(center: Point, fx: f64, fy: f64) -> Self {
        Affine {
            m: [[fx, 0.0], [0.0, fy]],
            t: [center.x * (1.0 - fx), center.y * (1.0 - fy)],
        }
    }

    /// From pixels of one image to pixels of another one at the same patient position,
    /// moved along the normal of the second.
    pub(crate) fn between(from: &ImageInfo, to: &ImageInfo) -> Result<Self, Refusal> {
        let (a, b) = (from.usable_plane()?, to.usable_plane()?);
        if let (Some(f), Some(g)) = (&from.frame_of_reference, &to.frame_of_reference)
            && f != g
        {
            return Err(Refusal::DifferentFrameOfReference);
        }
        // Antiparallel is fine: the image is then seen from behind. The limit is the one
        // of the volume measurement, 0.8 degrees.
        if dot(a.normal(), b.normal()).abs() < 0.9999 {
            return Err(Refusal::NotParallel);
        }
        let part = |u, v, su: f64, sv: f64| dot(u, v) * su / sv;
        let (x, y, _) = b.patient_to_pixel(a.origin);
        Ok(Affine {
            m: [
                [
                    part(a.row_dir, b.row_dir, a.col_spacing, b.col_spacing),
                    part(a.col_dir, b.row_dir, a.row_spacing, b.col_spacing),
                ],
                [
                    part(a.row_dir, b.col_dir, a.col_spacing, b.row_spacing),
                    part(a.col_dir, b.col_dir, a.row_spacing, b.row_spacing),
                ],
            ],
            t: [x, y],
        })
    }

    pub fn apply(&self, p: Point) -> Point {
        let [[a, b], [c, d]] = self.m;
        Point::new(a * p.x + b * p.y + self.t[0], c * p.x + d * p.y + self.t[1])
    }

    /// `None` if the map flattens the plane.
    fn inverse(&self) -> Option<Self> {
        let [[a, b], [c, d]] = self.m;
        let det = a * d - b * c;
        if !(det.is_finite() && det != 0.0) {
            return None;
        }
        let m = [[d / det, -b / det], [-c / det, a / det]];
        let [x, y] = self.t;
        let t = [-(m[0][0] * x + m[0][1] * y), -(m[1][0] * x + m[1][1] * y)];
        m.iter()
            .flatten()
            .chain(&t)
            .all(|v| v.is_finite())
            .then_some(Affine { m, t })
    }

    /// Whether columns stay parallel to columns or become rows.
    fn axis_aligned(&self) -> bool {
        let [[a, b], [c, d]] = self.m.map(|r| r.map(f64::abs));
        (b < ALIGNED && c < ALIGNED) || (a < ALIGNED && d < ALIGNED)
    }
}

/// `[left, top, right, bottom]` of the outline. Not finite for an ROI without points.
pub(crate) fn bounds(roi: &Roi) -> [f64; 4] {
    if let Shape::Brush(mask) = &roi.shape {
        let (x, y, w, h) = mask.bounds();
        let (x, y) = (f64::from(x), f64::from(y));
        return [x, y, x + f64::from(w) - 1.0, y + f64::from(h) - 1.0];
    }
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in roi.outline().handles() {
        b = [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)];
    }
    b
}

pub(crate) fn is_finite(shape: &Shape) -> bool {
    shape.handles().iter().all(Point::is_finite)
}

/// The same ROI after `map`, on the image `to`. The flag is `true` if the kind had to
/// change: a rectangle or ellipse that no longer follows the pixel grid becomes a
/// polygon, straight between its points.
///
/// A brush holds the pixels of `to` whose centre comes from inside a painted pixel; what
/// falls outside the image is dropped. `from_size` is the pixel size where the ROI is.
pub(crate) fn transformed(
    roi: &Roi,
    map: &Affine,
    from_size: [f64; 2],
    to: &ImageInfo,
) -> Result<(Roi, bool), Refusal> {
    let mut out = roi.clone();
    let mut converted = false;
    let polygon = |out: &mut Roi, points: Vec<Point>| {
        out.shape = Shape::ClosedPolygon(points);
        out.smooth = Some(false);
        true
    };
    match &mut out.shape {
        Shape::Rect { a, b } if map.axis_aligned() => {
            (*a, *b) = (map.apply(*a), map.apply(*b));
        }
        Shape::Rect { .. } => {
            let corners = roi.shape.handles();
            let points = corners.into_iter().map(|p| map.apply(p)).collect();
            converted = polygon(&mut out, points);
        }
        Shape::Oval { center, rx, ry } => {
            let [[a, b], [c, d]] = map.m.map(|r| r.map(f64::abs));
            let (from, size) = (from_size, pixel_size(to.spacing));
            // Circles in the patient stay circles, whatever the angle.
            let (rx_mm, ry_mm) = (*rx * from[0], *ry * from[1]);
            let circle = (rx_mm - ry_mm).abs() <= 1e-6 * rx_mm.abs();
            let area = (map.m[0][0] * map.m[1][1] - map.m[0][1] * map.m[1][0]).abs();
            let isometry = (area * size[0] * size[1] / (from[0] * from[1]) - 1.0).abs() < 1e-3;
            if map.axis_aligned() {
                let (x, y) = (*rx, *ry);
                (*rx, *ry) = if a >= b {
                    (a * x, d * y)
                } else {
                    (b * y, c * x)
                };
                *center = map.apply(*center);
            } else if circle && isometry && to.plane.is_some() {
                (*rx, *ry) = (rx_mm / size[0], rx_mm / size[1]);
                *center = map.apply(*center);
            } else {
                let points = (0..ELLIPSE_POINTS).map(|i| {
                    let angle = f64::from(i) * std::f64::consts::TAU / f64::from(ELLIPSE_POINTS);
                    map.apply(Point::new(
                        center.x + *rx * angle.cos(),
                        center.y + *ry * angle.sin(),
                    ))
                });
                let points = points.collect();
                converted = polygon(&mut out, points);
            }
        }
        Shape::Length { a, b } => map_all(map, [a, b]),
        Shape::Arrow { head, tail } => map_all(map, [head, tail]),
        Shape::Angle { a, vertex, b } => map_all(map, [a, vertex, b]),
        Shape::Cobb { first, second } => map_all(map, first.iter_mut().chain(second)),
        Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => map_all(map, p),
        Shape::Point(p) | Shape::Text { at: p, .. } => map_all(map, [p]),
        Shape::Brush(mask) => {
            *mask = resample(mask, map, to)?;
            if mask.count() == 0 {
                return Err(Refusal::OutsideImage);
            }
        }
    }
    if !is_finite(&out.shape) {
        return Err(Refusal::NotFinite);
    }
    if !to.meets(bounds(&out)) {
        return Err(Refusal::OutsideImage);
    }
    Ok((out, converted))
}

fn map_all<'a>(map: &Affine, points: impl IntoIterator<Item = &'a mut Point>) {
    points.into_iter().for_each(|p| *p = map.apply(*p));
}

fn resample(mask: &Mask, map: &Affine, to: &ImageInfo) -> Result<Mask, Refusal> {
    let back = map.inverse().ok_or(Refusal::TooSmall)?;
    let (x, y, w, h) = mask.bounds();
    if w == 0 || h == 0 {
        return Err(Refusal::Empty);
    }
    let (left, top) = (f64::from(x) - 0.5, f64::from(y) - 0.5);
    let (right, bottom) = (left + f64::from(w), top + f64::from(h));
    let corners = [(left, top), (right, top), (left, bottom), (right, bottom)]
        .map(|(x, y)| map.apply(Point::new(x, y)));
    if !corners.iter().all(Point::is_finite) {
        return Err(Refusal::NotFinite);
    }
    // Casts saturate, so this is always inside the image.
    let range = |v: [f64; 4], size: u32| {
        let low = v.into_iter().fold(f64::INFINITY, f64::min).floor() as u32;
        let high = v.into_iter().fold(f64::NEG_INFINITY, f64::max).ceil() as u32;
        let end = high.saturating_add(1).min(size);
        low.min(end)..end
    };
    let cols = range(corners.map(|p| p.x), to.width);
    let rows = range(corners.map(|p| p.y), to.height);
    if cols.len() as u64 * rows.len() as u64 > MAX_PIXELS {
        return Err(Refusal::TooLarge);
    }
    let mut data = Vec::with_capacity(cols.len() * rows.len());
    for row in rows.clone() {
        for col in cols.clone() {
            let p = back.apply(Point::new(col.into(), row.into()));
            let pixel = |v: f64| (v + 0.5 + TIE).floor() as i64;
            let on = p.is_finite() && mask.contains(pixel(p.x), pixel(p.y));
            data.push(if on { 0xFF } else { 0 });
        }
    }
    let all = Mask::new(
        cols.start as i32,
        rows.start as i32,
        cols.len() as u32,
        rows.len() as u32,
        data,
    );
    Ok(trimmed(&all.ok_or(Refusal::TooLarge)?))
}

/// Without empty rows and columns at its border, and with 255 for every pixel.
pub(crate) fn trimmed(mask: &Mask) -> Mask {
    let (x, y, w, h) = mask.bounds();
    let w = w as usize;
    let on = |v: &u8| *v != 0;
    let rows = || mask.data().chunks_exact(w.max(1));
    let Some(top) = rows().position(|r| r.iter().any(on)) else {
        return Mask::empty();
    };
    let bottom = h as usize - rows().rev().position(|r| r.iter().any(on)).unwrap_or(0);
    let left = rows().filter_map(|r| r.iter().position(on)).min();
    let right = rows().filter_map(|r| r.iter().rposition(on)).max();
    let (Some(left), Some(right)) = (left, right) else {
        return Mask::empty();
    };
    let kept = rows().take(bottom).skip(top);
    let data = kept.flat_map(|r| r[left..=right].iter().map(|v| if on(v) { 0xFF } else { 0 }));
    Mask::new(
        x.saturating_add(left as i32),
        y.saturating_add(top as i32),
        (right - left + 1) as u32,
        (bottom - top) as u32,
        data.collect(),
    )
    .unwrap_or_else(Mask::empty)
}
