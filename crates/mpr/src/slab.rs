//! Which images of a series can be shown as one thicker image.

use std::sync::Arc;

use viewer_engine::{FrameHeader, SlabFacts, SlabKind};
use viewer_types::dot;

use crate::math::{length, sub, unit};
use crate::volume::{BuildError, BuildOptions, SAME_POSITION, Spacing, StackPlan};

/// Differences between step and thickness that come from rounding in the file, as a part of
/// the thickness.
const ROUNDING: f64 = 1e-3;
/// A step this much longer than the one beside it means that an image is missing there.
const MISSING: f64 = 1.5;
/// Degrees between the stack and the normal of its images that nobody has to know of.
const SLANT: f64 = 1.0;

/// Why there is no thick slab at a place. The texts are for the user.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SlabError {
    #[error("The series has no such image.")]
    NoImage,
    #[error(transparent)]
    Stack(#[from] BuildError),
    #[error("The frames of a video are no slices.")]
    Video,
    #[error("The images are not in the order of their positions.")]
    OutOfOrder,
    #[error(
        "Images {} and {} are {step_mm:.2} mm apart, and those beside them {usual_mm:.2} mm: \
         an image is missing between them.", .first + 1, .first + 2
    )]
    Missing {
        first: usize,
        step_mm: f64,
        usual_mm: f64,
    },
}

/// Checks that the images from `first` on make a slab, and says what is to be told about it.
/// `wanted` images are asked for, and the end of the series can leave fewer. `headers` are
/// those of the whole series; only those of the slab and of its neighbours are used, see
/// [`slab_reach`].
///
/// All must be parallel, of one size, study, space and unit, and evenly spaced. Images that do
/// not touch are allowed, as nothing is made up between them, but [`SlabFacts::gap`] says so.
pub fn slab_facts(
    headers: &[Arc<FrameHeader>],
    first: usize,
    wanted: usize,
    kind: SlabKind,
) -> Result<SlabFacts, SlabError> {
    let end = first.saturating_add(wanted.max(1)).min(headers.len());
    if first >= end {
        return Err(SlabError::NoImage);
    }
    let used = &headers[first..end];
    let of = &used[0];
    if used.iter().any(|h| h.file.video) {
        return Err(SlabError::Video);
    }
    if let Some(i) = used.iter().position(|h| h.color) {
        return Err(BuildError::Color { frame: first + i }.into());
    }
    let known = |h: &Arc<FrameHeader>| h.slice_thickness.filter(|t| t.is_finite() && *t > 0.0);
    let mut facts = SlabFacts {
        kind,
        images: used.len(),
        wanted,
        step: None,
        thickness: known(of),
        gap: None,
        slant: None,
        last: None,
    };
    if used.len() == 1 {
        return Ok(facts);
    }
    let frames: Vec<usize> = (first..end).collect();
    let options = BuildOptions {
        max_bytes: u64::MAX,
        // Every image has to be where it belongs.
        max_gap_ratio: 1.0,
        max_gap_mm: f64::INFINITY,
        fill: None,
    };
    let plan = StackPlan::new(headers, &frames, &options)?;
    let up = plan.order() == frames;
    if !up && !plan.order().iter().rev().eq(&frames) {
        return Err(SlabError::OutOfOrder);
    }
    if let Spacing::Resampled {
        smallest_mm,
        largest_mm,
        ..
    } = plan.spacing()
    {
        return Err(BuildError::GapTooLarge {
            smallest_mm: *smallest_mm,
            largest_mm: *largest_mm,
            between: [first, end - 1],
        }
        .into());
    }
    let normal = unit(plan.grid().first_slice().normal());
    let along = plan.grid().slice_step();
    let step = dot(along, normal).abs();
    let least = used.iter().filter_map(known).reduce(f64::min);
    let touches = least.is_some_and(|t| step <= t * (1.0 + ROUNDING));
    if !touches {
        // Two images are always even, so that only those beside them can tell.
        let usual = [first.checked_sub(1), Some(end - 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| distance(headers.get(i)?, headers.get(i + 1)?))
            .filter(|d| *d > SAME_POSITION)
            .reduce(f64::min);
        if let Some(usual_mm) = usual.filter(|u| step > MISSING * u) {
            return Err(SlabError::Missing {
                first,
                step_mm: step,
                usual_mm,
            });
        }
    }
    facts.step = Some(step);
    let slant = (step / length(along)).min(1.0).acos().to_degrees();
    facts.slant = Some(slant).filter(|a| *a > SLANT);
    facts.gap = least.filter(|_| !touches).map(|t| step - t);
    // Half of each outer image lies outside of the outer middles.
    let outer = known(of).zip(known(&used[used.len() - 1]));
    facts.thickness = outer.map(|(a, b)| step * (used.len() - 1) as f64 + (a + b) / 2.0);
    facts.last = used[used.len() - 1].geometry;
    Ok(facts)
}

/// The images whose headers [`slab_facts`] needs.
pub fn slab_reach(first: usize, wanted: usize, count: usize) -> std::ops::Range<usize> {
    let end = first.saturating_add(wanted.max(1)).saturating_add(1);
    first.saturating_sub(1)..end.min(count)
}

/// Between parallel planes along their normal, mm.
fn distance(a: &FrameHeader, b: &FrameHeader) -> Option<f64> {
    let (a, b) = (a.geometry?, b.geometry?);
    let normal = unit(a.normal());
    let parallel = dot(normal, unit(b.normal())) > 0.9999;
    parallel.then(|| dot(sub(b.origin, a.origin), normal).abs())
}
