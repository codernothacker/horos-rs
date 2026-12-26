//! Series in time: several images at each place, one for each phase.
//!
//! [`Phases::of`] is the one recognition of phases for the 2D viewer, the ROI tools and, by way
//! of [`split_repeated`], MPR. It needs the headers of all images and nothing else, so it works
//! before anything is decoded. What may be called a phase is decided in `dimension.rs`: only
//! what the files state as time or cardiac phase. Echoes, b-values and images that do not say
//! what sets them apart are refused with a reason.

use std::sync::Arc;

use viewer_types::{PlaneGeometry, Vec3, dot};

use crate::dimension::{Dimension, Split, split_positions};
use crate::source::FrameHeader;
use crate::spatial::SAME_POSITION;

/// How far the corners of images at one place may be apart, as a part of the smaller pixel
/// spacing.
const SAME_CORNER: f64 = 0.1;
/// Directions closer than this belong to one stack, as the sine of the angle.
const SAME_DIRECTION: f64 = 1e-2;

/// Why a series has no phases. The texts are for the user, with images counted from one.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PhaseError {
    /// No place has a second image.
    #[error("A time series needs at least two phases.")]
    OnePhase,
    #[error(
        "Some positions have {fewest} images and others {most}, so the series cannot be divided \
         into phases."
    )]
    UnequalPhases { fewest: usize, most: usize },
    /// The stacks differ in something known that is not time.
    #[error("This is not a series in time. The images differ in {}.", .0.dimension)]
    NotTime(Box<Split>),
    /// The names of all attributes that differ.
    #[error(
        "The images at one position differ in {}, so they are not a series in time alone.",
        .varying.join(", ")
    )]
    Mixed { varying: Vec<&'static str> },
    #[error("The images do not tell what sets those at one position apart.")]
    Unknown,
    #[error(
        "These are diffusion images without a readable b-value for each, so what sets them apart \
         is not known."
    )]
    DiffusionWithoutBValues,
    #[error(
        "{} and {} put the images in different orders.", .attributes[0], .attributes[1]
    )]
    Contradiction { attributes: [&'static str; 2] },
    #[error(
        "The slices were not acquired phase by phase ({attribute}), so no phase shows one moment."
    )]
    Overlap { attribute: &'static str },
    #[error("Image {} has no usable position, orientation or pixel spacing.", .frame + 1)]
    NoPosition { frame: usize },
    #[error("Image {} differs from the others in {what}.", .frame + 1)]
    Differs { frame: usize, what: &'static str },
    #[error("Image {} is shifted sideways by {offset_mm:.1} mm against the others at its position.", .frame + 1)]
    NotAligned { frame: usize, offset_mm: f64 },
}

/// The phases of a series. Images are counted as in the headers it was made from, and slices
/// along the normal, stack after stack.
#[derive(Clone, Debug, PartialEq)]
pub struct Phases {
    dimension: Dimension,
    /// The images of each phase, one for each slice.
    stacks: Vec<Vec<usize>>,
    /// Phase and slice of each image.
    places: Vec<[usize; 2]>,
}

impl Phases {
    /// Takes time that grows with the number of images times that of the phases, so call it on
    /// a worker, and once for a series.
    pub fn of(headers: &[Arc<FrameHeader>]) -> Result<Self, PhaseError> {
        let split = split_repeated(headers)?;
        if !split.dimension.is_time() {
            return Err(PhaseError::NotTime(Box::new(split)));
        }
        let mut places = vec![[0; 2]; headers.len()];
        for (phase, stack) in split.stacks.iter().enumerate() {
            for (slice, image) in stack.iter().enumerate() {
                places[*image] = [phase, slice];
            }
        }
        Ok(Self {
            dimension: split.dimension,
            stacks: split.stacks,
            places,
        })
    }

    /// Number of phases, at least 2.
    pub fn count(&self) -> usize {
        self.stacks.len()
    }

    /// Images of each phase, at least 1.
    pub fn slices(&self) -> usize {
        self.stacks.first().map_or(0, Vec::len)
    }

    /// The images of a phase, slice after slice. Empty for one that does not exist.
    pub fn images(&self, phase: usize) -> &[usize] {
        self.stacks.get(phase).map_or(&[], Vec::as_slice)
    }

    pub fn image(&self, phase: usize, slice: usize) -> Option<usize> {
        self.images(phase).get(slice).copied()
    }

    /// `[phase, slice]` of an image.
    pub fn place(&self, image: usize) -> Option<[usize; 2]> {
        self.places.get(image).copied()
    }

    /// What sets them apart, with a value for each phase: [`Dimension::label`].
    pub fn dimension(&self) -> &Dimension {
        &self.dimension
    }
}

/// Unit normal of a plane with usable numbers.
fn normal(plane: &PlaneGeometry) -> Option<Vec3> {
    let n = plane.normal();
    let length = dot(n, n).sqrt();
    let good = (length - 1.0).abs() < 0.02
        && plane.origin.iter().all(|v| v.is_finite())
        && plane.col_spacing > 0.0
        && plane.row_spacing > 0.0
        && plane.col_spacing.is_finite()
        && plane.row_spacing.is_finite();
    good.then(|| n.map(|v| v / length))
}

/// Images of one direction.
struct Stack {
    normal: Vec3,
    row: Vec3,
    /// With the height along the normal.
    images: Vec<(f64, usize)>,
}

/// Divides a series that holds every place several times, by whatever sets the images at one
/// place apart. [`Dimension::is_time`] tells whether the stacks are phases.
///
/// Slices do not have to be parallel: those of one direction follow each other by their place,
/// and directions in the order of the series.
pub fn split_repeated(headers: &[Arc<FrameHeader>]) -> Result<Split, PhaseError> {
    let mut stacks: Vec<Stack> = Vec::new();
    let mut planes = Vec::with_capacity(headers.len());
    for (frame, h) in headers.iter().enumerate() {
        let none = PhaseError::NoPosition { frame };
        let plane = h.geometry.ok_or(none.clone())?;
        let normal = normal(&plane).ok_or(none)?;
        planes.push(plane);
        let first = &headers[0];
        let what = if h.file.study_uid != first.file.study_uid {
            Some("study")
        } else if h.file.frame_of_reference_uid != first.file.frame_of_reference_uid {
            Some("frame of reference")
        } else {
            None
        };
        if let Some(what) = what {
            return Err(PhaseError::Differs { frame, what });
        }
        let along = |a: Vec3, b: Vec3| dot(a, b) > (1.0 - SAME_DIRECTION * SAME_DIRECTION).sqrt();
        let is_it = |s: &Stack| along(s.normal, normal) && along(s.row, plane.row_dir);
        let at = match stacks.iter().position(is_it) {
            Some(at) => at,
            None => {
                stacks.push(Stack {
                    normal,
                    row: plane.row_dir,
                    images: Vec::new(),
                });
                stacks.len() - 1
            }
        };
        let height = dot(plane.origin, stacks[at].normal);
        stacks[at].images.push((height, frame));
    }
    let mut places: Vec<Vec<usize>> = Vec::new();
    for stack in &mut stacks {
        stack.images.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut from = f64::NEG_INFINITY;
        for &(height, frame) in &stack.images {
            match places.last_mut() {
                Some(place) if height - from < SAME_POSITION => {
                    fits(headers, &planes, place[0], frame)?;
                    place.push(frame);
                }
                _ => {
                    from = height;
                    places.push(vec![frame]);
                }
            }
        }
    }
    let counts = || places.iter().map(Vec::len);
    let (fewest, most) = (counts().min().unwrap_or(0), counts().max().unwrap_or(0));
    if most < 2 {
        return Err(PhaseError::OnePhase);
    }
    if fewest != most {
        return Err(PhaseError::UnequalPhases { fewest, most });
    }
    let headers: Vec<&FrameHeader> = headers.iter().map(|h| &**h).collect();
    split_positions(&headers, places)
}

/// Whether an image lies on another one of the same place.
fn fits(
    headers: &[Arc<FrameHeader>],
    planes: &[PlaneGeometry],
    first: usize,
    frame: usize,
) -> Result<(), PhaseError> {
    let (a, b) = (&headers[first], &headers[frame]);
    let differs = |what| Err(PhaseError::Differs { frame, what });
    if (a.width, a.height) != (b.width, b.height) {
        return differs("size");
    }
    if a.unit != b.unit {
        return differs("unit");
    }
    let (p, q) = (&planes[first], &planes[frame]);
    let apart = |c: f64, r: f64| {
        let (x, y) = (p.pixel_to_patient(c, r), q.pixel_to_patient(c, r));
        let d: Vec3 = std::array::from_fn(|i| x[i] - y[i]);
        dot(d, d).sqrt()
    };
    let limit = SAME_CORNER * p.col_spacing.min(p.row_spacing);
    let offset_mm = apart(0.0, 0.0);
    if offset_mm > limit {
        return Err(PhaseError::NotAligned { frame, offset_mm });
    }
    let (c, r) = (f64::from(a.width) - 1.0, f64::from(a.height) - 1.0);
    if apart(c, r) > p.col_spacing.min(p.row_spacing) {
        return differs("pixel spacing");
    }
    Ok(())
}
