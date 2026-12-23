use crate::{Shape, Spacing, area};
use viewer_types::{PlaneGeometry, dot};

/// Area of an ROI on one slice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceArea {
    /// Position along the slice normal, mm. Zero and negative values are valid.
    pub position_mm: f64,
    pub area_mm2: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeEstimate {
    pub mm3: f64,
    pub slices: usize,
    /// Largest distance between neighbouring ROIs. Much more than the slice
    /// interval means slices without an ROI were interpolated over.
    pub max_gap_mm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeError {
    /// At least two slices are needed.
    TooFewSlices,
    /// Two ROIs on the same slice.
    SameSlice,
    /// Not finite, or a negative area.
    InvalidValue,
    /// The ROI kind has no area.
    NoArea,
    /// Pixel spacing is missing.
    NoSpacing,
    SlicesNotParallel,
}

impl std::fmt::Display for VolumeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            VolumeError::TooFewSlices => "a volume needs ROIs on at least two slices",
            VolumeError::SameSlice => "only one ROI per slice is supported",
            VolumeError::InvalidValue => "a slice position or area is not valid",
            VolumeError::NoArea => "this kind of ROI has no area",
            VolumeError::NoSpacing => "pixel spacing is missing",
            VolumeError::SlicesNotParallel => "the slices are not parallel",
        })
    }
}

impl std::error::Error for VolumeError {}

/// Trapezoid rule between the first and last slice, in any input order. Like Horos,
/// it does not add the half slice beyond each end.
///
/// Horos (`ViewerController.m`, `computeVolume:`) uses "previous location is 0" to
/// mean "no previous slice", so an ROI on slice 0 loses the segment from slice 0 to
/// the next ROI. Every segment counts here.
pub fn volume_from_areas(slices: &[SliceArea]) -> Result<VolumeEstimate, VolumeError> {
    if slices
        .iter()
        .any(|s| !s.position_mm.is_finite() || !(0.0..f64::INFINITY).contains(&s.area_mm2))
    {
        return Err(VolumeError::InvalidValue);
    }
    if slices.len() < 2 {
        return Err(VolumeError::TooFewSlices);
    }
    let mut sorted = slices.to_vec();
    sorted.sort_by(|a, b| a.position_mm.total_cmp(&b.position_mm));
    let (mut mm3, mut max_gap_mm) = (0.0, 0.0f64);
    for w in sorted.windows(2) {
        let gap = w[1].position_mm - w[0].position_mm;
        if gap < 1e-4 {
            return Err(VolumeError::SameSlice);
        }
        mm3 += gap * (w[0].area_mm2 + w[1].area_mm2) / 2.0;
        max_gap_mm = max_gap_mm.max(gap);
    }
    Ok(VolumeEstimate {
        mm3,
        slices: slices.len(),
        max_gap_mm,
    })
}

/// Volume from one ROI per slice, using each slice's real position. Distances are
/// measured along the slice normal, which is also correct with gantry tilt.
pub fn volume_from_slices(
    slices: &[(&Shape, PlaneGeometry)],
) -> Result<VolumeEstimate, VolumeError> {
    let Some((_, first)) = slices.first() else {
        return Err(VolumeError::TooFewSlices);
    };
    let normal = first.normal();
    let areas = slices
        .iter()
        .map(|(shape, plane)| {
            if dot(normal, plane.normal()) < 0.9999 {
                return Err(VolumeError::SlicesNotParallel);
            }
            let spacing = Spacing::of_plane(plane).ok_or(VolumeError::NoSpacing)?;
            Ok(SliceArea {
                position_mm: dot(plane.origin, normal),
                area_mm2: area(shape, spacing).ok_or(VolumeError::NoArea)?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    volume_from_areas(&areas)
}
