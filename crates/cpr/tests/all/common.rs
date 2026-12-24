use std::f64::consts::PI;
use std::sync::Arc;

use viewer_cpr::*;
use viewer_mpr::SlabMode;
use viewer_types::{PlaneGeometry, Vec3, Volume};

pub fn add(a: Vec3, b: Vec3, k: f64) -> Vec3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

pub fn unit(a: Vec3) -> Vec3 {
    let l = norm(a);
    a.map(|v| v / l)
}

pub fn distance(a: Vec3, b: Vec3) -> f64 {
    norm(add(a, b, -1.0))
}

/// Angle between two unit vectors, exact for small ones too.
pub fn angle(a: Vec3, b: Vec3) -> f64 {
    norm(cross(a, b)).atan2(dot(a, b))
}

/// `r(t) = center + (a cos t, a sin t, b t)` for `t` in `0..=end`.
#[derive(Clone, Copy)]
pub struct Helix {
    pub center: Vec3,
    pub a: f64,
    pub b: f64,
    pub end: f64,
}

/// A vessel with a pitch of 40 mm, one and a quarter turns.
pub const HELIX: Helix = Helix {
    center: [12.0, -30.0, 80.0],
    a: 20.0,
    b: 40.0 / (2.0 * PI),
    end: 2.5 * PI,
};

/// An arc of a circle with a radius of 30 mm, two fifths of a turn.
pub const ARC: Helix = Helix {
    center: [5.0, 5.0, -40.0],
    a: 30.0,
    b: 0.0,
    end: 0.8 * PI,
};

impl Helix {
    pub fn point(&self, t: f64) -> Vec3 {
        add(
            self.center,
            [self.a * t.cos(), self.a * t.sin(), self.b * t],
            1.0,
        )
    }

    /// Length per radian.
    pub fn speed(&self) -> f64 {
        self.a.hypot(self.b)
    }

    pub fn length(&self) -> f64 {
        self.speed() * self.end
    }

    pub fn tangent(&self, t: f64) -> Vec3 {
        [-self.a * t.sin(), self.a * t.cos(), self.b].map(|v| v / self.speed())
    }

    /// Points towards the axis.
    pub fn normal(&self, t: f64) -> Vec3 {
        [-t.cos(), -t.sin(), 0.0]
    }

    /// Tangent x normal, by hand.
    pub fn binormal(&self, t: f64) -> Vec3 {
        [self.b * t.sin(), -self.b * t.cos(), self.a].map(|v| v / self.speed())
    }

    pub fn points(&self, count: usize) -> Vec<Vec3> {
        (0..count)
            .map(|i| self.point(self.end * i as f64 / (count - 1) as f64))
            .collect()
    }

    /// Parameter of the nearest point of the helix, which goes on beyond its ends, and the
    /// distance to it. Tries 24 starts per turn.
    pub fn nearest(&self, p: Vec3) -> (f64, f64) {
        let q = add(p, self.center, -1.0);
        let square = |t: f64| {
            (q[0] - self.a * t.cos()).powi(2)
                + (q[1] - self.a * t.sin()).powi(2)
                + (q[2] - self.b * t).powi(2)
        };
        let step = PI / 12.0;
        let first = (-1.0 / step) as i32;
        let last = ((self.end + 1.0) / step) as i32;
        let mut t = (first..=last)
            .map(|i| f64::from(i) * step)
            .min_by(|a, b| square(*a).total_cmp(&square(*b)))
            .unwrap();
        for _ in 0..8 {
            let (s, c) = t.sin_cos();
            let slope = self.a * (q[0] * s - q[1] * c) - self.b * (q[2] - self.b * t);
            let bend = self.a * (q[0] * c + q[1] * s) + self.b * self.b;
            t -= (slope / bend).clamp(-step, step);
        }
        (t, square(t).sqrt())
    }
}

pub const TISSUE: f64 = 50.0;
pub const LUMEN: f64 = 350.0;

/// The value at a distance from the middle of a tube: half between lumen and tissue at the
/// radius, with an edge 3 mm wide, so that the interpolation between voxels keeps the place of
/// that value.
pub fn tube(radius: f64, from_axis: f64) -> f64 {
    let part = (0.5 + (radius - from_axis) / 3.0).clamp(0.0, 1.0);
    TISSUE + (LUMEN - TISSUE) * part
}

/// Columns, rows and slices of a tilted acquisition: unequal voxels, turned slices, and a
/// slice step that is not at a right angle to them. It reaches at least `reach` to all sides
/// of `middle`.
pub fn tilted(middle: Vec3, reach: Vec3, value: impl Fn(Vec3) -> f64 + Sync) -> Volume {
    let row_dir = unit([1.0, 0.12, -0.05]);
    let normal = unit(cross(row_dir, [-0.1, 1.0, 0.2]));
    let col_dir = cross(normal, row_dir);
    let (columns, rows, slices) = (0.7, 0.8, 1.1);
    let step = add(normal.map(|v| v * slices), col_dir, 0.25);
    // Room for the tilt.
    let count = |mm: f64, size: f64| (2.0 * (mm + 0.3 * norm(reach)) / size).ceil() as u32;
    let dims = [
        count(reach[0], columns),
        count(reach[1], rows),
        count(reach[2], slices),
    ];
    let half = dims.map(|n| (f64::from(n) - 1.0) / 2.0);
    let mut origin = add(middle, row_dir, -half[0] * columns);
    origin = add(origin, col_dir, -half[1] * rows);
    origin = add(origin, step, -half[2]);
    let first_slice = PlaneGeometry {
        origin,
        row_dir,
        col_dir,
        col_spacing: columns,
        row_spacing: rows,
    };
    fill(dims, first_slice, step, value)
}

pub fn fill(
    dims: [u32; 3],
    first_slice: PlaneGeometry,
    slice_step: Vec3,
    value: impl Fn(Vec3) -> f64 + Sync,
) -> Volume {
    let [nx, ny, nz] = dims.map(|n| n as usize);
    let mut voxels = vec![0.0f32; nx * ny * nz];
    std::thread::scope(|scope| {
        for (z, slice) in voxels.chunks_mut(nx * ny).enumerate() {
            let (value, g) = (&value, &first_slice);
            scope.spawn(move || {
                for (i, v) in slice.iter_mut().enumerate() {
                    let mut p = add(g.origin, g.row_dir, (i % nx) as f64 * g.col_spacing);
                    p = add(p, g.col_dir, (i / nx) as f64 * g.row_spacing);
                    *v = value(add(p, slice_step, z as f64)) as f32;
                }
            });
        }
    });
    Volume {
        dims,
        voxels: voxels.into(),
        first_slice,
        slice_step,
    }
}

pub fn helix_volume(helix: Helix, radius: f64) -> Volume {
    let height = helix.b * helix.end / 2.0;
    let middle = add(helix.center, [0.0, 0.0, height], 1.0);
    let reach = helix.a + radius + 3.0;
    tilted(middle, [reach, reach, height + radius + 3.0], |p| {
        tube(radius, helix.nearest(p).1)
    })
}

pub fn path(points: &[Vec3], reference: Vec3) -> Arc<Path> {
    Arc::new(Path::new(points, Some(reference)).unwrap())
}

pub const THIN: CurvedSlab = CurvedSlab {
    mode: SlabMode::Mean,
    thickness: 0.0,
};

pub fn straightened(path: &Arc<Path>, pixel_mm: f64, width_mm: f64, turn: f64) -> Straightened {
    Straightened::new(
        Arc::clone(path),
        StraightenedOptions {
            pixel_mm,
            width_mm,
            turn,
            slab: THIN,
        },
    )
    .unwrap()
}

pub fn image<V: CurvedView + Clone>(view: &V, volume: &Volume) -> CurvedImage<V> {
    compute(view, volume, -1000.0, &|| false).unwrap()
}

/// The columns where a row falls to the value halfway between lumen and tissue, going to both
/// sides from `middle`.
pub fn edges<V: CurvedView>(image: &CurvedImage<V>, row: u32, middle: f64) -> [f64; 2] {
    let half = (TISSUE + LUMEN) / 2.0;
    [-1i64, 1].map(|side| {
        let mut column = middle.round() as i64;
        let value = |c: i64| f64::from(image.value(c as u32, row).unwrap());
        assert!(value(column) > half, "row {row} does not start in the tube");
        while value(column + side) >= half {
            column += side;
        }
        let (a, b) = (value(column), value(column + side));
        column as f64 + side as f64 * (a - half) / (a - b)
    })
}

/// Repeatable random numbers.
pub struct Random(pub u64);

impl Random {
    pub fn bits(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn within(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * (self.bits() >> 11) as f64 / (1u64 << 53) as f64
    }
}
