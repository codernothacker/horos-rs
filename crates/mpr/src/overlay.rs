//! One plane through a volume, to be laid over an image that lies in this plane.

use crate::volume::SeriesVolume;
use viewer_types::{Frame, Pixels, PlaneGeometry};

/// Pixels along an axis.
const MOST: usize = 1024;
/// In voxels: how far the image may turn away from an axis of the volume over its whole size
/// and still count as parallel to it.
const PARALLEL: f64 = 0.02;

/// Columns or rows of the result, in pixels of the image below.
struct Axis {
    first: f64,
    step: f64,
    count: usize,
}

/// The values of a volume in the plane of an image with `size` columns and rows. Only the part
/// that both have. `None` when the plane does not meet the volume there.
///
/// Where the image runs along the axes of the volume, the pixels are at the centres of its
/// voxels, so that linear interpolation between them gives [`SeriesVolume::sample`].
/// Otherwise they are twice as fine as the voxels, and those beside the volume get `outside`.
/// The geometry of the result says where it is.
pub fn slice_for(
    volume: &SeriesVolume,
    plane: &PlaneGeometry,
    size: [u32; 2],
    outside: f32,
) -> Option<Frame> {
    let grid = volume.grid();
    let at = |c, r| grid.to_voxel(plane.pixel_to_patient(c, r));
    let (origin, x, y) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
    let along: [[f64; 3]; 2] = [x, y].map(|v| std::array::from_fn(|i| v[i] - origin[i]));
    let voxel = |p: [f64; 2]| -> [f64; 3] {
        std::array::from_fn(|i| origin[i] + along[0][i] * p[0] + along[1][i] * p[1])
    };
    let [width, height] = size.map(|n| f64::from(n) - 0.5);
    let mut part = vec![[-0.5, -0.5], [width, -0.5], [width, height], [-0.5, height]];
    for i in 0..3 {
        let last = f64::from(grid.dims()[i]) - 0.5;
        part = clip(&part, |p| voxel(p)[i] + 0.5);
        part = clip(&part, |p| last - voxel(p)[i]);
    }
    let bounds = |axis: usize| {
        let all = part.iter().map(|p| p[axis]);
        let low = all.clone().fold(f64::INFINITY, f64::min);
        (low, all.fold(f64::NEG_INFINITY, f64::max))
    };
    let axis = |a: usize| -> Option<Axis> {
        let (low, high) = bounds(a);
        // Also when nothing is left.
        Some(high - low).filter(|size| *size > 1e-9)?;
        let (own, other) = (along[a], along[1 - a]);
        let reach = [f64::from(size[a]), f64::from(size[1 - a])];
        let main = (0..3).max_by(|i, j| own[*i].abs().total_cmp(&own[*j].abs()))?;
        let parallel = other[main].abs() * reach[1] < PARALLEL
            && (0..3).all(|i| i == main || own[i].abs() * reach[0] < PARALLEL);
        if parallel {
            let step = 1.0 / own[main].abs();
            // A place of a centre, whichever.
            let centre = -origin[main] / own[main];
            let from = ((low - centre) / step - 0.5 + 1e-6).ceil();
            let to = ((high - centre) / step + 0.5 - 1e-6).floor();
            let count = (to - from + 1.0).max(1.0);
            if count <= MOST as f64 {
                return Some(Axis {
                    first: centre + from * step,
                    step,
                    count: count as usize,
                });
            }
        }
        let (direction, pixel) = match a {
            0 => (plane.row_dir, plane.col_spacing),
            _ => (plane.col_dir, plane.row_spacing),
        };
        let step = grid.voxel_size_along(direction) / pixel / 2.0;
        let count = ((high - low) / step).ceil().clamp(1.0, MOST as f64);
        let step = (high - low) / count;
        Some(Axis {
            first: low + step / 2.0,
            step,
            count: count as usize,
        })
    };
    let (columns, rows) = (axis(0)?, axis(1)?);
    let place = |a: &Axis, i: usize| a.first + a.step * i as f64;
    let mut values = Vec::with_capacity(columns.count * rows.count);
    for r in 0..rows.count {
        let y = place(&rows, r);
        values.extend((0..columns.count).map(|c| {
            let value = volume.value_at(voxel([place(&columns, c), y]));
            value.map_or(outside, |v| v as f32)
        }));
    }
    let geometry = PlaneGeometry {
        origin: plane.pixel_to_patient(columns.first, rows.first),
        row_dir: plane.row_dir,
        col_dir: plane.col_dir,
        col_spacing: plane.col_spacing * columns.step,
        row_spacing: plane.row_spacing * rows.step,
    };
    Some(Frame {
        width: columns.count as u32,
        height: rows.count as u32,
        pixels: Pixels::Gray(values.into()),
        inverted: volume.inverted(),
        geometry: Some(geometry),
        pixel_spacing: None,
        default_window: None,
        voi_function: volume.voi_function(),
        voi_lut: None,
    })
}

/// The part of a polygon where `side`, which is linear, is not negative.
fn clip(polygon: &[[f64; 2]], side: impl Fn([f64; 2]) -> f64) -> Vec<[f64; 2]> {
    let mut part = Vec::new();
    for (i, a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        let (at_a, at_b) = (side(*a), side(b));
        if at_a >= 0.0 {
            part.push(*a);
        }
        if (at_a >= 0.0) != (at_b >= 0.0) {
            let t = at_a / (at_a - at_b);
            part.push(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t));
        }
    }
    part
}
