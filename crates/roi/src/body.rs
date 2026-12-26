//! ROIs over several images as bodies in the patient, for a picture of them.
//!
//! Each voxel says how deep it is in a body. Between two images with an ROI that depth is
//! interpolated, after the middles of both were laid on each other, as for brushes in
//! [`crate::missing_rois`]. A body begins and ends flat, on the first and the last image, as its
//! volume does. Its size is not to be taken from the voxels: that is what
//! [`crate::volume_over_series`] is for.

use crate::fill;
use crate::morph::Lower;
use crate::volume::{SAME_POSITION_MM, edges};
use crate::{Roi, Shape, VolumeError};
use std::collections::BTreeMap;
use viewer_types::{PlaneGeometry, Vec3, dot};

/// So many bodies are in one picture at most.
pub const MOST_BODIES: usize = 4;
/// Voxels beside the outermost points on each side, so that every body is closed.
const PAD: u32 = 2;
/// The depth of so many voxels has all shades.
const DEEP: f64 = 2.0;
/// Voxels on a side, which every graphics card can hold.
const LONGEST: f64 = 1024.0;
/// Pixels of a box around the ROIs of an image.
const LARGEST: f64 = (1 << 26) as f64;

/// Up to [`MOST_BODIES`] bodies in one box of the patient.
#[derive(Clone, Debug, PartialEq)]
pub struct Bodies {
    /// Middle of the first voxel.
    pub origin: Vec3,
    /// From a voxel to its neighbours.
    pub steps: [Vec3; 3],
    pub dims: [u32; 3],
    /// One byte for each body: from 128 on a voxel is inside.
    pub depth: Vec<[u8; MOST_BODIES]>,
}

/// The ROIs of one image.
struct Slice<'a> {
    plane: &'a PlaneGeometry,
    /// Along the normal, mm.
    at: f64,
    shapes: Vec<std::borrow::Cow<'a, Shape>>,
}

fn add(a: Vec3, b: Vec3, times: f64) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i] * times)
}

/// Pixels to the place in the patient.
fn place(plane: &PlaneGeometry, [x, y]: [f64; 2]) -> Vec3 {
    let along = add(plane.origin, plane.row_dir, x * plane.col_spacing);
    add(along, plane.col_dir, y * plane.row_spacing)
}

/// And back, from any place along the normal.
fn pixel(plane: &PlaneGeometry, p: Vec3) -> [f64; 2] {
    let from = add(p, plane.origin, -1.0);
    [
        dot(from, plane.row_dir) / plane.col_spacing,
        dot(from, plane.col_dir) / plane.row_spacing,
    ]
}

/// How deep the pixels around the ROIs of an image are inside, mm; negative outside.
struct Depth {
    start: [f64; 2],
    size: [usize; 2],
    values: Vec<f32>,
    plane: PlaneGeometry,
    middle: Vec3,
}

impl Depth {
    fn of(slice: &Slice) -> Result<Self, VolumeError> {
        let all = slice.shapes.iter().map(|s| edges(s));
        let all = all.reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        });
        let [left, top, right, bottom] = all.ok_or(VolumeError::NoArea)?;
        let start = [left - 2.0, top - 2.0];
        let (width, height) = (right - left + 4.0, bottom - top + 4.0);
        let near = |v: f64| v.abs() < f64::from(i32::MAX / 2);
        // Also false for NaN.
        if !(width * height <= LARGEST && near(left) && near(top)) {
            return Err(VolumeError::TooLarge);
        }
        let (width, height) = (width as usize, height as usize);
        let mut inside = vec![false; width * height];
        for shape in &slice.shapes {
            let moved = shape.translated(-start[0], -start[1]);
            fill::for_each_run(&moved, width as u32, height as u32, |row, cols| {
                let row = row as usize * width;
                inside[row + cols.start as usize..row + cols.end as usize].fill(true);
            });
        }
        let (mut count, mut sum) = (0.0, [0.0; 2]);
        for (i, _) in inside.iter().enumerate().filter(|(_, on)| **on) {
            count += 1.0;
            sum[0] += (i % width) as f64;
            sum[1] += (i / width) as f64;
        }
        if count == 0.0 {
            // Smaller than the way between two pixels.
            (count, sum) = (1.0, [width as f64 / 2.0 - 0.5, height as f64 / 2.0 - 0.5]);
        }
        let plane = *slice.plane;
        let high = plane.row_spacing / plane.col_spacing;
        let to = |wanted| distances(&inside, wanted, [width, height], high);
        let (outside, within) = (to(false), to(true));
        let mm = plane.col_spacing as f32;
        let both = inside.iter().zip(outside.iter().zip(&within));
        let values = both.map(|(on, (out, near))| mm * if *on { out - 0.5 } else { 0.5 - near });
        Ok(Self {
            start,
            size: [width, height],
            values: values.collect(),
            middle: place(
                &plane,
                [start[0] + sum[0] / count, start[1] + sum[1] / count],
            ),
            plane,
        })
    }

    fn at(&self, p: Vec3) -> f64 {
        let at = pixel(&self.plane, p);
        let v = [at[0] - self.start[0], at[1] - self.start[1]];
        let c = [0, 1].map(|i| v[i].clamp(0.0, self.size[i] as f64 - 1.0));
        let beside = [
            (v[0] - c[0]) * self.plane.col_spacing,
            (v[1] - c[1]) * self.plane.row_spacing,
        ];
        let low = c.map(|v| v as usize);
        let part = [c[0] - low[0] as f64, c[1] - low[1] as f64];
        let get = |x: usize, y: usize| {
            let (x, y) = (x.min(self.size[0] - 1), y.min(self.size[1] - 1));
            f64::from(self.values[y * self.size[0] + x])
        };
        let row = |y: usize| {
            let (a, b) = (get(low[0], y), get(low[0] + 1, y));
            a + (b - a) * part[0]
        };
        let (a, b) = (row(low[1]), row(low[1] + 1));
        a + (b - a) * part[1] - beside[0].hypot(beside[1])
    }
}

/// In widths of a pixel, whose height is `high` of them.
fn distances(inside: &[bool], wanted: bool, [width, height]: [usize; 2], high: f64) -> Vec<f32> {
    let far = (width as f64 + height as f64 * high).powi(2);
    let mut squares: Vec<f64> = inside
        .iter()
        .map(|v| if *v == wanted { 0.0 } else { far })
        .collect();
    let mut line = Vec::new();
    let mut work = Lower::default();
    for x in 0..width {
        line.clear();
        line.extend((0..height).map(|y| squares[y * width + x] / (high * high)));
        for (y, v) in work.transform(&line).iter().enumerate() {
            squares[y * width + x] = *v * high * high;
        }
    }
    for row in squares.chunks_exact_mut(width) {
        line.clear();
        line.extend_from_slice(row);
        row.copy_from_slice(work.transform(&line));
    }
    squares.into_iter().map(|v| v.sqrt() as f32).collect()
}

/// By their place along the normal. The errors are those of the volume.
fn slices<'a>(
    series: &'a [PlaneGeometry],
    rois: &[(usize, &'a Roi)],
    normal: Vec3,
) -> Result<Vec<Slice<'a>>, VolumeError> {
    let mut on = BTreeMap::<usize, Vec<_>>::new();
    for (slice, roi) in rois {
        if !roi.has_area() {
            return Err(VolumeError::NoArea);
        }
        on.entry(*slice).or_default().push(roi.outline());
    }
    let mut found = Vec::with_capacity(on.len());
    for (slice, shapes) in on {
        let plane = series.get(slice).ok_or(VolumeError::NoSuchSlice)?;
        if dot(normal, plane.normal()) < 0.9999 {
            return Err(VolumeError::SlicesNotParallel);
        }
        let sides = [plane.col_spacing, plane.row_spacing];
        if !sides.iter().all(|s| s.is_finite() && *s > 0.0) {
            return Err(VolumeError::NoSpacing);
        }
        found.push(Slice {
            plane,
            at: dot(plane.origin, normal),
            shapes,
        });
    }
    if found.len() < 2 {
        return Err(VolumeError::TooFewSlices);
    }
    found.sort_by(|a, b| a.at.total_cmp(&b.at));
    if found
        .windows(2)
        .any(|w| w[1].at - w[0].at < SAME_POSITION_MM)
    {
        return Err(VolumeError::SameSlice);
    }
    Ok(found)
}

/// Makes the bodies of up to [`MOST_BODIES`] groups of ROIs, each with the index of its slice in
/// `series`, with `most` voxels at most: with more, all of them get larger. `None` when `stop`
/// says so.
pub fn bodies(
    series: &[PlaneGeometry],
    groups: &[Vec<(usize, &Roi)>],
    most: usize,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Bodies>, VolumeError> {
    let groups = &groups[..groups.len().min(MOST_BODIES)];
    let first = groups.iter().flatten().next();
    let first = first.ok_or(VolumeError::TooFewSlices)?.0;
    let first = series.get(first).ok_or(VolumeError::NoSuchSlice)?;
    let frame = [first.row_dir, first.col_dir, first.normal()];
    let groups: Vec<Vec<Slice>> = groups
        .iter()
        .map(|rois| slices(series, rois, frame[2]))
        .collect::<Result<_, _>>()?;

    // The box around all of them.
    let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
    let (mut side, mut thin) = (f64::MAX, f64::MAX);
    for group in &groups {
        thin = thin.min(group[group.len() - 1].at - group[0].at);
        for slice in group {
            side = side
                .min(slice.plane.col_spacing)
                .min(slice.plane.row_spacing);
            for shape in &slice.shapes {
                let [left, top, right, bottom] = edges(shape);
                for corner in [[left, top], [right, top], [left, bottom], [right, bottom]] {
                    let p = place(slice.plane, corner);
                    for i in 0..3 {
                        let at = dot(p, frame[i]);
                        low[i] = low[i].min(at);
                        high[i] = high[i].max(at);
                    }
                }
            }
        }
    }
    if !low.iter().chain(&high).all(|v| v.is_finite()) {
        return Err(VolumeError::InvalidValue);
    }
    let count = |by: [f64; 3]| -> [f64; 3] {
        std::array::from_fn(|i| ((high[i] - low[i]) / by[i]).ceil() + f64::from(1 + 2 * PAD))
    };
    let sides = |side: f64| [side, side, side.min(thin / 4.0)];
    let fits = |side: f64| {
        let n = count(sides(side));
        n.iter().all(|n| *n <= LONGEST) && n.iter().product::<f64>() <= most as f64
    };
    // Small ones look better with smaller voxels than those of the images.
    side /= 2.0;
    while !fits(side) {
        side *= 1.1;
        // Even a body that is flat and huge ends here.
        if !side.is_finite() || side > 1e6 {
            return Err(VolumeError::TooLarge);
        }
    }
    let by = sides(side);
    let dims = count(by).map(|n| n as u32);
    let mut origin = [0.0; 3];
    for i in 0..3 {
        origin = add(origin, frame[i], low[i] - f64::from(PAD) * by[i]);
    }
    let steps = std::array::from_fn(|i| frame[i].map(|v| v * by[i]));

    let [width, height, layers] = dims.map(|n| n as usize);
    let mut depth = vec![[0u8; MOST_BODIES]; width * height * layers];
    let start = low[2] - f64::from(PAD) * by[2];
    for (body, group) in groups.iter().enumerate() {
        let ends = [group[0].at, group[group.len() - 1].at];
        let mut pair: Option<(usize, Depth, Depth)> = None;
        for (k, layer) in depth.chunks_exact_mut(width * height).enumerate() {
            let at = start + k as f64 * by[2];
            // How far it is to the flat ends.
            let end = (at - ends[0]).min(ends[1] - at);
            if end < -DEEP * side {
                continue;
            }
            if stop() {
                return Ok(None);
            }
            let next = group.partition_point(|s| s.at <= at);
            let next = next.clamp(1, group.len() - 1);
            if pair.as_ref().is_none_or(|p| p.0 != next) {
                let before = match pair.take() {
                    Some((n, _, b)) if n + 1 == next => b,
                    _ => Depth::of(&group[next - 1])?,
                };
                pair = Some((next, before, Depth::of(&group[next])?));
            }
            let Some((_, a, b)) = &pair else { continue };
            let (from, to) = (group[next - 1].at, group[next].at);
            let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
            let way = add(b.middle, a.middle, -1.0);
            let way = add(way, frame[2], -dot(way, frame[2]));
            for (i, out) in layer.iter_mut().enumerate() {
                let p = add(origin, steps[0], (i % width) as f64);
                let p = add(p, steps[1], (i / width) as f64);
                let (a, b) = (a.at(add(p, way, -t)), b.at(add(p, way, 1.0 - t)));
                let deep = (a + (b - a) * t).min(end);
                let part = 0.5 + deep / (2.0 * DEEP * side);
                out[body] = (part * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Ok(Some(Bodies {
        origin,
        steps,
        dims,
        depth,
    }))
}

impl Bodies {
    /// How deep a place is inside of each body: above 0. As between the voxels of the picture.
    pub fn at(&self, p: Vec3) -> [f64; MOST_BODIES] {
        let from = add(p, self.origin, -1.0);
        let v = self.steps.map(|s| dot(from, s) / dot(s, s));
        let last = self.dims.map(|n| f64::from(n) - 1.0);
        if !(0..3).all(|i| v[i] >= 0.0 && v[i] < last[i]) {
            return [-0.5; MOST_BODIES];
        }
        let low = v.map(|v| v as usize);
        let [nx, ny, _] = self.dims.map(|n| n as usize);
        let mut sum = [-0.5; MOST_BODIES];
        for corner in 0..8usize {
            let side = [corner & 1, corner >> 1 & 1, corner >> 2];
            let part = |i: usize| {
                let f = v[i] - low[i] as f64;
                if side[i] == 1 { f } else { 1.0 - f }
            };
            let weight = part(0) * part(1) * part(2) / 255.0;
            let [x, y, z] = std::array::from_fn(|i| low[i] + side[i]);
            for (sum, depth) in sum.iter_mut().zip(self.depth[x + nx * (y + ny * z)]) {
                *sum += weight * f64::from(depth);
            }
        }
        sum
    }

    /// Of the voxels that are inside: only about the volume of the ROIs.
    #[cfg(test)]
    fn voxels_mm3(&self, body: usize) -> f64 {
        let inside = self.depth.iter().filter(|d| d[body] >= 128).count();
        let lengths = self.steps.map(|s| dot(s, s).sqrt());
        inside as f64 * lengths.iter().product::<f64>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mask, Point, volume_over_series};
    use std::f64::consts::PI;

    fn planes(n: usize, by: f64, [col, row]: [f64; 2]) -> Vec<PlaneGeometry> {
        (0..n)
            .map(|i| PlaneGeometry {
                origin: [-100.0, -80.0, i as f64 * by],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: col,
                row_spacing: row,
            })
            .collect()
    }

    fn oval(x: f64, y: f64, rx: f64, ry: f64) -> Roi {
        Roi::new(Shape::Oval {
            center: Point::new(x, y),
            rx,
            ry,
        })
    }

    fn made(series: &[PlaneGeometry], groups: &[Vec<(usize, &Roi)>], most: usize) -> Bodies {
        bodies(series, groups, most, &|| false).unwrap().unwrap()
    }

    /// Whether the nearest voxel to a place is inside.
    fn inside(b: &Bodies, body: usize, p: Vec3) -> bool {
        let from = add(p, b.origin, -1.0);
        let at = b.steps.map(|s| (dot(from, s) / dot(s, s)).round());
        let within = (0..3).all(|i| at[i] >= 0.0 && at[i] < f64::from(b.dims[i]));
        let [x, y, z] = at.map(|v| v.max(0.0) as usize);
        let i = x + b.dims[0] as usize * (y + b.dims[1] as usize * z);
        within && b.depth[i][body] >= 128
    }

    /// Pixels of 0.5 x 1 mm: 40 of them are as long as 20, and the radius is 10 mm.
    #[test]
    fn a_cylinder_is_round_in_millimetres_and_ends_flat() {
        let series = planes(5, 5.0, [0.5, 1.0]);
        let roi = oval(200.0, 80.0, 20.0, 10.0);
        let rois: Vec<_> = (0..5).map(|i| (i, &roi)).collect();
        let exact = volume_over_series(&series, &rois).unwrap().mm3;
        assert!((exact - PI * 100.0 * 20.0).abs() < 1e-6);
        let body = made(&series, &[rois], 1 << 22);
        // Voxels are counted on both ends, which is half a layer too much at each.
        assert!((body.voxels_mm3(0) / exact - 1.0).abs() < 0.04);
        for turn in 0..12 {
            let (sin, cos) = (f64::from(turn) * PI / 6.0).sin_cos();
            let at = |r: f64, z: f64| [r * cos, r * sin, z];
            assert!(inside(&body, 0, at(9.2, 10.0)));
            assert!(!inside(&body, 0, at(10.8, 10.0)));
            assert!(inside(&body, 0, at(5.0, 0.6)) && inside(&body, 0, at(5.0, 19.4)));
            // Between the voxels the surface is where the pixels of 0.5 x 1 mm end.
            assert!(body.at(at(9.4, 10.0))[0] > 0.0 && body.at(at(10.6, 10.0))[0] < 0.0);
            assert_eq!(body.at(at(50.0, 10.0)), [-0.5; MOST_BODIES]);
            assert!(!inside(&body, 0, at(5.0, -0.6)) && !inside(&body, 0, at(5.0, 20.6)));
        }
    }

    /// From radius 4 to 12, and 30 mm to the side: half way the radius is 8, and the middle too.
    #[test]
    fn between_two_images_a_body_follows_both() {
        let series = planes(5, 10.0, [1.0, 1.0]);
        let (a, b) = (oval(85.0, 80.0, 4.0, 4.0), oval(115.0, 80.0, 12.0, 12.0));
        let body = made(&series, &[vec![(4, &b), (0, &a)]], 1 << 22);
        for turn in 0..8 {
            let (sin, cos) = (f64::from(turn) * PI / 4.0).sin_cos();
            assert!(inside(&body, 0, [7.0 * cos, 7.0 * sin, 20.0]), "{turn}");
            assert!(!inside(&body, 0, [9.2 * cos, 9.2 * sin, 20.0]), "{turn}");
        }
        assert!(inside(&body, 0, [-15.0, 0.0, 1.0]) && !inside(&body, 0, [15.0, 0.0, 1.0]));
    }

    #[test]
    fn holes_stay_and_bodies_stay_apart() {
        let series = planes(3, 2.0, [1.0, 1.0]);
        let ring = |i: u32| {
            let (x, y) = (f64::from(i % 21) - 10.0, f64::from(i / 21) - 10.0);
            u8::from((5.0..=10.0).contains(&x.hypot(y)))
        };
        let ring = Mask::new(90, 70, 21, 21, (0..441).map(ring).collect()).unwrap();
        let ring = Roi::new(Shape::Brush(ring));
        let other = oval(150.0, 80.0, 6.0, 6.0);
        let on = |r| (0..3).map(|i| (i, r)).collect::<Vec<_>>();
        let body = made(&series, &[on(&ring), on(&other)], 1 << 22);
        assert!(inside(&body, 0, [7.5, 0.0, 2.0]) && !inside(&body, 0, [0.0, 0.0, 2.0]));
        assert!(inside(&body, 1, [50.0, 0.0, 2.0]) && !inside(&body, 0, [50.0, 0.0, 2.0]));
        assert!(!inside(&body, 1, [7.5, 0.0, 2.0]));
    }

    #[test]
    fn there_are_never_more_voxels_than_allowed() {
        let series = planes(40, 3.0, [0.7, 0.7]);
        let roi = oval(100.0, 100.0, 90.0, 70.0);
        let rois: Vec<_> = (0..40).map(|i| (i, &roi)).collect();
        let exact = volume_over_series(&series, &rois).unwrap().mm3;
        for most in [5_000, 200_000] {
            let body = made(&series, std::slice::from_ref(&rois), most);
            assert!(body.depth.len() <= most && body.depth.len() > most / 2);
            assert!((body.voxels_mm3(0) / exact - 1.0).abs() < 0.15, "{most}");
        }
        assert_eq!(bodies(&series, &[rois], 5_000, &|| true), Ok(None));
    }

    /// Two images that nearly touch are thinner than any pixel.
    #[test]
    fn a_thin_body_is_there_too() {
        let series = planes(2, 0.1, [1.0, 1.0]);
        let roi = oval(100.0, 80.0, 10.0, 10.0);
        let body = made(&series, &[vec![(0, &roi), (1, &roi)]], 1 << 22);
        assert!(inside(&body, 0, [0.0, 0.0, 0.05]));
    }

    #[test]
    fn what_is_no_body_says_why() {
        let series = planes(3, 1.0, [1.0, 1.0]);
        let roi = oval(10.0, 10.0, 5.0, 5.0);
        let line = Roi::new(Shape::Length {
            a: Point::new(0.0, 0.0),
            b: Point::new(5.0, 0.0),
        });
        let why = |rois: Vec<(usize, &Roi)>| bodies(&series, &[rois], 1000, &|| false).err();
        assert_eq!(why(vec![(0, &roi)]), Some(VolumeError::TooFewSlices));
        assert_eq!(why(vec![(0, &roi), (1, &line)]), Some(VolumeError::NoArea));
        assert_eq!(
            why(vec![(0, &roi), (7, &roi)]),
            Some(VolumeError::NoSuchSlice)
        );
        assert_eq!(why(vec![]), Some(VolumeError::TooFewSlices));
    }
}
