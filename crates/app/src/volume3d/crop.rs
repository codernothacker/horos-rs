//! The crop box: a part of the volume along its own columns, rows and slices.

use super::eye::{plus, sub};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use viewer_engine::direction_label;
use viewer_render::{Camera, CropBox};
use viewer_types::Vec3;

/// Pixels that a side of the volume must have on the screen before its handle can be moved.
/// Seen from the end, a small movement would mean anything.
const LEAST: f64 = 24.0;

/// Fractions of the volume, from the outer edge of the first voxel to that of the last.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    /// Switched off it keeps its place.
    pub on: bool,
    low: Vec3,
    high: Vec3,
}

impl Default for Crop {
    fn default() -> Self {
        Self::whole(false)
    }
}

/// One of the six sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Side {
    pub axis: usize,
    /// The one towards the last column, row or slice.
    pub high: bool,
}

impl Side {
    pub const ALL: [Self; 6] = {
        const fn side(axis: usize, high: bool) -> Side {
            Side { axis, high }
        }
        [
            side(0, false),
            side(0, true),
            side(1, false),
            side(1, true),
            side(2, false),
            side(2, true),
        ]
    };
}

impl Crop {
    /// Nothing is cut away yet.
    pub fn whole(on: bool) -> Self {
        Self {
            on,
            low: [0.0; 3],
            high: [1.0; 3],
        }
    }

    pub fn get(&self, side: Side) -> f64 {
        [self.low, self.high][usize::from(side.high)][side.axis]
    }

    /// At least a voxel stays between two sides.
    pub fn set(&mut self, side: Side, to: f64, dims: [u32; 3]) {
        if !to.is_finite() {
            return;
        }
        let i = side.axis;
        let voxel = 1.0 / f64::from(dims[i].max(1));
        if side.high {
            self.high[i] = to.clamp((self.low[i] + voxel).min(1.0), 1.0);
        } else {
            self.low[i] = to.clamp(0.0, (self.high[i] - voxel).max(0.0));
        }
    }

    pub fn is_whole(&self) -> bool {
        self.low == [0.0; 3] && self.high == [1.0; 3]
    }

    /// Something is really cut away.
    pub fn hides(&self) -> bool {
        self.on && !self.is_whole()
    }

    pub fn is_usable(&self) -> bool {
        (0..3).all(|i| 0.0 <= self.low[i] && self.low[i] < self.high[i] && self.high[i] <= 1.0)
    }

    /// Between the second and the third of four boxes, as `number` mixes four numbers. One that
    /// is switched off hides nothing.
    pub fn between(around: [&Self; 4], number: impl Fn([f64; 4]) -> f64) -> Self {
        let all = around.map(|c| if c.on { *c } else { Self::whole(false) });
        Self {
            on: all[1].on || all[2].on,
            low: std::array::from_fn(|i| number(all.map(|c| c.low[i])).clamp(0.0, 1.0)),
            high: std::array::from_fn(|i| number(all.map(|c| c.high[i])).clamp(0.0, 1.0)),
        }
    }

    /// Columns, rows and slices whose middle is inside.
    pub fn voxels(&self, dims: [u32; 3]) -> [Range<u32>; 3] {
        std::array::from_fn(|i| {
            let n = f64::from(dims[i]);
            let from = ((self.low[i] * n - 0.5).ceil().max(0.0) as u32).min(dims[i] - 1);
            let to = (self.high[i] * n - 0.5).floor().max(0.0) as u32 + 1;
            from..to.clamp(from + 1, dims[i])
        })
    }

    /// In patient space, `whole` being the volume.
    pub fn of(&self, whole: &CropBox) -> CropBox {
        let middle: Vec3 = std::array::from_fn(|i| self.low[i] + self.high[i] - 1.0);
        let axes = whole.half_axes;
        CropBox {
            center: (0..3).fold(whole.center, |c, i| plus(c, middle[i], axes[i])),
            half_axes: std::array::from_fn(|i| axes[i].map(|v| v * (self.high[i] - self.low[i]))),
        }
    }

    /// The middle of a side.
    pub fn middle(&self, side: Side, whole: &CropBox) -> Vec3 {
        let cut = self.of(whole);
        let sign = if side.high { 1.0 } else { -1.0 };
        plus(cut.center, sign, cut.half_axes[side.axis])
    }
}

/// The patient direction of a side, for example `L`.
pub fn name(side: Side, whole: &CropBox) -> String {
    let axis = whole.half_axes[side.axis];
    direction_label(if side.high { axis } else { axis.map(|v| -v) })
}

/// All corners. Bit `i` of the number is set on the high side of axis `i`.
pub fn corners(b: &CropBox) -> [Vec3; 8] {
    std::array::from_fn(|n| {
        (0..3).fold(b.center, |c, i| {
            let sign = if n >> i & 1 == 1 { 1.0 } else { -1.0 };
            plus(c, sign, b.half_axes[i])
        })
    })
}

/// Pairs of [`corners`] with an edge between them.
pub fn edges() -> impl Iterator<Item = (usize, usize)> {
    (0..8usize).flat_map(|n| (0..3).map(move |i| (n, n | 1 << i)).filter(|(a, b)| a != b))
}

/// How far the middle of a side moves in the picture, in pixels, when the side goes over the
/// whole volume. `None` when it is seen from its end.
pub fn along(
    crop: &Crop,
    side: Side,
    whole: &CropBox,
    camera: &Camera,
    size: [u32; 2],
) -> Option<[f64; 2]> {
    // A small part of the way, as with a perspective it is not the same everywhere.
    const PART: f64 = 0.01;
    let from = crop.middle(side, whole);
    let to = plus(from, 2.0 * PART, whole.half_axes[side.axis]);
    let [a, b] = [from, to].map(|p| camera.pixel_of(size, p).ok().flatten());
    let (a, b) = (a?, b?);
    let way = [(b[0] - a[0]) / PART, (b[1] - a[1]) / PART];
    (way[0].hypot(way[1]) >= LEAST).then_some(way)
}

/// The part of the volume that a drag of `by` pixels stands for.
pub fn moved(way: [f64; 2], by: [f64; 2]) -> f64 {
    (way[0] * by[0] + way[1] * by[1]) / (way[0] * way[0] + way[1] * way[1])
}

/// Whether a side faces the viewer.
pub fn faces(crop: &Crop, side: Side, whole: &CropBox, camera: &Camera) -> bool {
    let middle = crop.middle(side, whole);
    let out = sub(middle, crop.of(whole).center);
    viewer_types::dot(out, camera.direction) < 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volume3d::eye::{Body, Eye};
    use viewer_render::{ViewFrom, VolumeShape};
    use viewer_types::PlaneGeometry;

    /// 100 x 80 x 50 voxels of 1 x 2 x 3 mm; axial.
    fn whole() -> CropBox {
        CropBox::whole(&VolumeShape {
            dims: [100, 80, 50],
            first_slice: PlaneGeometry {
                origin: [0.0; 3],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: 1.0,
                row_spacing: 2.0,
            },
            slice_step: [0.0, 0.0, 3.0],
        })
    }

    #[test]
    fn fractions_are_places_in_the_patient() {
        let whole = whole();
        let mut crop = Crop::default();
        assert_eq!(crop.of(&whole), whole);
        let side = |axis, high| Side { axis, high };
        crop.set(side(0, false), 0.25, [100, 80, 50]);
        crop.set(side(2, true), 0.5, [100, 80, 50]);
        // Columns from 25 on, whose edge is at 24.5 mm; slices up to 24, up to 73.5 mm.
        let middle = crop.middle(side(0, false), &whole);
        assert!((middle[0] - 24.5).abs() < 1e-9);
        assert!((crop.middle(side(2, true), &whole)[2] - 73.5).abs() < 1e-9);
        let same = CropBox::voxels(
            &VolumeShape {
                dims: [100, 80, 50],
                first_slice: PlaneGeometry {
                    origin: [0.0; 3],
                    row_dir: [1.0, 0.0, 0.0],
                    col_dir: [0.0, 1.0, 0.0],
                    col_spacing: 1.0,
                    row_spacing: 2.0,
                },
                slice_step: [0.0, 0.0, 3.0],
            },
            [25, 0, 0],
            [99, 79, 24],
        );
        for (a, b) in corners(&crop.of(&whole)).iter().zip(corners(&same)) {
            assert!(sub(*a, b).iter().all(|v| v.abs() < 1e-9));
        }
        assert_eq!(name(side(0, false), &whole), "R");
        assert_eq!(name(side(1, true), &whole), "P");
        assert_eq!(name(side(2, true), &whole), "H");
        assert_eq!(edges().count(), 12);
    }

    #[test]
    fn sides_never_cross() {
        let mut crop = Crop::default();
        let (low, high) = (
            Side {
                axis: 1,
                high: false,
            },
            Side {
                axis: 1,
                high: true,
            },
        );
        crop.set(low, 5.0, [100, 80, 50]);
        assert!((crop.get(low) - (1.0 - 1.0 / 80.0)).abs() < 1e-12);
        crop.set(high, -1.0, [100, 80, 50]);
        crop.set(high, f64::NAN, [100, 80, 50]);
        assert!(crop.is_usable());
        crop.set(low, 0.1, [100, 80, 50]);
        assert!(!crop.hides(), "switched off");
        crop.on = true;
        assert!(crop.hides());
    }

    /// The handle stays under the pointer.
    #[test]
    fn handles_follow_the_pointer() {
        let whole = whole();
        let body = Body::of(&whole);
        let size = [640, 480];
        let mut eye = Eye::new(&body);
        eye.turn([50.0, 30.0], &body, size);
        let camera = eye.camera(&body, size);
        let side = Side {
            axis: 0,
            high: true,
        };
        let mut crop = Crop::default();
        let at = |crop: &Crop| {
            let p = crop.middle(side, &whole);
            camera.pixel_of(size, p).unwrap().unwrap()
        };
        let before = at(&crop);
        let way = along(&crop, side, &whole, &camera, size).unwrap();
        // A fifth of the volume against the axis.
        let by = way.map(|v| -0.2 * v);
        let to = crop.get(side) + moved(way, by);
        assert!((to - 0.8).abs() < 1e-9);
        crop.set(side, to, [100, 80, 50]);
        let after = at(&crop);
        for i in 0..2 {
            assert!((after[i] - before[i] - by[i]).abs() < 1e-6);
        }
        // From the front the sides in front and behind cannot be moved.
        eye.look_from(ViewFrom::Anterior, &body);
        let camera = eye.camera(&body, size);
        let front = Side {
            axis: 1,
            high: false,
        };
        assert_eq!(along(&crop, front, &whole, &camera, size), None);
        assert!(faces(&crop, front, &whole, &camera));
    }
}
