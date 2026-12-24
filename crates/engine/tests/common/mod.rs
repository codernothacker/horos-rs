#![allow(dead_code)]

use viewer_engine::*;
use viewer_types::{PlaneGeometry, Vec3, VoiFunction, Window, cross, dot};

/// Small repeatable generator (xorshift), for property-style tests.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed * 0x9E37_79B9 + 1)
    }

    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, low: f64, high: f64) -> f64 {
        low + self.unit() * (high - low)
    }

    pub fn flag(&mut self) -> bool {
        self.unit() < 0.5
    }

    pub fn direction(&mut self) -> Vec3 {
        loop {
            let v: Vec3 = std::array::from_fn(|_| self.range(-1.0, 1.0));
            let length = dot(v, v).sqrt();
            if (0.1..1.0).contains(&length) {
                return v.map(|x| x / length);
            }
        }
    }

    pub fn slice(&mut self) -> Slice {
        let row_dir = self.direction();
        let col_dir = loop {
            let c = cross(row_dir, self.direction());
            let length = dot(c, c).sqrt();
            if length > 0.1 {
                break c.map(|x| x / length);
            }
        };
        let size = [
            self.range(20.0, 300.0) as u32,
            self.range(20.0, 300.0) as u32,
        ];
        Slice {
            plane: PlaneGeometry {
                origin: std::array::from_fn(|_| self.range(-80.0, 80.0)),
                row_dir,
                col_dir,
                col_spacing: self.range(0.2, 3.0),
                row_spacing: self.range(0.2, 3.0),
            },
            size,
            thickness: None,
        }
    }
}

pub fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} != {b}");
}

pub fn close2(a: [f64; 2], b: [f64; 2]) {
    close(a[0], b[0]);
    close(a[1], b[1]);
}

pub const AXIAL: (Vec3, Vec3) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
pub const CORONAL: (Vec3, Vec3) = ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
pub const SAGITTAL: (Vec3, Vec3) = ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]);

pub fn slice(origin: Vec3, (row_dir, col_dir): (Vec3, Vec3), size: [u32; 2], mm: f64) -> Slice {
    Slice {
        plane: PlaneGeometry {
            origin,
            row_dir,
            col_dir,
            col_spacing: mm,
            row_spacing: mm,
        },
        size,
        thickness: None,
    }
}

pub fn series(slices: Vec<Slice>) -> SeriesGeometry {
    SeriesGeometry {
        study_uid: Some("study".into()),
        frame_of_reference_uid: Some("space".into()),
        slices: slices.into_iter().map(Some).collect(),
    }
}

/// `n` axial slices of 100 x 100 mm, `step` mm apart from `z`.
pub fn axial(n: usize, z: f64, step: f64) -> SeriesGeometry {
    let at = |i: usize| slice([0.0, 0.0, z + step * i as f64], AXIAL, [100, 100], 1.0);
    series((0..n).map(at).collect())
}

pub fn image(size: [u32; 2]) -> ImageInfo {
    ImageInfo {
        size,
        pixel_aspect: 1.0,
        window: Some(Window {
            center: 40.0,
            width: 400.0,
        }),
        function: VoiFunction::Linear,
        lut_range: None,
        range: Some([-1000.0, 3000.0]),
        usual: None,
        fractional: false,
    }
}
