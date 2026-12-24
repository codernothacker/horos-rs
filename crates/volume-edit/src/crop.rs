use crate::bits::for_each_bit;
use crate::{EditError, VolumeEdit};
use viewer_types::{Vec3, cross, dot};

/// The box outside of which the picture shows nothing, with the fields of the `CropBox` of
/// `viewer-render`.
///
/// A cut with it leaves alone what lies outside, as the user cannot see that. A voxel counts as
/// seen when a part of it is inside, since the picture then shows that part. For a box at an
/// angle to the voxels some beside its edges, less than a voxel away, count as well.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub center: Vec3,
    /// From the centre to the middle of three sides, in mm. Need not be at right angles.
    pub half_axes: [Vec3; 3],
}

/// Where voxels are between each pair of sides of a [`Crop`], from -1 to 1.
pub(crate) struct Seen {
    first: Vec3,
    steps: [Vec3; 3],
    /// How far from the middle a centre may be.
    reach: Vec3,
}

impl Seen {
    pub fn new(edit: &VolumeEdit, crop: &Crop) -> Result<Self, EditError> {
        let [a, b, c] = crop.half_axes;
        let volume = dot(a, cross(b, c));
        let size = [a, b, c].map(|v| dot(v, v).sqrt()).iter().product::<f64>();
        if !(volume.is_finite() && volume.abs() > 1e-9 * size) {
            return Err(EditError::InvalidCrop);
        }
        let rows = [cross(b, c), cross(c, a), cross(a, b)].map(|row| row.map(|v| v / volume));
        let turned = |v: Vec3| rows.map(|row| dot(row, v));
        let origin = edit.first_slice.origin;
        let first = turned(std::array::from_fn(|i| origin[i] - crop.center[i]));
        let steps = edit.voxel_axes().map(turned);
        // Half a voxel more, but not one that only touches the side.
        let reach = std::array::from_fn(|i| {
            let voxel: f64 = steps.iter().map(|step| step[i].abs()).sum();
            1.0 + voxel * (0.5 - 1e-6)
        });
        if !first.iter().chain(&reach).all(|v| v.is_finite()) {
            return Err(EditError::InvalidCrop);
        }
        Ok(Self {
            first,
            steps,
            reach,
        })
    }

    pub fn holds(&self, voxel: [u32; 3]) -> bool {
        (0..3).all(|i| {
            let along = (0..3).map(|k| f64::from(voxel[k]) * self.steps[k][i]);
            (self.first[i] + along.sum::<f64>()).abs() < self.reach[i]
        })
    }

    /// Removes the voxels of a row that are not seen.
    pub fn limit(&self, width: u32, y: u32, z: u32, row: &mut [u64]) {
        let at = |x: u32| -> Vec3 {
            std::array::from_fn(|i| {
                self.first[i]
                    + f64::from(z) * self.steps[2][i]
                    + f64::from(y) * self.steps[1][i]
                    + f64::from(x) * self.steps[0][i]
            })
        };
        let seen = |p: Vec3| (0..3).all(|i| p[i].abs() < self.reach[i]);
        // A row is a straight line, so mostly its ends are enough.
        let (a, b) = (at(0), at(width - 1));
        if seen(a) && seen(b) {
            return;
        }
        if (0..3).any(|i| a[i].min(b[i]) >= self.reach[i] || a[i].max(b[i]) <= -self.reach[i]) {
            row.fill(0);
            return;
        }
        for (i, word) in row.iter_mut().enumerate() {
            let mut kept = 0;
            for_each_bit(&[*word], |bit| {
                kept |= u64::from(seen(at((i * 64 + bit) as u32))) << bit;
            });
            *word = kept;
        }
    }
}
