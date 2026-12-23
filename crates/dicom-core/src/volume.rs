//! Building a volume from parallel slices.

use viewer_types::{Pixels, PlaneGeometry, Vec3, Volume, dot};

use crate::error::DicomError;
use crate::file::DicomFile;
use crate::image::GeometryError;

/// Slices may be this far from an even stack, as a part of the slice step.
/// It allows for rounded positions and still catches one missing slice.
const POSITION_TOLERANCE: f64 = 0.1;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum VolumeError {
    #[error("a volume needs at least two slices, found {0}")]
    TooFewSlices(usize),
    #[error("slice {index} has no usable position: {source}")]
    NoGeometry { index: usize, source: GeometryError },
    #[error("slice {index} differs from the first slice in {what}")]
    Inconsistent { index: usize, what: &'static str },
    #[error("slices {first} and {second} are at the same position")]
    DuplicatePosition { first: usize, second: usize },
    #[error("slice {index} is {offset_mm:.3} mm away from an evenly spaced stack")]
    UnevenSpacing { index: usize, offset_mm: f64 },
    #[error("slice {0} is a colour image")]
    Color(usize),
    #[error("the volume is too large for memory")]
    TooLarge,
    #[error("slice {index}: {source}")]
    Slice { index: usize, source: DicomError },
}

/// Slices in stacking order. The indices refer to the input.
#[derive(Clone, Debug, PartialEq)]
pub struct SliceStack {
    pub order: Vec<usize>,
    /// Patient-space offset between consecutive slices. It points along the
    /// slice normal but need not be parallel to it (gantry tilt).
    pub slice_step: Vec3,
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Order slices along their normal and check that they form an even stack.
pub fn stack_slices(planes: &[PlaneGeometry]) -> Result<SliceStack, VolumeError> {
    let [first, ..] = planes else {
        return Err(VolumeError::TooFewSlices(0));
    };
    if planes.len() < 2 {
        return Err(VolumeError::TooFewSlices(planes.len()));
    }
    for (index, p) in planes.iter().enumerate() {
        let same = |a: f64, b: f64| (a - b).abs() <= 1e-3 * b.abs();
        if !same(p.col_spacing, first.col_spacing) || !same(p.row_spacing, first.row_spacing) {
            let what = "pixel spacing";
            return Err(VolumeError::Inconsistent { index, what });
        }
        // About 0.8 degrees.
        if dot(p.row_dir, first.row_dir) < 0.9999 || dot(p.col_dir, first.col_dir) < 0.9999 {
            let what = "orientation";
            return Err(VolumeError::Inconsistent { index, what });
        }
        if p.origin.iter().any(|v| !v.is_finite()) {
            let what = "position";
            return Err(VolumeError::Inconsistent { index, what });
        }
    }
    let normal = first.normal();
    let height = |i: usize| dot(planes[i].origin, normal);
    let mut order: Vec<usize> = (0..planes.len()).collect();
    order.sort_by(|a, b| height(*a).total_cmp(&height(*b)));
    for pair in order.windows(2) {
        if height(pair[1]) - height(pair[0]) < 1e-3 {
            return Err(VolumeError::DuplicatePosition {
                first: pair[0].min(pair[1]),
                second: pair[0].max(pair[1]),
            });
        }
    }
    let bottom = planes[order[0]].origin;
    let top = planes[order[order.len() - 1]].origin;
    let steps = (order.len() - 1) as f64;
    let slice_step = sub(top, bottom).map(|v| v / steps);
    let limit = POSITION_TOLERANCE * dot(slice_step, slice_step).sqrt();
    for (n, index) in order.iter().copied().enumerate() {
        let ideal: Vec3 = std::array::from_fn(|i| bottom[i] + slice_step[i] * n as f64);
        let off = sub(planes[index].origin, ideal);
        let offset_mm = dot(off, off).sqrt();
        if offset_mm > limit {
            return Err(VolumeError::UnevenSpacing { index, offset_mm });
        }
    }
    Ok(SliceStack { order, slice_step })
}

/// Sort the given frames into a volume, decoding one frame at a time.
///
/// All frames must belong to one stack: split a series by time point, echo or
/// b-value first, or the repeated positions are reported as an error.
pub fn build_volume(slices: &[(&DicomFile, u32)]) -> Result<Volume, VolumeError> {
    let mut planes = Vec::with_capacity(slices.len());
    let mut first = None;
    for (index, (file, frame)) in slices.iter().enumerate() {
        let wrap = |source| VolumeError::Slice { index, source };
        let image = file.image().map_err(wrap)?;
        if image.photometric.is_color() {
            return Err(VolumeError::Color(index));
        }
        let info = file.frame_info(*frame).map_err(wrap)?;
        let geometry = info
            .geometry
            .map_err(|source| VolumeError::NoGeometry { index, source })?;
        planes.push(geometry);

        let reference = file.metadata().frame_of_reference_uid.as_deref();
        let (size, frame_of_reference) =
            *first.get_or_insert(((image.columns, image.rows), reference));
        if (image.columns, image.rows) != size {
            let what = "image size";
            return Err(VolumeError::Inconsistent { index, what });
        }
        if reference != frame_of_reference {
            let what = "frame of reference";
            return Err(VolumeError::Inconsistent { index, what });
        }
    }
    let stack = stack_slices(&planes)?;
    let Some(((width, height), _)) = first else {
        return Err(VolumeError::TooFewSlices(0));
    };
    let depth = u32::try_from(slices.len()).map_err(|_| VolumeError::TooLarge)?;
    let area = width as usize * height as usize;
    let total = area
        .checked_mul(slices.len())
        .ok_or(VolumeError::TooLarge)?;
    let mut voxels: Vec<f32> = Vec::new();
    voxels
        .try_reserve_exact(total)
        .map_err(|_| VolumeError::TooLarge)?;
    for index in stack.order.iter().copied() {
        let (file, frame) = slices[index];
        let frame = file
            .decode_frame(frame)
            .map_err(|source| VolumeError::Slice { index, source })?;
        match frame.pixels {
            Pixels::Gray(values) => voxels.extend_from_slice(&values),
            Pixels::Rgba8(_) => return Err(VolumeError::Color(index)),
        }
    }
    Ok(Volume {
        dims: [width, height, depth],
        voxels: voxels.into(),
        first_slice: planes[stack.order[0]],
        slice_step: stack.slice_step,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(origin: Vec3) -> PlaneGeometry {
        PlaneGeometry {
            origin,
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.5,
            row_spacing: 0.5,
        }
    }

    #[test]
    fn sorts_and_keeps_gantry_tilt() {
        let tilted = |n: f64| plane([0.0, 0.5 * n, 2.0 * n]);
        let stack = stack_slices(&[tilted(2.0), tilted(0.0), tilted(3.0), tilted(1.0)]).unwrap();
        assert_eq!(stack.order, [1, 3, 0, 2]);
        assert_eq!(stack.slice_step, [0.0, 0.5, 2.0]);
    }

    #[test]
    fn finds_a_missing_slice_anywhere() {
        for missing in 1..99 {
            let planes: Vec<_> = (0..100)
                .filter(|n| *n != missing)
                .map(|n| plane([0.0, 0.0, f64::from(n)]))
                .collect();
            let e = stack_slices(&planes).unwrap_err();
            assert!(matches!(e, VolumeError::UnevenSpacing { .. }), "{missing}");
        }
    }

    #[test]
    fn accepts_rounded_positions() {
        let planes: Vec<_> = (0..300)
            .map(|n| plane([0.0, 0.0, (f64::from(n) * 6.25).round() / 10.0]))
            .collect();
        assert!(stack_slices(&planes).is_ok());
    }

    #[test]
    fn rejects_inconsistent_slices() {
        let duplicate = [plane([0.0; 3]), plane([0.0, 0.0, 1.0]), plane([0.0; 3])];
        assert!(matches!(
            stack_slices(&duplicate),
            Err(VolumeError::DuplicatePosition {
                first: 0,
                second: 2
            })
        ));
        let mut turned = plane([0.0, 0.0, 1.0]);
        turned.row_dir = [0.0, 1.0, 0.0];
        turned.col_dir = [-1.0, 0.0, 0.0];
        assert!(matches!(
            stack_slices(&[plane([0.0; 3]), turned]),
            Err(VolumeError::Inconsistent { index: 1, .. })
        ));
        // A sideways jump of one slice.
        let jump = [0.0, 0.0, 5.0, 0.0].iter().enumerate();
        let jump: Vec<_> = jump.map(|(z, x)| plane([*x, 0.0, z as f64])).collect();
        assert!(matches!(
            stack_slices(&jump),
            Err(VolumeError::UnevenSpacing { index: 2, .. })
        ));
        assert!(matches!(
            stack_slices(&[plane([0.0; 3])]),
            Err(VolumeError::TooFewSlices(1))
        ));
    }
}
