//! A volume with fewer voxels, for graphics memory that is short.

use viewer_types::{PlaneGeometry, Volume};

/// Every second voxel of each axis with more than two, after a small blur along that axis, so
/// that fine detail turns grey and does not flicker. Voxel `i` of the result is voxel `2 i`
/// of the original, so what is shown stays at its patient position.
pub fn coarser(volume: &Volume) -> Volume {
    let dims = volume.dims.map(|n| n as usize);
    let halved = dims.map(|n| n > 2);
    let step = halved.map(|h| if h { 2 } else { 1 });
    let new: [usize; 3] = std::array::from_fn(|i| (dims[i] - 1) / step[i] + 1);
    let mut values = volume.voxels.to_vec();
    let mut size = dims;
    for axis in 0..3 {
        if halved[axis] {
            values = along(&values, size, axis, new[axis]);
            size[axis] = new[axis];
        }
    }
    let first = volume.first_slice;
    Volume {
        dims: new.map(|n| n as u32),
        voxels: values.into(),
        first_slice: PlaneGeometry {
            col_spacing: first.col_spacing * step[0] as f64,
            row_spacing: first.row_spacing * step[1] as f64,
            ..first
        },
        slice_step: volume.slice_step.map(|v| v * step[2] as f64),
    }
}

fn along(values: &[f32], size: [usize; 3], axis: usize, count: usize) -> Vec<f32> {
    let stride = match axis {
        0 => 1,
        1 => size[0],
        _ => size[0] * size[1],
    };
    let n = size[axis];
    let mut new = size;
    new[axis] = count;
    let mut out = Vec::with_capacity(new.iter().product());
    for z in 0..new[2] {
        for y in 0..new[1] {
            for x in 0..new[0] {
                let mut at = [x, y, z];
                at[axis] *= 2;
                let i = at[0] + size[0] * (at[1] + size[1] * at[2]);
                let below = if at[axis] > 0 { i - stride } else { i };
                let above = if at[axis] + 1 < n { i + stride } else { i };
                out.push((values[below] + 2.0 * values[i] + values[above]) / 4.0);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_stay_at_their_place() {
        let first = PlaneGeometry {
            origin: [-10.0, 5.0, 3.0],
            row_dir: [0.6, 0.8, 0.0],
            col_dir: [-0.8, 0.6, 0.0],
            col_spacing: 0.7,
            row_spacing: 0.9,
        };
        // Sheared, as with a tilted gantry.
        let step = [0.0, 0.5, 2.0];
        let place = |first: &PlaneGeometry, step: [f64; 3], [x, y, z]: [u32; 3]| {
            let p = first.pixel_to_patient(x.into(), y.into());
            std::array::from_fn::<f64, 3, _>(|i| p[i] + step[i] * f64::from(z))
        };
        let field = |p: [f64; 3]| 3.0 * p[0] - 2.0 * p[1] + 0.5 * p[2];
        let dims = [9, 8, 2];
        let mut voxels = Vec::new();
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    voxels.push(field(place(&first, step, [x, y, z])) as f32);
                }
            }
        }
        let volume = Volume {
            dims,
            voxels: voxels.into(),
            first_slice: first,
            slice_step: step,
        };
        let less = coarser(&volume);
        assert_eq!(less.dims, [5, 4, 2]);
        for z in 0..2 {
            // The outermost ones lean inwards by the blur.
            for y in 1..3 {
                for x in 1..4 {
                    let value = less.voxels[(x + 5 * (y + 4 * z)) as usize];
                    let there = place(&less.first_slice, less.slice_step, [x, y, z]);
                    assert!((f64::from(value) - field(there)).abs() < 1e-4);
                }
            }
        }
    }
}
