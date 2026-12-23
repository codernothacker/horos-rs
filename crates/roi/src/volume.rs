use crate::{Roi, Shape, Spacing, area, fill};
use std::collections::BTreeMap;
use viewer_types::{PlaneGeometry, dot};

/// Slices closer than this are at the same position.
const SAME_POSITION_MM: f64 = 1e-4;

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
    /// Two slices at the same position. For several ROIs on one slice use
    /// [`volume_over_series`].
    SameSlice,
    /// Not finite, or a negative area.
    InvalidValue,
    /// The ROI kind has no area.
    NoArea,
    /// Pixel spacing is missing.
    NoSpacing,
    SlicesNotParallel,
    /// Two ROIs on this slice cover the same pixel.
    Overlap {
        slice: usize,
    },
    /// An ROI is too large to check for overlap.
    TooLarge,
    /// An ROI names a slice that is not in the series.
    NoSuchSlice,
}

impl std::fmt::Display for VolumeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            VolumeError::TooFewSlices => "a volume needs ROIs on at least two slices",
            VolumeError::SameSlice => "two slices with an ROI are at the same position",
            VolumeError::InvalidValue => "a slice position or area is not valid",
            VolumeError::NoArea => "this kind of ROI has no area",
            VolumeError::NoSpacing => "pixel spacing is missing",
            VolumeError::SlicesNotParallel => "the slices are not parallel",
            VolumeError::Overlap { .. } => "ROIs on the same slice overlap",
            VolumeError::TooLarge => "an ROI is too large",
            VolumeError::NoSuchSlice => "an ROI is on a slice that is not in the series",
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
        if gap < SAME_POSITION_MM {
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

/// Volume of all ROIs in a series.
#[derive(Clone, Debug, PartialEq)]
pub struct SeriesVolume {
    pub mm3: f64,
    /// Slices with an ROI.
    pub slices: usize,
    pub rois: usize,
    /// Largest distance between neighbouring slices with an ROI.
    pub max_gap_mm: f64,
    /// Slices without an ROI between the first and the last one that have one, as
    /// indices into the series, in order of position. Their area was interpolated;
    /// tell the user.
    pub missing: Vec<usize>,
}

/// Volume of ROIs over the slices of a series, by the rule of [`volume_from_areas`].
/// Each ROI comes with the index of its slice in `series`, in any order.
///
/// The areas of several ROIs on one slice are added. If two of them share a pixel
/// centre (by the inclusion rule of this crate) the result is an error, since the
/// shared part would count twice; merge them into one brush first. Outlines that
/// overlap by less, along a common edge, are accepted.
///
/// Slices without an ROI that are not parallel to the others, such as a localizer,
/// are ignored.
pub fn volume_over_series(
    series: &[PlaneGeometry],
    rois: &[(usize, &Roi)],
) -> Result<SeriesVolume, VolumeError> {
    let mut by_slice = BTreeMap::<usize, Vec<_>>::new();
    for (slice, roi) in rois {
        by_slice.entry(*slice).or_default().push(roi.outline());
    }
    let first = by_slice.keys().next().ok_or(VolumeError::TooFewSlices)?;
    let normal = series.get(*first).ok_or(VolumeError::NoSuchSlice)?.normal();
    let parallel = |plane: &PlaneGeometry| dot(normal, plane.normal()) >= 0.9999;

    let mut areas = Vec::with_capacity(by_slice.len());
    for (&slice, shapes) in &by_slice {
        let plane = series.get(slice).ok_or(VolumeError::NoSuchSlice)?;
        if !parallel(plane) {
            return Err(VolumeError::SlicesNotParallel);
        }
        let spacing = Spacing::of_plane(plane).ok_or(VolumeError::NoSpacing)?;
        let mut area_mm2 = 0.0;
        for shape in shapes {
            area_mm2 += area(shape, spacing).ok_or(VolumeError::NoArea)?;
        }
        let shapes: Vec<&Shape> = shapes.iter().map(|s| &**s).collect();
        if overlap(&shapes)? {
            return Err(VolumeError::Overlap { slice });
        }
        areas.push(SliceArea {
            position_mm: dot(plane.origin, normal),
            area_mm2,
        });
    }
    let total = volume_from_areas(&areas)?;

    let near = |a: f64, b: f64| (a - b).abs() < SAME_POSITION_MM;
    let (low, high) = areas.iter().fold((f64::MAX, f64::MIN), |(l, h), a| {
        (l.min(a.position_mm), h.max(a.position_mm))
    });
    let mut used: Vec<f64> = areas.iter().map(|a| a.position_mm).collect();
    used.sort_by(f64::total_cmp);
    let mut missing: Vec<(f64, usize)> = series
        .iter()
        .enumerate()
        .filter(|(_, plane)| parallel(plane))
        .map(|(i, plane)| (dot(plane.origin, normal), i))
        .filter(|(at, _)| low < *at && *at < high)
        .filter(|(at, _)| {
            let next = used.partition_point(|u| u < at);
            !used[next.saturating_sub(1)..used.len().min(next + 1)]
                .iter()
                .any(|u| near(*u, *at))
        })
        .collect();
    missing.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Several images at one position (phases, for example) are one missing slice.
    missing.dedup_by(|b, a| near(a.0, b.0));
    Ok(SeriesVolume {
        mm3: total.mm3,
        slices: total.slices,
        rois: rois.len(),
        max_gap_mm: total.max_gap_mm,
        missing: missing.into_iter().map(|(_, i)| i).collect(),
    })
}

/// Most pixels that the overlap check looks at, which needs one bit for each.
const MAX_CHECKED: u64 = 1 << 30;

/// Whether any two shapes share a pixel, also outside the image.
fn overlap(shapes: &[&Shape]) -> Result<bool, VolumeError> {
    if shapes.len() < 2 {
        return Ok(false);
    }
    // Whole-pixel box around each shape: left, top, right, bottom.
    let mut boxes = Vec::with_capacity(shapes.len());
    for shape in shapes {
        let b = match shape {
            Shape::Brush(m) => {
                let (x, y, w, h) = m.bounds();
                let (x, y) = (f64::from(x), f64::from(y));
                [x, y, x + f64::from(w), y + f64::from(h)]
            }
            _ => shape.handles().into_iter().fold(
                [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ],
                |b, p| {
                    [
                        b[0].min(p.x.floor()),
                        b[1].min(p.y.floor()),
                        b[2].max(p.x.ceil() + 1.0),
                        b[3].max(p.y.ceil() + 1.0),
                    ]
                },
            ),
        };
        boxes.push(b);
    }
    let meet =
        |a: &[f64; 4], b: &[f64; 4]| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
    // Only shapes whose boxes meet another box can overlap.
    let candidates: Vec<usize> = (0..shapes.len())
        .filter(|&i| (0..shapes.len()).any(|j| i != j && meet(&boxes[i], &boxes[j])))
        .collect();
    let all = candidates.iter().map(|&i| boxes[i]).reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    let Some([left, top, right, bottom]) = all else {
        return Ok(false);
    };
    let (width, height) = (right - left, bottom - top);
    // Also false for NaN. Brush positions are moved as `i32`.
    let limit = f64::from(i32::MAX / 2);
    if !(width * height <= MAX_CHECKED as f64 && left.abs() < limit && top.abs() < limit) {
        return Err(VolumeError::TooLarge);
    }
    let (width, height) = (width as u32, height as u32);
    let mut bits = vec![0u64; (u64::from(width) * u64::from(height)).div_ceil(64) as usize];
    let mut twice = false;
    for i in candidates {
        let moved = shapes[i].translated(-left, -top);
        fill::for_each_run(&moved, width, height, |row, cols| {
            let start = u64::from(row) * u64::from(width);
            for at in cols.map(|c| start + u64::from(c)) {
                let (word, bit) = (&mut bits[(at / 64) as usize], 1 << (at % 64));
                twice |= *word & bit != 0;
                *word |= bit;
            }
        });
    }
    Ok(twice)
}
