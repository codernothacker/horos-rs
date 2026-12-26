//! Places in a volume: on which image of the series they are, and how long something is whose
//! ends are not certain.

use crate::math::{along, length, sub};
use crate::volume::{SeriesVolume, Spacing};
use viewer_types::{Vec3, dot};

/// The slice of a volume that is nearest to a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnImage {
    pub slice: u32,
    /// Column and row, with whole numbers at the middle of pixels.
    pub pixel: [f64; 2],
    /// Index of the frame in the series. `None` when the slice was interpolated between two
    /// images.
    pub frame: Option<usize>,
}

impl SeriesVolume {
    /// `None` outside of the volume.
    pub fn image_at(&self, patient: Vec3) -> Option<OnImage> {
        let voxel = self.grid().to_voxel(patient);
        let dims = self.grid().dims();
        // A little more than the faces of the outermost voxels, for rounding.
        let inside = |i: usize| (-0.5 - 1e-6..=f64::from(dims[i]) - 0.5 + 1e-6).contains(&voxel[i]);
        if !(0..3).all(inside) {
            return None;
        }
        let slice = voxel[2].round().clamp(0.0, f64::from(dims[2]) - 1.0) as u32;
        Some(OnImage {
            slice,
            pixel: [voxel[0], voxel[1]],
            frame: self.frame_of(slice),
        })
    }

    fn frame_of(&self, slice: u32) -> Option<usize> {
        let before = match self.spacing() {
            Spacing::Even => 0,
            Spacing::Resampled { interpolated, .. } => {
                match interpolated.binary_search_by_key(&slice, |s| s.slice) {
                    Ok(_) => return None,
                    Err(before) => before,
                }
            }
        };
        self.source_order().get(slice as usize - before).copied()
    }
}

/// The shortest and the longest distance between a point of one line and a point of another.
/// Each line is given by its ends.
pub fn distances(a: [Vec3; 2], b: [Vec3; 2]) -> [f64; 2] {
    let ends = a.iter().flat_map(|p| b.map(|q| length(sub(q, *p))));
    // The distance grows to both sides of its smallest value, so it is longest at two ends.
    let longest = ends.fold(0.0, f64::max);
    let to_line = |p: Vec3, [from, to]: [Vec3; 2]| {
        let way = sub(to, from);
        let part = dot(sub(p, from), way) / dot(way, way);
        let part = if part.is_finite() {
            part.clamp(0.0, 1.0)
        } else {
            0.0
        };
        along(from, way, part)
    };
    let from_ends = a.map(|p| length(sub(to_line(p, b), p)));
    let to_ends = b.map(|p| length(sub(to_line(p, a), p)));
    let mut shortest = from_ends
        .into_iter()
        .chain(to_ends)
        .fold(f64::INFINITY, f64::min);
    // Or between the ends of both, where the way across is at right angles to both lines.
    let (u, v, w) = (sub(a[1], a[0]), sub(b[1], b[0]), sub(a[0], b[0]));
    let (uu, uv, vv) = (dot(u, u), dot(u, v), dot(v, v));
    let wide = uu * vv - uv * uv;
    if wide > 1e-12 * uu * vv {
        let s = (uv * dot(v, w) - vv * dot(u, w)) / wide;
        let t = (uu * dot(v, w) - uv * dot(u, w)) / wide;
        if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
            shortest = shortest.min(length(sub(along(a[0], u, s), along(b[0], v, t))));
        }
    }
    [shortest, longest]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// By hand, and against all pairs of many points on both lines.
    #[test]
    fn the_range_of_a_length_is_that_of_all_pairs() {
        let near = |a: [f64; 2], b: [f64; 2]| {
            assert!(
                (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9,
                "{a:?} {b:?}"
            );
        };
        let point = |p: Vec3| [p, p];
        near(
            distances(point([0.0; 3]), point([3.0, 4.0, 0.0])),
            [5.0, 5.0],
        );
        // Two lines in the same line of sight, 10 mm beside each other.
        let line = |x: f64, from: f64, to: f64| [[x, from, 0.0], [x, to, 0.0]];
        near(
            distances(line(0.0, 0.0, 24.0), line(10.0, 0.0, 24.0)),
            [10.0, 26.0],
        );
        near(
            distances(line(0.0, 0.0, 0.0), line(6.0, 8.0, 8.0)),
            [10.0, 10.0],
        );
        // Crossing, 7 mm apart.
        let across = [[-3.0, 5.0, 7.0], [9.0, 5.0, 7.0]];
        let far = (81f64 + 361.0 + 49.0).sqrt();
        near(distances(line(0.0, 0.0, 24.0), across), [7.0, far]);
        for (a, b) in [
            (
                [[1.0, 2.0, 3.0], [4.0, -2.0, 9.0]],
                [[8.0, 1.0, 0.0], [2.0, 5.0, 5.0]],
            ),
            (
                [[0.0, 0.0, 0.0], [9.0, 0.0, 1.0]],
                [[4.0, -1.0, 3.0], [5.0, 7.0, 3.0]],
            ),
        ] {
            let on = |l: [Vec3; 2], n: u32| along(l[0], sub(l[1], l[0]), f64::from(n) / 400.0);
            let pairs = (0..=400).flat_map(|i| (0..=400).map(move |k| (i, k)));
            let all = pairs.map(|(i, k)| length(sub(on(a, i), on(b, k))));
            let all = all.fold([f64::MAX, 0.0], |r, d| [r[0].min(d), r[1].max(d)]);
            let found = distances(a, b);
            assert!((found[0] - all[0]).abs() < 1e-2, "{found:?} {all:?}");
            assert!((found[1] - all[1]).abs() < 1e-9, "{found:?} {all:?}");
        }
    }
}
