//! A series divided into parts that are looked at like series of their own.

use std::sync::Arc;

use crate::phases::{PhaseError, split_repeated};
use crate::source::FrameHeader;
use crate::spatial::{SAME_POSITION, Slice};

/// Directions that differ by less, in radians, are one.
const SAME_DIRECTION: f64 = 0.01;
/// A distance between two images that differs by more from the one before is a jump. As Horos.
const JUMP: f64 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartsBy {
    /// Time, or whatever else sets the images at one place apart: one part for each phase,
    /// echo or b-value.
    Time,
    /// One part for each place, with all images there.
    Place,
    /// A part ends where the images change their direction or frame of reference, turn back,
    /// or jump.
    Stack,
}

/// Images in the order in which they are to be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub images: Vec<usize>,
}

/// Why there are no parts. For the user, with images counted from one.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PartsError {
    #[error(transparent)]
    Time(#[from] PhaseError),
    #[error("Image {} has no usable position.", .frame + 1)]
    NoPosition { frame: usize },
    #[error("Each place has one image only.")]
    OnePlaceEach,
    #[error("The images are one stack without a jump.")]
    OneStack,
    #[error("Several images at one place follow each other. They can be divided by time.")]
    Repeats,
}

fn slice(h: &FrameHeader) -> Option<Slice> {
    let plane = h.geometry?;
    let slice = Slice {
        plane,
        size: [h.width, h.height],
        thickness: h.slice_thickness,
    };
    let numbers = slice.center().into_iter().chain(slice.normal());
    numbers.into_iter().all(f64::is_finite).then_some(slice)
}

/// At least two parts. Every image is in one of them.
pub fn parts(headers: &[Arc<FrameHeader>], by: PartsBy) -> Result<Vec<Part>, PartsError> {
    if by == PartsBy::Time {
        let split = split_repeated(headers)?;
        let label = |i| split.dimension.label(i);
        let stacks = split.stacks.iter().enumerate();
        return Ok(stacks
            .map(|(i, images)| Part {
                name: label(i),
                images: images.clone(),
            })
            .collect());
    }
    // As they were taken.
    let mut order: Vec<usize> = (0..headers.len()).collect();
    if headers.iter().all(|h| h.file.instance_number.is_some()) {
        // Several series can be one here, and each counts its images.
        let mut series = std::collections::HashMap::new();
        let turn: Vec<usize> = headers
            .iter()
            .map(|h| {
                let next = series.len();
                *series.entry(&h.file.series_uid).or_insert(next)
            })
            .collect();
        order.sort_by_key(|i| {
            (
                turn[*i],
                headers[*i].file.instance_number,
                headers[*i].frame,
            )
        });
    }
    let planes: Vec<Slice> = headers
        .iter()
        .enumerate()
        .map(|(frame, h)| slice(h).ok_or(PartsError::NoPosition { frame }))
        .collect::<Result<_, _>>()?;
    let space = |i: usize| &headers[i].file.frame_of_reference_uid;
    let together = |a: usize, b: usize| {
        space(a) == space(b) && planes[a].angle_to(&planes[b]) < SAME_DIRECTION
    };
    match by {
        PartsBy::Stack => stacks(&order, &planes, together),
        _ => places(&order, &planes, together),
    }
}

fn stacks(
    order: &[usize],
    planes: &[Slice],
    together: impl Fn(usize, usize) -> bool,
) -> Result<Vec<Part>, PartsError> {
    let mut all: Vec<Vec<usize>> = Vec::new();
    let mut step: Option<f64> = None;
    for &image in order {
        let before = all.last().and_then(|p| p.last()).copied();
        let next = before.filter(|b| together(*b, image));
        let next = next.map(|b| planes[b].distance(planes[image].center()));
        if next.is_some_and(|d| d.abs() < SAME_POSITION) {
            return Err(PartsError::Repeats);
        }
        let goes_on = match (next, step) {
            (Some(now), Some(before)) => (now / before - 1.0).abs() <= JUMP,
            (next, _) => next.is_some(),
        };
        match all.last_mut().filter(|_| goes_on) {
            Some(part) => {
                part.push(image);
                step = next;
            }
            None => {
                all.push(vec![image]);
                step = None;
            }
        }
    }
    if all.len() < 2 {
        return Err(PartsError::OneStack);
    }
    let count = all.len();
    let name = |i: usize| format!("Stack {} of {count}", i + 1);
    let all = all.into_iter().enumerate();
    Ok(all
        .map(|(i, images)| Part {
            name: name(i),
            images,
        })
        .collect())
}

fn places(
    order: &[usize],
    planes: &[Slice],
    together: impl Fn(usize, usize) -> bool,
) -> Result<Vec<Part>, PartsError> {
    // Images of one direction, with the height along the first of them.
    let mut directions: Vec<Vec<(f64, usize)>> = Vec::new();
    for &image in order {
        let first = directions.iter_mut().find(|d| together(d[0].1, image));
        match first {
            Some(images) => {
                let height = planes[images[0].1].distance(planes[image].center());
                images.push((height, image));
            }
            None => directions.push(vec![(0.0, image)]),
        }
    }
    let mut turn = vec![0; order.len()];
    for (i, image) in order.iter().enumerate() {
        turn[*image] = i;
    }
    let mut parts: Vec<Vec<usize>> = Vec::new();
    for mut images in directions {
        // Stable: those at one place stay in their order.
        images.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut from = f64::NEG_INFINITY;
        for (height, image) in images {
            if height - from >= SAME_POSITION {
                from = height;
                parts.push(Vec::new());
            }
            if let Some(part) = parts.last_mut() {
                part.push(image);
            }
        }
    }
    if parts.len() == order.len() {
        return Err(PartsError::OnePlaceEach);
    }
    let count = parts.len();
    let parts = parts.into_iter().enumerate();
    Ok(parts
        .map(|(i, mut images)| {
            images.sort_by_key(|i| turn[*i]);
            Part {
                name: format!("Place {} of {count}", i + 1),
                images,
            }
        })
        .collect())
}
