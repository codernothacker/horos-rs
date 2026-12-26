//! From the frames of a series to a volume, or to a reason why there is none.

use std::fmt;
use std::sync::Arc;

use viewer_dicom_core::{VolumeError, stack_slices};
use viewer_engine::{
    CancelToken, FrameHeader, LoadError, LoadedFrame, PixelUnit, SeriesGeometry, WindowPreset,
    usual_range,
};
use viewer_types::slab::{Projection, Samples, SlabLine, straight_axis};
use viewer_types::{Pixels, PlaneGeometry, Vec3, VoiFunction, Volume, Window, dot};

use crate::grid::Grid;
use crate::job::Progress;
use crate::math::{along, finite, length, scale, sub, unit};
use crate::source::Frames;
use crate::view::SlabMode;

/// How far a slice may be from its place in the volume, as a part of the slice step. The
/// same as in [`stack_slices`].
pub(crate) const POSITION_TOLERANCE: f64 = 0.1;
/// Slices whose planes are closer than this are at the same position, mm. The same as in
/// [`stack_slices`].
pub(crate) const SAME_POSITION: f64 = 1e-3;
/// How far the corners of a slice may be from where the first slice has them, relative to
/// the origin, as a part of the smaller pixel spacing.
const CORNER_TOLERANCE: f64 = 0.5;
/// The smallest gap is divided by at most this number to find a step that fits all gaps.
const MAX_DIVISIONS: u32 = 4;
/// Differences between step and thickness that come from rounding in the file, as a part of
/// the thickness.
const THICKNESS_ROUNDING: f64 = 1e-3;

#[derive(Clone, Debug, PartialEq)]
pub struct BuildOptions {
    /// Limit for the volume and the slices held while it is built, in bytes.
    pub max_bytes: u64,
    /// In an uneven stack, no gap may be more than this many times the smallest one.
    pub max_gap_ratio: f64,
    /// In an uneven stack, no gap may be larger, mm.
    pub max_gap_mm: f64,
    /// Takes the place of values that are not finite. `None` is the smallest finite value of
    /// the volume.
    pub fill: Option<f32>,
}

impl Default for BuildOptions {
    /// 2 GiB, 4 times, 20 mm, smallest value.
    fn default() -> Self {
        Self {
            max_bytes: 2 << 30,
            max_gap_ratio: 4.0,
            max_gap_mm: 20.0,
            fill: None,
        }
    }
}

/// Why there is no volume. The texts are for the user. Frames are zero-based indices into
/// the series, and one-based in the texts.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    #[error("Cancelled.")]
    Cancelled,
    #[error("The reconstruction failed unexpectedly.")]
    Panicked,
    #[error("The system could not start another thread.")]
    NoThread,
    #[error("A reconstruction needs at least two slices; this series has {0}.")]
    TooFewSlices(usize),
    #[error("Colour images cannot be reconstructed (image {}).", .frame + 1)]
    Color { frame: usize },
    #[error("Image {} has no usable position, orientation or pixel spacing.", .frame + 1)]
    NoGeometry { frame: usize },
    #[error(
        "The pixel size of image {} was calibrated by hand, so it does not fit its position. Go \
         back to the size of the file (ROI menu, Calibrate Resolution) for this.", .frame + 1
    )]
    ByHand { frame: usize },
    #[error("Image {} differs from the others in {what}, so the series is not one stack.", .frame + 1)]
    Mixed { frame: usize, what: &'static str },
    #[error(
        "Images {} and {} are at the same position. The series may hold several phases, echoes \
         or repetitions; open it as a time series or split it.", .first + 1, .second + 1
    )]
    RepeatedPosition { first: usize, second: usize },
    #[error("Image {} is shifted sideways by {offset_mm:.1} mm against the stack.", .frame + 1)]
    NotAligned { frame: usize, offset_mm: f64 },
    #[error(
        "The gaps between slices are too uneven: {smallest_mm:.2} to {largest_mm:.2} mm, the \
         largest between images {} and {}.", .between[0] + 1, .between[1] + 1
    )]
    GapTooLarge {
        smallest_mm: f64,
        largest_mm: f64,
        /// Frames on both sides of the largest gap.
        between: [usize; 2],
    },
    #[error("The volume needs {} MB, and the limit is {} MB.", .needed >> 20, .limit >> 20)]
    TooLarge { needed: u64, limit: u64 },
    #[error("There is not enough free memory for a volume of {} MB.", .needed >> 20)]
    OutOfMemory { needed: u64 },
    #[error("The images hold no usable values.")]
    NoValues,
    #[error("Image {} could not be read: {error}", .frame + 1)]
    Frame { frame: usize, error: LoadError },
}

/// Something the reader must know about a volume that was built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Warning {
    Resampled {
        smallest_mm: f64,
        largest_mm: f64,
        step_mm: f64,
        interpolated: usize,
        slices: usize,
    },
    /// The slices do not touch, so all that lies between them is interpolated.
    GapsBetweenSlices {
        step_mm: f64,
        thickness_mm: f64,
    },
    /// Not all images tell their slice thickness, so there may be gaps between them.
    UnknownThickness {
        step_mm: f64,
    },
    Replaced(Replaced),
    /// The factor to SUV is not the same for all slices, so there is none for the volume.
    NoCommonSuvFactor,
    /// Somebody has replaced pixel values.
    ChangedValues {
        images: usize,
        slices: usize,
    },
    /// Which way the images lie in the patient is only a guess.
    UnknownSides,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resampled {
                smallest_mm,
                largest_mm,
                step_mm,
                interpolated,
                slices,
            } => write!(
                f,
                "Uneven slices ({smallest_mm:.2} to {largest_mm:.2} mm apart), resampled every \
                 {step_mm:.2} mm: {interpolated} of {slices} slices are interpolated."
            ),
            Self::GapsBetweenSlices {
                step_mm,
                thickness_mm,
            } => write!(
                f,
                "Slices of {thickness_mm:.2} mm are {step_mm:.2} mm apart: what lies between \
                 them was not imaged."
            ),
            Self::UnknownThickness { step_mm } => write!(
                f,
                "Slices are {step_mm:.2} mm apart and their thickness is not known: there may be \
                 parts between them that were not imaged."
            ),
            Self::Replaced(r) => write!(
                f,
                "{} values that are not numbers are shown as {}.",
                r.count, r.value
            ),
            Self::NoCommonSuvFactor => {
                write!(f, "SUV is not available: its factor varies between slices.")
            }
            Self::UnknownSides => write!(
                f,
                "The sides of the patient are not known. The letters are only a guess."
            ),
            Self::ChangedValues { images, slices } => write!(
                f,
                "Pixel values changed by hand in {images} of {slices} images. This is not what \
                 was acquired."
            ),
        }
    }
}

/// Voxels that were not finite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Replaced {
    pub count: u64,
    /// What they are now.
    pub value: f32,
}

/// A slice of the volume that is not a frame of the series.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InterpolatedSlice {
    /// Index in the volume.
    pub slice: u32,
    /// Patient position of its first pixel.
    pub position: Vec3,
    /// Distance from the first slice along the normal, mm.
    pub height_mm: f64,
    /// The frames below and above it.
    pub between: [usize; 2],
    /// Weight of the second one.
    pub weight: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Spacing {
    /// Each slice of the volume is a frame, at most a tenth of the step from its place.
    Even,
    /// The slices were uneven and are resampled along the normal.
    Resampled {
        smallest_mm: f64,
        largest_mm: f64,
        /// In the order of the volume.
        interpolated: Vec<InterpolatedSlice>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Content {
    /// Position in the stacking order.
    Stored(usize),
    /// Between this position and the next one, with the weight of the next one.
    Between(usize, f64),
}

/// What a volume will look like, decided from the headers alone.
#[derive(Clone, Debug, PartialEq)]
pub struct StackPlan {
    grid: Grid,
    /// Frames from the first slice to the last.
    order: Vec<usize>,
    /// Of these frames.
    planes: Vec<PlaneGeometry>,
    contents: Vec<Content>,
    spacing: Spacing,
    /// Largest distance of a frame that is used as it is from its place, mm.
    max_offset_mm: f64,
    unit: PixelUnit,
    suv_factor: Option<f64>,
    warnings: Vec<Warning>,
}

fn mixed(frame: usize, what: &'static str) -> BuildError {
    BuildError::Mixed { frame, what }
}

/// Checks that the frames have equal, parallel planes in one space, and returns the planes.
pub(crate) fn check_parallel(
    headers: &[Arc<FrameHeader>],
    frames: &[usize],
) -> Result<Vec<PlaneGeometry>, BuildError> {
    let mut planes: Vec<PlaneGeometry> = Vec::with_capacity(frames.len());
    let header = |frame: usize| headers.get(frame).ok_or(BuildError::NoGeometry { frame });
    let Some(first) = frames.first() else {
        return Err(BuildError::TooFewSlices(0));
    };
    let reference = header(*first)?;
    // Before anything else, because colour is the better reason when there is no position.
    for &frame in frames {
        if header(frame)?.color {
            return Err(BuildError::Color { frame });
        }
    }
    for &frame in frames {
        let h = header(frame)?;
        if h.by_hand {
            return Err(BuildError::ByHand { frame });
        }
        let plane = h.geometry.ok_or(BuildError::NoGeometry { frame })?;
        // The numbers come from a file, by way of a source that is not known here.
        let is_unit = |v: Vec3| (length(v) - 1.0).abs() < 1e-3;
        if !(finite(plane.origin)
            && is_unit(plane.row_dir)
            && is_unit(plane.col_dir)
            && dot(plane.row_dir, plane.col_dir).abs() < 0.02
            && plane.col_spacing > 0.0
            && plane.row_spacing > 0.0
            && plane.col_spacing.is_finite()
            && plane.row_spacing.is_finite()
            && h.width > 0
            && h.height > 0)
        {
            return Err(BuildError::NoGeometry { frame });
        }
        let first = planes.first().copied().unwrap_or(plane);
        if (h.width, h.height) != (reference.width, reference.height) {
            return Err(mixed(frame, "size"));
        }
        if h.file.study_uid != reference.file.study_uid {
            return Err(mixed(frame, "study"));
        }
        if h.file.frame_of_reference_uid != reference.file.frame_of_reference_uid {
            return Err(mixed(frame, "frame of reference"));
        }
        if h.unit != reference.unit {
            return Err(mixed(frame, "unit"));
        }
        let (c, r) = (f64::from(h.width) - 1.0, f64::from(h.height) - 1.0);
        let limit = CORNER_TOLERANCE * first.col_spacing.min(first.row_spacing);
        for (c, r) in [(c, 0.0), (0.0, r), (c, r)] {
            let corner = |p: &PlaneGeometry| sub(p.pixel_to_patient(c, r), p.origin);
            if length(sub(corner(&plane), corner(&first))) > limit {
                let turned = length(sub(plane.row_dir, first.row_dir)) > 1e-4
                    || length(sub(plane.col_dir, first.col_dir)) > 1e-4;
                let what = if turned {
                    "orientation"
                } else {
                    "pixel spacing"
                };
                return Err(mixed(frame, what));
            }
        }
        planes.push(plane);
    }
    Ok(planes)
}

impl StackPlan {
    /// Decides how the given frames make a volume. `headers` are those of the whole series.
    pub fn new(
        headers: &[Arc<FrameHeader>],
        frames: &[usize],
        options: &BuildOptions,
    ) -> Result<Self, BuildError> {
        if frames.len() < 2 {
            return Err(BuildError::TooFewSlices(frames.len()));
        }
        let planes = check_parallel(headers, frames)?;
        let reference = &headers[frames[0]];
        let size = [reference.width, reference.height];
        let area = u64::from(size[0]) * u64::from(size[1]);
        // The volume and the two slices around the current position.
        let check_size = |slices: usize| {
            let needed = area
                .saturating_mul(4)
                .saturating_mul((slices as u64).saturating_add(2));
            if needed > options.max_bytes || u32::try_from(slices).is_err() {
                let limit = options.max_bytes;
                return Err(BuildError::TooLarge { needed, limit });
            }
            Ok(())
        };

        let normal = unit(planes[0].normal());
        let (order, step, contents, spacing) = match stack_slices(&planes) {
            Ok(stack) => {
                check_size(frames.len())?;
                let contents = (0..frames.len()).map(Content::Stored).collect();
                (stack.order, stack.slice_step, contents, Spacing::Even)
            }
            Err(VolumeError::UnevenSpacing { .. }) => {
                check_size(frames.len())?;
                let uneven = Uneven::new(&planes, normal, frames)?;
                let slices = uneven.slices(options)?;
                check_size(slices)?;
                let (step, contents, spacing) = uneven.resample(slices, frames);
                (uneven.order, step, contents, spacing)
            }
            // Several volumes, of which one can fit where all together would not.
            Err(VolumeError::DuplicatePosition { first, second }) => {
                let (first, second) = (frames[first], frames[second]);
                return Err(BuildError::RepeatedPosition { first, second });
            }
            Err(VolumeError::Inconsistent { index, what }) => {
                return Err(mixed(frames[index], what));
            }
            Err(VolumeError::TooFewSlices(n)) => return Err(BuildError::TooFewSlices(n)),
            Err(_) => return Err(BuildError::NoGeometry { frame: frames[0] }),
        };
        let first = planes[order[0]];
        let depth = u32::try_from(contents.len()).unwrap_or(u32::MAX);
        let grid = Grid::new([size[0], size[1], depth], first, step)
            .ok_or(BuildError::NoGeometry { frame: frames[0] })?;

        let mut max_offset_mm: f64 = 0.0;
        for (k, content) in contents.iter().enumerate() {
            if let Content::Stored(i) = content {
                let place = along(first.origin, step, k as f64);
                let offset = length(sub(planes[order[*i]].origin, place));
                max_offset_mm = max_offset_mm.max(offset);
            }
        }

        let mut warnings = Vec::new();
        let images = frames.iter().filter(|f| headers[**f].changed).count();
        if images > 0 {
            let slices = frames.len();
            warnings.push(Warning::ChangedValues { images, slices });
        }
        if frames.iter().any(|f| headers[*f].file.sides_unknown) {
            warnings.push(Warning::UnknownSides);
        }
        if let Spacing::Resampled {
            smallest_mm,
            largest_mm,
            interpolated,
        } = &spacing
        {
            warnings.push(Warning::Resampled {
                smallest_mm: *smallest_mm,
                largest_mm: *largest_mm,
                step_mm: dot(step, normal),
                interpolated: interpolated.len(),
                slices: contents.len(),
            });
        }
        let thickness = |frame: &usize| {
            let known = |t: &f64| t.is_finite() && *t > 0.0;
            headers[*frame].slice_thickness.filter(known)
        };
        let step_mm = dot(step, normal);
        if let Some(thickness_mm) = frames.iter().filter_map(thickness).reduce(f64::min)
            && step_mm > thickness_mm * (1.0 + THICKNESS_ROUNDING)
        {
            warnings.push(Warning::GapsBetweenSlices {
                step_mm,
                thickness_mm,
            });
        }
        if frames.iter().any(|f| thickness(f).is_none()) {
            warnings.push(Warning::UnknownThickness { step_mm });
        }
        let suv_factor = reference.suv_factor;
        let same = |frame: &usize| match (headers[*frame].suv_factor, suv_factor) {
            (Some(a), Some(b)) => (a - b).abs() <= 1e-6 * b.abs(),
            (a, b) => a == b,
        };
        let suv_common = frames.iter().all(same);
        if !suv_common {
            warnings.push(Warning::NoCommonSuvFactor);
        }
        Ok(Self {
            grid,
            planes: order.iter().map(|i| planes[*i]).collect(),
            order: order.into_iter().map(|i| frames[i]).collect(),
            contents,
            spacing,
            max_offset_mm,
            unit: reference.unit.clone(),
            suv_factor: suv_factor.filter(|_| suv_common),
            warnings,
        })
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// Frames of the series from the first slice to the last.
    pub fn order(&self) -> &[usize] {
        &self.order
    }

    pub fn spacing(&self) -> &Spacing {
        &self.spacing
    }

    fn area(&self) -> usize {
        let [w, h, _] = self.grid.dims().map(|n| n as usize);
        w * h
    }

    /// Bytes of the finished volume.
    pub fn volume_bytes(&self) -> u64 {
        self.area() as u64 * self.contents.len() as u64 * 4
    }

    /// Bytes of the volume and of the two slices held while it is built.
    pub fn peak_bytes(&self) -> u64 {
        self.volume_bytes() + self.area() as u64 * 8
    }

    /// Loads the frames, one at a time in stacking order.
    pub fn load(
        &self,
        frames: &dyn Frames,
        options: &BuildOptions,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(usize),
    ) -> Result<SeriesVolume, BuildError> {
        let needed = self.peak_bytes();
        if needed > options.max_bytes {
            let limit = options.max_bytes;
            return Err(BuildError::TooLarge { needed, limit });
        }
        let get = |i: usize| -> Result<Arc<LoadedFrame>, BuildError> {
            let frame = self.order[i];
            cancel.check().map_err(|_| BuildError::Cancelled)?;
            let loaded = frames
                .load(frame, cancel)
                .map_err(|error| frame_error(frame, error, cancel))?;
            self.check_frame(i, &loaded)?;
            Ok(loaded)
        };
        // Should a source not tell colour in its headers, it is still refused before the volume
        // is allocated.
        let mut current = get(0)?;
        let inverted = current.frame.inverted;
        let middle = self.order.len() / 2;
        let (area, total) = (self.area(), self.area() * self.contents.len());
        let mut voxels = allocate(total).ok_or(BuildError::OutOfMemory { needed })?;
        let out = Arc::get_mut(&mut voxels).ok_or(BuildError::OutOfMemory { needed })?;

        let (mut middle_header, mut window) = (Arc::clone(&current.header), None);
        let mut contents = self.contents.iter().zip(out.chunks_exact_mut(area));
        let mut next = contents.next();
        let mut previous: Option<Arc<LoadedFrame>> = None;
        for (i, frame) in self.order.iter().enumerate() {
            if i > 0 {
                // Drops the one before first, so that there are never three.
                previous = Some(Arc::clone(&current));
                current = get(i)?;
            }
            if current.frame.inverted != inverted {
                return Err(mixed(*frame, "photometric interpretation"));
            }
            if i == middle {
                middle_header = Arc::clone(&current.header);
                window = current
                    .frame
                    .default_window
                    .map(|w| (w, current.frame.voi_function));
            }
            // All slices of the volume that this frame completes.
            while let Some((content, slice)) = next.take() {
                match *content {
                    Content::Stored(s) if s == i => slice.copy_from_slice(gray(&current, area)),
                    Content::Between(s, weight) if s + 1 == i => {
                        let below = previous.as_ref().map_or(&[][..], |f| gray(f, area));
                        for ((o, a), b) in slice.iter_mut().zip(below).zip(gray(&current, area)) {
                            let (a, b) = (f64::from(*a), f64::from(*b));
                            // Not finite when one of them is not, and replaced later.
                            *o = (a + (b - a) * weight) as f32;
                        }
                    }
                    _ => {
                        next = Some((content, slice));
                        break;
                    }
                }
                next = contents.next();
            }
            progress(i + 1);
        }
        // Every slice must have been filled.
        if next.is_some() {
            return Err(BuildError::Panicked);
        }
        drop((previous, current));
        cancel.check().map_err(|_| BuildError::Cancelled)?;

        let (mut min, mut max, mut bad) = (f32::INFINITY, f32::NEG_INFINITY, 0u64);
        for v in out.iter() {
            if v.is_finite() {
                min = min.min(*v);
                max = max.max(*v);
            } else {
                bad += 1;
            }
        }
        if min > max {
            return Err(BuildError::NoValues);
        }
        let mut warnings = self.warnings.clone();
        let replaced = (bad > 0).then(|| Replaced {
            count: bad,
            value: options.fill.filter(|v| v.is_finite()).unwrap_or(min),
        });
        if let Some(r) = replaced {
            out.iter_mut()
                .filter(|v| !v.is_finite())
                .for_each(|v| *v = r.value);
            (min, max) = (min.min(r.value), max.max(r.value));
            warnings.push(Warning::Replaced(r));
        }
        let (window, voi_function) = match window {
            Some((w, f)) if f != VoiFunction::Lut => (Some(w), f),
            _ => (None, VoiFunction::Linear),
        };
        let modality = middle_header.file.modality.clone();
        let usual = match window {
            Some(_) => [min, max].map(f64::from),
            None => usual_range(out, [min, max], modality.as_deref(), self.suv_factor),
        };
        Ok(SeriesVolume {
            volume: Volume {
                dims: self.grid.dims(),
                voxels,
                first_slice: *self.grid.first_slice(),
                slice_step: self.grid.slice_step(),
            },
            grid: self.grid,
            source_order: self.order.clone(),
            spacing: self.spacing.clone(),
            max_offset_mm: self.max_offset_mm,
            replaced,
            warnings,
            range: [min, max],
            usual,
            unit: self.unit.clone(),
            suv_factor: self.suv_factor,
            inverted,
            window,
            voi_function,
            presets: middle_header.presets.clone(),
            modality,
            study_uid: middle_header.file.study_uid.clone(),
            frame_of_reference_uid: middle_header.file.frame_of_reference_uid.clone(),
        })
    }

    /// The pixels must be what the headers promised: a file may change on disk.
    fn check_frame(&self, i: usize, loaded: &LoadedFrame) -> Result<(), BuildError> {
        let frame = self.order[i];
        let [w, h, _] = self.grid.dims();
        let Pixels::Gray(values) = &loaded.frame.pixels else {
            return Err(BuildError::Color { frame });
        };
        if (loaded.frame.width, loaded.frame.height) != (w, h) || values.len() != self.area() {
            return Err(mixed(frame, "size"));
        }
        if loaded.header.unit != self.unit {
            return Err(mixed(frame, "unit"));
        }
        if loaded.header.geometry != Some(self.planes[i]) {
            return Err(mixed(frame, "position since its header was read"));
        }
        Ok(())
    }
}

/// Only for frames that passed `check_frame`; empty for others.
fn gray(loaded: &LoadedFrame, area: usize) -> &[f32] {
    match &loaded.frame.pixels {
        Pixels::Gray(v) if v.len() == area => v,
        _ => &[],
    }
}

fn frame_error(frame: usize, error: LoadError, cancel: &CancelToken) -> BuildError {
    if cancel.is_cancelled() {
        BuildError::Cancelled
    } else {
        BuildError::Frame { frame, error }
    }
}

/// Zeros, allocated once: collecting a `Vec` into an `Arc` would need twice the memory.
fn allocate(len: usize) -> Option<Arc<[f32]>> {
    // An `Arc` cannot report a failed allocation, so ask for the same amount first.
    let mut probe: Vec<f32> = Vec::new();
    probe.try_reserve_exact(len).ok()?;
    drop(probe);
    Some(std::iter::repeat_n(0.0, len).collect())
}

/// Parallel slices at irregular heights on one straight line.
struct Uneven {
    /// Indices into the planes, from the lowest to the highest.
    order: Vec<usize>,
    /// Above the lowest slice, along the normal, mm.
    heights: Vec<f64>,
    bottom: Vec3,
    /// From the lowest slice to the highest.
    span: Vec3,
    smallest: f64,
    largest: f64,
    /// Position in `order` below the largest gap.
    largest_at: usize,
    /// As in `frames`, for messages.
    largest_between: [usize; 2],
}

impl Uneven {
    fn new(planes: &[PlaneGeometry], normal: Vec3, frames: &[usize]) -> Result<Self, BuildError> {
        let height = |i: usize| dot(planes[i].origin, normal);
        let mut order: Vec<usize> = (0..planes.len()).collect();
        order.sort_by(|a, b| height(*a).total_cmp(&height(*b)));
        let (first, last) = (order[0], order[order.len() - 1]);
        let bottom = planes[first].origin;
        let heights: Vec<f64> = order.iter().map(|i| height(*i) - height(first)).collect();
        let gaps = heights.windows(2).map(|p| p[1] - p[0]);
        let (mut smallest, mut largest, mut largest_at) = (f64::INFINITY, 0.0, 0);
        for (i, gap) in gaps.enumerate() {
            smallest = smallest.min(gap);
            if gap > largest {
                (largest, largest_at) = (gap, i);
            }
        }
        let span = sub(planes[last].origin, bottom);
        let total = heights[heights.len() - 1];
        for (i, h) in order.iter().zip(&heights) {
            let off = sub(planes[*i].origin, along(bottom, span, h / total));
            let offset_mm = length(off);
            // Along the normal it is zero, so this is a shift within the slice.
            if offset_mm.is_nan() || offset_mm > POSITION_TOLERANCE * smallest {
                let frame = frames[*i];
                return Err(BuildError::NotAligned { frame, offset_mm });
            }
        }
        Ok(Self {
            largest_between: [order[largest_at], order[largest_at + 1]].map(|i| frames[i]),
            order,
            heights,
            bottom,
            span,
            smallest,
            largest,
            largest_at,
        })
    }

    fn total(&self) -> f64 {
        self.heights[self.heights.len() - 1]
    }

    /// Number of slices with the smallest step that all gaps have in common. When there is
    /// none, with a step just below the smallest gap.
    fn slices(&self, options: &BuildOptions) -> Result<usize, BuildError> {
        let within = self.largest <= options.max_gap_ratio * self.smallest
            && self.largest <= options.max_gap_mm;
        if !within || self.largest_at + 1 >= self.heights.len() {
            return Err(BuildError::GapTooLarge {
                smallest_mm: self.smallest,
                largest_mm: self.largest,
                between: self.largest_between,
            });
        }
        let total = self.total();
        for division in 1..=MAX_DIVISIONS {
            let step = self.smallest / f64::from(division);
            let mut at = 0.0;
            let places: Vec<f64> = self
                .heights
                .windows(2)
                .map(|p| {
                    at += ((p[1] - p[0]) / step).round();
                    at
                })
                .collect();
            let step = total / at;
            let fits = |(h, n): (&f64, &f64)| (h - n * step).abs() <= POSITION_TOLERANCE * step;
            if self.heights[1..].iter().zip(&places).all(fits) {
                return Ok(at as usize + 1);
            }
        }
        Ok((total / self.smallest - 1e-9).ceil() as usize + 1)
    }

    fn resample(&self, slices: usize, frames: &[usize]) -> (Vec3, Vec<Content>, Spacing) {
        let steps = slices.saturating_sub(1).max(1) as f64;
        let (total, step) = (self.total(), scale(self.span, 1.0 / steps));
        let step_mm = total / steps;
        let (mut contents, mut interpolated) = (Vec::with_capacity(slices), Vec::new());
        let mut below = 0;
        for k in 0..slices {
            let height_mm = k as f64 * step_mm;
            while below + 2 < self.heights.len() && self.heights[below + 1] <= height_mm {
                below += 1;
            }
            let (low, high) = (self.heights[below], self.heights[below + 1]);
            let near = |h: f64| (h - height_mm).abs() <= POSITION_TOLERANCE * step_mm;
            if near(low) {
                contents.push(Content::Stored(below));
            } else if near(high) {
                contents.push(Content::Stored(below + 1));
            } else {
                let weight = (height_mm - low) / (high - low);
                contents.push(Content::Between(below, weight));
                interpolated.push(InterpolatedSlice {
                    slice: k as u32,
                    position: along(self.bottom, step, k as f64),
                    height_mm,
                    between: [self.order[below], self.order[below + 1]].map(|i| frames[i]),
                    weight,
                });
            }
        }
        let spacing = Spacing::Resampled {
            smallest_mm: self.smallest,
            largest_mm: self.largest,
            interpolated,
        };
        (step, contents, spacing)
    }
}

pub(crate) fn read_headers(
    frames: &dyn Frames,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<Vec<Arc<FrameHeader>>, BuildError> {
    (0..frames.len())
        .map(|frame| {
            cancel.check().map_err(|_| BuildError::Cancelled)?;
            let header = frames
                .header(frame, cancel)
                .map_err(|error| frame_error(frame, error, cancel));
            progress(frame + 1);
            header
        })
        .collect()
}

/// Builds a volume from all frames of a series, which must be one stack. Blocks; use
/// [`crate::Job::volume`] from a UI thread.
pub fn build_volume(
    frames: &dyn Frames,
    options: &BuildOptions,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> Result<SeriesVolume, BuildError> {
    let n = frames.len();
    if n < 2 {
        return Err(BuildError::TooFewSlices(n));
    }
    let total = 2 * n;
    let headers = read_headers(frames, cancel, &mut |done| {
        progress(Progress { done, total })
    })?;
    let all: Vec<usize> = (0..n).collect();
    let plan = StackPlan::new(&headers, &all, options)?;
    drop(headers);
    plan.load(frames, options, cancel, &mut |done| {
        progress(Progress {
            done: n + done,
            total,
        });
    })
}

/// A volume with what is needed to show and measure it. Holds no patient name or id.
#[derive(Clone)]
pub struct SeriesVolume {
    volume: Volume,
    grid: Grid,
    source_order: Vec<usize>,
    spacing: Spacing,
    max_offset_mm: f64,
    replaced: Option<Replaced>,
    warnings: Vec<Warning>,
    range: [f32; 2],
    usual: [f64; 2],
    unit: PixelUnit,
    suv_factor: Option<f64>,
    inverted: bool,
    window: Option<Window>,
    voi_function: VoiFunction,
    presets: Vec<WindowPreset>,
    modality: Option<String>,
    study_uid: Option<String>,
    frame_of_reference_uid: Option<String>,
}

/// Without the voxels and the UIDs, which do not belong in a log.
impl fmt::Debug for SeriesVolume {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeriesVolume")
            .field("dims", &self.volume.dims)
            .field("range", &self.range)
            .field("unit", &self.unit)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

/// A value of a volume at a patient point.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub value: f64,
    pub unit: PixelUnit,
    /// SUVbw, when it is known.
    pub suv: Option<f64>,
    /// A slice that is itself interpolated contributes to the value.
    pub interpolated: bool,
}

impl SeriesVolume {
    /// For the renderer. All values are finite.
    pub fn volume(&self) -> &Volume {
        &self.volume
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// Frames of the series from the first slice to the last.
    pub fn source_order(&self) -> &[usize] {
        &self.source_order
    }

    pub fn spacing(&self) -> &Spacing {
        &self.spacing
    }

    /// Largest distance between a frame and its place in the volume, mm. At most a tenth of
    /// the step between slices.
    pub fn max_offset_mm(&self) -> f64 {
        self.max_offset_mm
    }

    pub fn replaced(&self) -> Option<Replaced> {
        self.replaced
    }

    /// To be shown with the images.
    /// See [`Warning::UnknownSides`].
    pub fn sides_unknown(&self) -> bool {
        self.warnings.contains(&Warning::UnknownSides)
    }

    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Smallest and largest value.
    pub fn range(&self) -> [f32; 2] {
        self.range
    }

    /// What to show at first when there is no [`Self::window`], see
    /// [`viewer_engine::usual_range`].
    pub fn usual_range(&self) -> [f64; 2] {
        self.usual
    }

    pub fn unit(&self) -> &PixelUnit {
        &self.unit
    }

    /// From a value to SUVbw. 1 when the values are SUV already.
    pub fn suv_factor(&self) -> Option<f64> {
        self.suv_factor
    }

    /// MONOCHROME1: invert at display time.
    pub fn inverted(&self) -> bool {
        self.inverted
    }

    /// Window of the middle frame. `None` when it has none, or starts with a VOI LUT.
    pub fn window(&self) -> Option<Window> {
        self.window
    }

    pub fn voi_function(&self) -> VoiFunction {
        self.voi_function
    }

    /// Windows of the middle frame.
    pub fn presets(&self) -> &[WindowPreset] {
        &self.presets
    }

    pub fn modality(&self) -> Option<&str> {
        self.modality.as_deref()
    }

    /// The study and Frame of Reference, without slices, for [`viewer_engine::SpaceRules`].
    pub fn space(&self) -> SeriesGeometry {
        SeriesGeometry {
            study_uid: self.study_uid.clone(),
            frame_of_reference_uid: self.frame_of_reference_uid.clone(),
            slices: Vec::new(),
        }
    }

    /// Trilinear, with the same support as the renderer: up to half a voxel beyond the
    /// outermost centres. `None` outside.
    pub fn sample(&self, patient: Vec3) -> Option<Sample> {
        self.sample_voxel(self.grid.to_voxel(patient))
    }

    fn sample_voxel(&self, voxel: Vec3) -> Option<Sample> {
        let value = self.value_at(voxel)?;
        let interpolated = match &self.spacing {
            Spacing::Even => false,
            Spacing::Resampled { interpolated, .. } => {
                let last = f64::from(self.volume.dims[2]) - 1.0;
                let at = voxel[2].clamp(0.0, last);
                let is = |z: f64| {
                    interpolated
                        .binary_search_by_key(&(z as u32), |s| s.slice)
                        .is_ok()
                };
                // On a slice, only that one counts.
                is(at.floor()) || is(at.ceil())
            }
        };
        Some(Sample {
            value,
            unit: self.unit.clone(),
            suv: self.suv_factor.map(|f| value * f),
            interpolated,
        })
    }

    /// The value that a picture of a slab shows at a point of its plane, with the same samples.
    pub fn sample_slab(
        &self,
        at: Vec3,
        normal: Vec3,
        thickness: f64,
        mode: SlabMode,
    ) -> Option<Sample> {
        let way = self.grid.voxels_along(normal);
        let start = self.grid.to_voxel(at);
        // The line, and mm from the plane to its place 0 and for one unit.
        let on_slices = match Samples::of(self.volume.dims, way, thickness) {
            Samples::Slices(_) => straight_axis(way),
            Samples::Even(_) => None,
        };
        let (line, zero, unit) = match Samples::of(self.volume.dims, way, thickness) {
            Samples::Even(1) => return self.sample(at),
            Samples::Even(n) => (
                SlabLine::even(n),
                -thickness / 2.0,
                thickness / f64::from(n - 1),
            ),
            Samples::Slices(_) => {
                let axis = straight_axis(way)?;
                let half = thickness * way[axis].abs() / 2.0;
                let line = SlabLine::slices(start[axis], half, self.volume.dims[axis])?;
                (line, -start[axis] / way[axis], 1.0 / way[axis])
            }
        };
        let mut found: Option<Sample> = None;
        let samples = (0..line.count()).filter_map(|k| {
            let place = line.place(k);
            let mut voxel = along(start, way, zero + unit * place);
            if let Some(axis) = on_slices {
                // Exactly, as an end of the volume is one of the places.
                voxel[axis] = place;
            }
            let sample = self.sample_voxel(voxel)?;
            let value = sample.value;
            let interpolated = sample.interpolated;
            let all = found.get_or_insert(sample);
            all.interpolated |= interpolated;
            Some((line.weight(k), value))
        });
        let value = Projection::from(mode).of(samples)?;
        let suv = self.suv_factor.map(|f| value * f);
        found.map(|s| Sample { value, suv, ..s })
    }

    /// The value of [`Self::sample`] for a place in voxels.
    pub(crate) fn value_at(&self, v: Vec3) -> Option<f64> {
        let dims = self.volume.dims;
        if !(0..3).all(|i| v[i] >= -0.5 && v[i] <= f64::from(dims[i]) - 0.5) {
            return None;
        }
        let mut axes = [(0usize, 0usize, 0.0f64); 3];
        for i in 0..3 {
            let last = f64::from(dims[i]) - 1.0;
            let at = v[i].clamp(0.0, last);
            let low = at.floor();
            axes[i] = (low as usize, (low + 1.0).min(last) as usize, at - low);
        }
        let [x, y, z] = axes;
        let [nx, ny, _] = dims.map(|n| n as usize);
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let row = |y: usize, z: usize| {
            let at = |x| f64::from(self.volume.voxels[x + nx * (y + ny * z)]);
            mix(at(x.0), at(x.1), x.2)
        };
        let slice = |z| mix(row(y.0, z), row(y.1, z), y.2);
        Some(mix(slice(z.0), slice(z.1), z.2))
    }
}
