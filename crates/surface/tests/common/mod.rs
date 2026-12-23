//! Volumes sampled from functions of patient space, so that a wrong axis or
//! handedness in the crate shows.
#![allow(dead_code)]

use viewer_types::{PlaneGeometry, Vec3, Volume};

/// Centre of every test volume in patient space.
pub const CENTRE: Vec3 = [30.0, -45.0, 120.0];

pub fn unit(v: Vec3) -> Vec3 {
    let l = viewer_types::dot(v, v).sqrt();
    v.map(|c| c / l)
}

/// `half` is the half size in mm along the volume axes. `f` gets positions
/// relative to [`CENTRE`].
pub fn volume(
    row_dir: Vec3,
    col_dir: Vec3,
    spacing: [f64; 2],
    slice_step: Vec3,
    half: f64,
    f: impl Fn(Vec3) -> f64,
) -> Volume {
    let steps = [
        row_dir.map(|c| c * spacing[0]),
        col_dir.map(|c| c * spacing[1]),
        slice_step,
    ];
    let count = steps.map(|s| 2 * (half / viewer_types::dot(s, s).sqrt()).ceil() as u32 + 1);
    let at = |p: [f64; 3]| -> Vec3 {
        std::array::from_fn(|i| p[0] * steps[0][i] + p[1] * steps[1][i] + p[2] * steps[2][i])
    };
    let start = at(count.map(|n| -f64::from(n / 2)));
    let mut voxels = Vec::new();
    for z in 0..count[2] {
        for y in 0..count[1] {
            for x in 0..count[0] {
                let d = at([x, y, z].map(f64::from));
                voxels.push(f([0, 1, 2].map(|i| start[i] + d[i])) as f32);
            }
        }
    }
    Volume {
        dims: count,
        voxels: voxels.into(),
        first_slice: PlaneGeometry {
            origin: [0, 1, 2].map(|i| CENTRE[i] + start[i]),
            row_dir,
            col_dir,
            col_spacing: spacing[0],
            row_spacing: spacing[1],
        },
        slice_step,
    }
}

pub fn axial(spacing: f64, half: f64, f: impl Fn(Vec3) -> f64) -> Volume {
    let (x, y) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    volume(x, y, [spacing; 2], [0.0, 0.0, spacing], half, f)
}

/// Oblique, left-handed, non-cubic voxels and a gantry tilt.
pub fn awkward(scale: f64, half: f64, f: impl Fn(Vec3) -> f64) -> Volume {
    let row = unit([0.9, 0.3, -0.2]);
    let col = unit(viewer_types::cross(row, [0.1, 0.2, 1.0]));
    let normal = viewer_types::cross(row, col);
    let step = [0, 1, 2].map(|i| scale * (-1.2 * normal[i] + 0.35 * col[i]));
    volume(row, col, [0.6 * scale, 0.8 * scale], step, half, f)
}

pub fn length(p: Vec3) -> f64 {
    viewer_types::dot(p, p).sqrt()
}

// Distance to the surface in mm, positive inside.

pub fn sphere(r: f64) -> impl Fn(Vec3) -> f64 {
    move |p| r - length(p)
}

pub fn torus(ring: f64, tube: f64) -> impl Fn(Vec3) -> f64 {
    move |p| tube - (p[0].hypot(p[1]) - ring).hypot(p[2])
}

pub fn cuboid(half: Vec3) -> impl Fn(Vec3) -> f64 {
    move |p| {
        let d: Vec3 = std::array::from_fn(|i| p[i].abs() - half[i]);
        let outside = length(d.map(|c| c.max(0.0)));
        -(outside + d[0].max(d[1]).max(d[2]).min(0.0))
    }
}

/// Arms of different length and thickness: 20 mm to +x, 14 to +y, 9 to +z.
/// No turn makes it equal to its mirror image.
pub fn arms(p: Vec3) -> f64 {
    let arm = |axis: usize, length: f64, half: f64| {
        let mut centre = [0.0; 3];
        let mut size = [half; 3];
        centre[axis] = length / 2.0;
        size[axis] = length / 2.0;
        cuboid(size)([0, 1, 2].map(|i| p[i] - centre[i]))
    };
    arm(0, 20.0, 3.0)
        .max(arm(1, 14.0, 2.5))
        .max(arm(2, 9.0, 2.0))
}

/// Repeatable noise in 0..1.
pub struct Noise(pub u64);

impl Noise {
    pub fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ z >> 31) >> 40) as f32 / (1u64 << 24) as f32
    }
}

pub fn noise(dims: [u32; 3], seed: u64) -> Volume {
    let mut n = Noise(seed);
    let count = dims.iter().product::<u32>();
    Volume {
        dims,
        voxels: (0..count).map(|_| n.next()).collect(),
        first_slice: PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.5,
            row_spacing: 0.75,
        },
        slice_step: [0.0, 0.1, 1.0],
    }
}
