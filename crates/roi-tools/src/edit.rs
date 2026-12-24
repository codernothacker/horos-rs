//! Commands that need no pointer. Each one is a single undo step, and changes all ROIs
//! it is given or none.

use crate::image::pixel_size;
use crate::transform::{is_finite, transformed};
use crate::{
    Affine, Applied, Change, Document, ImageInfo, ImageKey, Radius, Refusal, RoiId, Style,
};
use crate::{grow::Region, morphology};
use std::sync::Arc;
use viewer_roi::{Point, Roi, Shape};

/// Below this size, in pixels, a new or edited ROI is refused. The limit of Horos.
const SMALLEST: f64 = 0.2;

/// Whether an ROI that was drawn or edited can stay.
pub(crate) fn check(shape: &Shape) -> Result<(), Refusal> {
    if !is_finite(shape) {
        return Err(Refusal::NotFinite);
    }
    let size = |a: &Point, b: &Point| ((a.x - b.x).abs(), (a.y - b.y).abs());
    let line = |a: &Point, b: &Point| {
        let (x, y) = size(a, b);
        x >= SMALLEST || y >= SMALLEST
    };
    let large = match shape {
        Shape::Length { a, b } => line(a, b),
        Shape::Arrow { head, tail } => line(head, tail),
        Shape::Angle { a, vertex, b } => line(a, vertex) && line(vertex, b),
        Shape::Cobb { first, second } => line(&first[0], &first[1]) && line(&second[0], &second[1]),
        Shape::Rect { a, b } => {
            let (x, y) = size(a, b);
            x >= SMALLEST && y >= SMALLEST
        }
        Shape::Oval { rx, ry, .. } => 2.0 * rx >= SMALLEST && 2.0 * ry >= SMALLEST,
        Shape::ClosedPolygon(p) | Shape::Pencil(p) if p.len() < 3 => {
            return Err(Refusal::TooFewPoints);
        }
        Shape::OpenPolygon(p) if p.len() < 2 => return Err(Refusal::TooFewPoints),
        Shape::Brush(m) if m.count() == 0 => return Err(Refusal::Empty),
        _ => true,
    };
    large.then_some(()).ok_or(Refusal::TooSmall)
}

/// The ROI, if it may be changed.
pub(crate) fn unlocked(document: &Document, id: RoiId) -> Result<&Arc<Roi>, Refusal> {
    let roi = document.get(id).ok_or(Refusal::NoSuchRoi)?;
    (!roi.locked).then_some(roi).ok_or(Refusal::Locked)
}

/// Replaces every ROI by what `change` makes of it.
fn change_all(
    document: &mut Document,
    ids: &[RoiId],
    mut change: impl FnMut(&Roi) -> Result<Roi, Refusal>,
) -> Result<Applied, Refusal> {
    let changes = ids
        .iter()
        .map(|&id| {
            let roi = change(unlocked(document, id)?)?;
            Ok(Change::Replace { id, roi })
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    document.apply(changes)
}

fn with_shape(roi: &Roi, shape: Shape) -> Result<Roi, Refusal> {
    check(&shape)?;
    Ok(Roi {
        shape,
        ..roi.clone()
    })
}

pub fn remove(document: &mut Document, ids: &[RoiId]) -> Result<Applied, Refusal> {
    for &id in ids {
        unlocked(document, id)?;
    }
    document.apply(ids.iter().map(|&id| Change::Remove { id }))
}

/// Moves ROIs, for example with the arrow keys. A brush moves by whole pixels.
pub fn translate(
    document: &mut Document,
    ids: &[RoiId],
    dx: f64,
    dy: f64,
) -> Result<Applied, Refusal> {
    change_all(document, ids, |roi| moved(roi, dx, dy))
}

pub(crate) fn moved(roi: &Roi, dx: f64, dy: f64) -> Result<Roi, Refusal> {
    let shape = roi.shape.translated(dx, dy);
    if !(dx.is_finite() && dy.is_finite() && is_finite(&shape)) {
        return Err(Refusal::NotFinite);
    }
    Ok(Roi {
        shape,
        ..roi.clone()
    })
}

/// Resizes, mirrors or turns ROIs of `image` in pixel coordinates; see
/// [`Affine::scaling`]. A turned rectangle or ellipse becomes a polygon.
pub fn transform(
    document: &mut Document,
    image: &ImageInfo,
    ids: &[RoiId],
    map: &Affine,
) -> Result<Applied, Refusal> {
    on_image(document, image, ids)?;
    change_all(document, ids, |roi| {
        let (roi, _) = transformed(roi, map, pixel_size(image.spacing), image)?;
        check(&roi.shape)?;
        Ok(roi)
    })
}

fn on_image(document: &Document, image: &ImageInfo, ids: &[RoiId]) -> Result<(), Refusal> {
    let other = |id: &RoiId| document.image_of(*id).is_some_and(|i| i != image.key);
    if ids.iter().any(other) {
        return Err(Refusal::OtherImage);
    }
    Ok(())
}

fn no_point(at: Point) -> Refusal {
    if at.is_finite() {
        Refusal::NoSuchPoint
    } else {
        Refusal::NotFinite
    }
}

/// Adds a control point after point `edge` of a polygon or pencil; see
/// [`viewer_roi::Hit::Edge`].
pub fn insert_point(
    document: &mut Document,
    id: RoiId,
    edge: usize,
    at: Point,
) -> Result<Applied, Refusal> {
    change_all(document, &[id], |roi| {
        let shape = roi.shape.with_point_inserted(edge, at);
        with_shape(roi, shape.ok_or(no_point(at))?)
    })
}

/// Refused if the outline would have too few points left, or for other kinds.
pub fn remove_point(document: &mut Document, id: RoiId, index: usize) -> Result<Applied, Refusal> {
    change_all(document, &[id], |roi| {
        let shape = roi.shape.with_point_removed(index);
        with_shape(roi, shape.ok_or(Refusal::NoSuchPoint)?)
    })
}

/// Moves one handle; see [`Shape::handles`].
pub fn move_handle(
    document: &mut Document,
    id: RoiId,
    index: usize,
    to: Point,
) -> Result<Applied, Refusal> {
    change_all(document, &[id], |roi| {
        let shape = roi.shape.with_handle_moved(index, to);
        with_shape(roi, shape.ok_or(no_point(to))?)
    })
}

/// Turns ROIs with an area into brushes with the pixels they include in `image`.
pub fn to_brush(
    document: &mut Document,
    image: &ImageInfo,
    ids: &[RoiId],
) -> Result<Applied, Refusal> {
    on_image(document, image, ids)?;
    change_all(document, ids, |roi| {
        let mask = roi.mask(image.width, image.height).ok_or(Refusal::NoArea)?;
        with_shape(roi, Shape::Brush(mask))
    })
}

/// A morphology step on brushes. A brush that would lose all its pixels is refused with
/// [`Refusal::Empty`].
pub fn morphology(
    document: &mut Document,
    image: &ImageInfo,
    ids: &[RoiId],
    operation: morphology::Operation,
    radius: Radius,
) -> Result<Applied, Refusal> {
    on_image(document, image, ids)?;
    change_all(document, ids, |roi| match &roi.shape {
        Shape::Brush(mask) => with_shape(
            roi,
            Shape::Brush(morphology::apply(mask, operation, radius, image)?),
        ),
        _ => Err(Refusal::NotABrush),
    })
}

/// See [`morphology::fill_holes`].
pub fn fill_holes(document: &mut Document, ids: &[RoiId]) -> Result<Applied, Refusal> {
    change_all(document, ids, |roi| match &roi.shape {
        Shape::Brush(mask) => with_shape(roi, Shape::Brush(morphology::fill_holes(mask))),
        _ => Err(Refusal::NotABrush),
    })
}

/// Adds a grown region as one brush per slice. `images` are the images of the slices, in
/// the order of the volume; the region must have as many slices.
pub fn add_region(
    document: &mut Document,
    region: &Region,
    images: &[ImageKey],
    style: &Style,
) -> Result<Applied, Refusal> {
    if images.len() != region.dims()[2] as usize {
        return Err(Refusal::DifferentSize);
    }
    let masks = images.iter().zip(0..).filter_map(|(image, z)| {
        let roi = style.roi(Shape::Brush(region.mask(z)?));
        Some(Change::Add { image: *image, roi })
    });
    document.apply(masks)
}
