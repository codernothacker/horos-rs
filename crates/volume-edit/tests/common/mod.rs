#![allow(dead_code)]

use std::ops::ControlFlow;
use viewer_types::{PlaneGeometry, Volume};
use viewer_volume_edit::*;

pub struct Random(pub u64);

impl Random {
    pub fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(n)) as u32
    }

    /// From `low` to `high`.
    pub fn real(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * f64::from(self.below(1 << 30)) / f64::from(1 << 30)
    }
}

pub fn go() -> impl FnMut(Progress) -> ControlFlow<()> {
    |_| ControlFlow::Continue(())
}

/// Voxels of 1 mm, the first one at the origin.
pub fn cubes(dims: [u32; 3], value: impl Fn(u32, u32, u32) -> f32) -> Volume {
    let mut voxels = Vec::new();
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                voxels.push(value(x, y, z));
            }
        }
    }
    Volume {
        dims,
        voxels: voxels.into(),
        first_slice: PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        },
        slice_step: [0.0, 0.0, 1.0],
    }
}

/// Unequal voxels on slices that are turned in the patient, with a tilted gantry.
pub fn tilted(dims: [u32; 3], value: impl Fn(u32, u32, u32) -> f32) -> Volume {
    let (s, c) = 0.3f64.sin_cos();
    Volume {
        first_slice: PlaneGeometry {
            origin: [-12.0, 7.0, 30.0],
            row_dir: [c, s, 0.0],
            col_dir: [-s, c, 0.0],
            col_spacing: 0.7,
            row_spacing: 1.1,
        },
        slice_step: [0.4, -0.9, 2.3],
        ..cubes(dims, value)
    }
}

pub fn shown(edit: &VolumeEdit) -> Vec<u8> {
    edit.visible().unwrap()
}

pub fn count(bytes: &[u8]) -> u64 {
    bytes.iter().map(|v| u64::from(*v)).sum()
}
