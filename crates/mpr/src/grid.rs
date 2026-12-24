//! Where the voxels of a volume are in patient space.

use viewer_types::{PlaneGeometry, Vec3, Volume, cross, dot};

use crate::math::{add, along, finite, length, scale, sub, unit};

/// A regular lattice. The slices may be sheared against each other (gantry tilt).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    dims: [u32; 3],
    first: PlaneGeometry,
    step: Vec3,
    /// Rows of the matrix from patient offsets to voxel offsets.
    inverse: [Vec3; 3],
}

impl Grid {
    /// `None` when an axis is empty, a number is not finite, or the axes do not span space.
    pub fn new(dims: [u32; 3], first: PlaneGeometry, step: Vec3) -> Option<Self> {
        let x = scale(first.row_dir, first.col_spacing);
        let y = scale(first.col_dir, first.row_spacing);
        let det = dot(x, cross(y, step));
        let size = length(x) * length(y) * length(step);
        let regular = det.is_finite() && size.is_finite() && det.abs() > 1e-9 * size;
        let positive = first.col_spacing > 0.0 && first.row_spacing > 0.0;
        if dims.contains(&0) || !finite(first.origin) || !regular || !positive {
            return None;
        }
        let inverse = [cross(y, step), cross(step, x), cross(x, y)].map(|v| scale(v, 1.0 / det));
        inverse.iter().all(|v| finite(*v)).then_some(Self {
            dims,
            first,
            step,
            inverse,
        })
    }

    pub fn of(volume: &Volume) -> Option<Self> {
        Self::new(volume.dims, volume.first_slice, volume.slice_step)
    }

    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    pub fn first_slice(&self) -> &PlaneGeometry {
        &self.first
    }

    /// From one slice to the next.
    pub fn slice_step(&self) -> Vec3 {
        self.step
    }

    /// `voxel` is `[column, row, slice]`.
    pub fn to_patient(&self, voxel: Vec3) -> Vec3 {
        let in_slice = self.first.pixel_to_patient(voxel[0], voxel[1]);
        along(in_slice, self.step, voxel[2])
    }

    pub fn to_voxel(&self, patient: Vec3) -> Vec3 {
        let d = sub(patient, self.first.origin);
        self.inverse.map(|row| dot(row, d))
    }

    /// The change of the voxel position for a way through the patient.
    pub fn voxels_along(&self, way: Vec3) -> Vec3 {
        self.inverse.map(|row| dot(row, way))
    }

    /// Middle of the volume.
    pub fn center(&self) -> Vec3 {
        self.to_patient(self.dims.map(|n| (f64::from(n) - 1.0) / 2.0))
    }

    /// Outer corners, half a voxel beyond the centres.
    pub fn corners(&self) -> [Vec3; 8] {
        std::array::from_fn(|corner| {
            self.to_patient(std::array::from_fn(|i| {
                if corner >> i & 1 == 1 {
                    f64::from(self.dims[i]) - 0.5
                } else {
                    -0.5
                }
            }))
        })
    }

    /// The acquisition axes made orthonormal: along the columns, along the rows, and the
    /// slice normal. Right-handed.
    pub fn axes(&self) -> [Vec3; 3] {
        let row = unit(self.first.row_dir);
        let normal = unit(self.first.normal());
        [row, cross(normal, row), normal]
    }

    /// Size of a voxel in a direction, mm. Along the acquisition axes these are the pixel
    /// spacings and the distance between the slice planes, and in between the radius of the
    /// ellipsoid through them.
    pub fn voxel_size_along(&self, direction: Vec3) -> f64 {
        let axes = self.axes();
        let sizes = [
            self.first.col_spacing,
            self.first.row_spacing,
            dot(self.step, axes[2]).abs(),
        ];
        let sum: f64 = (0..3)
            .map(|i| (dot(direction, axes[i]) / sizes[i]).powi(2))
            .sum();
        length(direction) / sum.sqrt()
    }

    /// Smallest of the pixel spacings and the distance between slices, mm.
    pub fn smallest_voxel_side(&self) -> f64 {
        dot(self.step, self.axes()[2])
            .abs()
            .min(self.first.col_spacing)
            .min(self.first.row_spacing)
    }

    /// Length of the longest line through the volume, mm.
    pub(crate) fn diagonal(&self) -> f64 {
        let c = self.corners();
        (0..4)
            .map(|i| length(sub(c[i], c[7 - i])))
            .fold(0.0, f64::max)
    }

    /// The point nearest to `to` on the way from `from`, a point in the volume, that is not
    /// beyond the outermost voxel centres.
    pub(crate) fn clip_move(&self, from: Vec3, to: Vec3) -> Vec3 {
        // In voxels. A crosshair on the edge must be free to move along it.
        const ROUNDING: f64 = 1e-6;
        let (a, b) = (self.to_voxel(from), self.to_voxel(to));
        let mut t: f64 = 1.0;
        for i in 0..3 {
            let (last, d) = (f64::from(self.dims[i]) - 1.0, b[i] - a[i]);
            if b[i] > last + ROUNDING && d > 0.0 {
                t = t.min((last - a[i]) / d);
            } else if b[i] < -ROUNDING && d < 0.0 {
                t = t.min(-a[i] / d);
            }
        }
        if t >= 1.0 {
            to
        } else {
            add(from, scale(sub(to, from), t.max(0.0)))
        }
    }
}
