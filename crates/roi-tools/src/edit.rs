//! Commands that need no pointer. Each one is a single undo step, and changes all ROIs
//! it is given or none.

use crate::image::{MAX_PIXELS, pixel_size};
use crate::transform::{is_finite, transformed};
use crate::{
    Affine, Applied, Change, Document, ImageInfo, ImageKey, Radius, Refusal, RoiId, Style,
};
use crate::{grow::Region, morphology};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use viewer_roi::{Flip, Mask, Point, Roi, Shape, axes, missing_rois, outlines};

/// Below this size, in pixels, a new or edited ROI is refused. The limit of Horos.
const SMALLEST: f64 = 0.2;

/// More polygons than this are not made of one brush.
const MOST_PARTS: usize = 1000;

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
        // Each side of it, so that both axes have a direction.
        Shape::Axis(p) => {
            let [first, second] = axes(p);
            line(&first[0], &first[1]) && line(&second[0], &second[1])
        }
        Shape::Perpendicular { line: [a, b], .. } => line(a, b),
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
            let old = unlocked(document, id)?;
            let mut roi = change(old)?;
            if roi.shape != old.shape {
                by_hand(&mut roi);
            }
            Ok(Change::Replace { id, roi })
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    document.apply(changes)
}

/// What was made by the program and then changed is the work of the user, and is not taken away
/// with the generated ones.
pub(crate) fn by_hand(roi: &mut Roi) {
    if roi.is_generated() {
        roi.comments.clear();
    }
}

/// Changes what has nothing to do with the outline, so also in locked ROIs.
fn set_all(
    document: &mut Document,
    ids: impl IntoIterator<Item = RoiId>,
    change: impl Fn(&mut Roi),
) -> Result<Applied, Refusal> {
    let changes = ids.into_iter().map(|id| {
        let mut roi = Roi::clone(document.get(id).ok_or(Refusal::NoSuchRoi)?);
        change(&mut roi);
        Ok(Change::Replace { id, roi })
    });
    let changes = changes.collect::<Result<Vec<_>, Refusal>>()?;
    document.apply(changes)
}

/// Makes one group of ROIs. Those of each image are a group of their own, and one alone is
/// none. Groups that they were in are taken over as a whole.
pub fn group(document: &mut Document, ids: &[RoiId]) -> Result<Applied, Refusal> {
    let mut images = BTreeMap::<ImageKey, Vec<RoiId>>::new();
    for id in document.with_groups(ids.iter().copied()) {
        let image = document.image_of(id).ok_or(Refusal::NoSuchRoi)?;
        images.entry(image).or_default().push(id);
    }
    images.retain(|_, ids| ids.len() > 1);
    if images.is_empty() {
        return Err(Refusal::OneAlone);
    }
    let groups: BTreeMap<RoiId, u64> = (images.into_values())
        .zip(document.free_group()..)
        .flat_map(|(ids, group)| ids.into_iter().map(move |id| (id, group)))
        .collect();
    let changes: Vec<_> = groups
        .into_iter()
        .filter_map(|(id, group)| {
            let roi = Roi {
                group: Some(group),
                ..Roi::clone(document.get(id)?)
            };
            Some(Change::Replace { id, roi })
        })
        .collect();
    document.apply(changes)
}

/// Dissolves the groups of these ROIs.
pub fn ungroup(document: &mut Document, ids: &[RoiId]) -> Result<Applied, Refusal> {
    let mut all = document.with_groups(ids.iter().copied());
    // Also those that cannot be selected now.
    let groups = all
        .iter()
        .filter_map(|id| Some((document.image_of(*id)?, document.get(*id)?.group?)))
        .collect();
    all.extend(document.members(&groups, false));
    set_all(document, all, |roi| roi.group = None)
}

pub fn set_locked(document: &mut Document, ids: &[RoiId], on: bool) -> Result<Applied, Refusal> {
    set_all(document, ids.iter().copied(), |roi| roi.locked = on)
}

/// What cannot be selected is only there to be seen.
pub fn set_selectable(
    document: &mut Document,
    ids: &[RoiId],
    on: bool,
) -> Result<Applied, Refusal> {
    set_all(document, ids.iter().copied(), |roi| roi.selectable = on)
}

/// The generated ROIs of these images with this name, or all of them. Locked ones stay.
pub fn generated(document: &Document, images: &[ImageKey], name: Option<&str>) -> Vec<RoiId> {
    let all = images.iter().flat_map(|image| document.rois(*image));
    let wanted =
        |roi: &Roi| roi.is_generated() && !roi.locked && name.is_none_or(|name| roi.name == name);
    all.filter(|(_, roi)| wanted(roi)).map(|m| m.0).collect()
}

/// One image of a series, for [`generate_missing`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub image: ImageKey,
    /// Along the normal of the slices, in mm, or the number of the image when that is not
    /// known.
    pub position: f64,
}

/// "Generate Missing ROIs": between ROIs of this name, on the images that have none. What was
/// generated with this name before is replaced. One undo step.
pub fn generate_missing(
    document: &mut Document,
    slices: &[Slice],
    name: &str,
    size: [u32; 2],
) -> Result<Applied, Refusal> {
    let images: Vec<ImageKey> = slices.iter().map(|s| s.image).collect();
    let old: BTreeSet<RoiId> = generated(document, &images, Some(name))
        .into_iter()
        .collect();
    let positions: Vec<f64> = slices.iter().map(|s| s.position).collect();
    let mut given: Vec<(usize, &Roi)> = Vec::new();
    for (i, image) in images.iter().enumerate() {
        let named = document
            .rois(*image)
            .filter(|(id, roi)| roi.name == name && roi.has_area() && !old.contains(id));
        given.extend(named.map(|(_, roi)| (i, &**roi)));
    }
    if given.is_empty() {
        return Err(Refusal::NoArea);
    }
    let made = missing_rois(&positions, &given, size);
    if made.is_empty() {
        return Err(Refusal::NothingMissing);
    }
    let made = made.into_iter().map(|(slice, roi)| Change::Add {
        image: images[slice],
        roi,
    });
    let old = old.into_iter().map(|id| Change::Remove { id });
    let changes: Vec<_> = old.chain(made).collect();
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

/// Turns brushes into polygons around their pixels: one for each part, with a hole as a line that
/// goes in and out again. The first one takes the place of the brush, and all have its name.
pub fn to_polygon(document: &mut Document, ids: &[RoiId]) -> Result<Applied, Refusal> {
    let mut changes = Vec::new();
    for &id in ids {
        let roi = unlocked(document, id)?;
        let Shape::Brush(mask) = &roi.shape else {
            return Err(Refusal::NotABrush);
        };
        let image = document.image_of(id).ok_or(Refusal::NoSuchRoi)?;
        let outlines = outlines(mask);
        if outlines.is_empty() {
            return Err(Refusal::Empty);
        }
        if outlines.len() > MOST_PARTS {
            return Err(Refusal::TooManyParts);
        }
        for (i, points) in outlines.into_iter().enumerate() {
            let mut roi = with_shape(roi, Shape::ClosedPolygon(points))?;
            by_hand(&mut roi);
            // The points are the outline itself, not a curve through them.
            roi.smooth = Some(false);
            changes.push(match i {
                0 => Change::Replace { id, roi },
                _ => Change::Add { image, roi },
            });
        }
    }
    document.apply(changes)
}

/// "Flip Horizontally" and "Flip Vertically": each ROI is mirrored in its place. The middle is
/// that of its points, as in Horos, and that of the box around the pixels for a brush.
pub fn flip(document: &mut Document, ids: &[RoiId], flip: Flip) -> Result<Applied, Refusal> {
    change_all(document, ids, |roi| {
        with_shape(roi, roi.shape.flipped(flip))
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

/// "Merge Selected Brush ROIs": the uppermost one gets the pixels of all, and the others are
/// removed. ROIs of other kinds stay as they are.
pub fn merge_brushes(document: &mut Document, ids: &[RoiId]) -> Result<Applied, Refusal> {
    let wanted: BTreeSet<RoiId> = ids.iter().copied().collect();
    let mut images: Vec<ImageKey> = wanted
        .iter()
        .filter_map(|i| document.image_of(*i))
        .collect();
    images.dedup();
    let brushes: Vec<(ImageKey, RoiId, &Mask)> = images
        .iter()
        .flat_map(|image| document.rois(*image).map(|(id, roi)| (*image, id, roi)))
        .filter(|(_, id, _)| wanted.contains(id))
        .filter_map(|(image, id, roi)| match &roi.shape {
            Shape::Brush(mask) => Some((image, id, mask)),
            _ => None,
        })
        .collect();
    let [others @ .., (image, last, _)] = &brushes[..] else {
        return Err(Refusal::OneBrush);
    };
    if others.is_empty() || others.iter().any(|(i, ..)| i != image) {
        return Err(Refusal::OneBrush);
    }
    // Two small ones can be far apart.
    let edges = brushes.iter().map(|(_, _, mask)| {
        let (x, y, w, h) = mask.bounds();
        let (x, y) = (i64::from(x), i64::from(y));
        [x, y, x + i64::from(w), y + i64::from(h)]
    });
    let all = edges.reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    let [left, top, right, bottom] = all.unwrap_or_default();
    if (right - left) as u128 * (bottom - top) as u128 > u128::from(MAX_PIXELS) {
        return Err(Refusal::TooLarge);
    }
    let masks = brushes.iter().map(|(_, _, mask)| Mask::clone(mask));
    let shape = Shape::Brush(Mask::union(masks).cropped());
    let mut roi = with_shape(unlocked(document, *last)?, shape)?;
    by_hand(&mut roi);
    let mut changes = vec![Change::Replace { id: *last, roi }];
    for (_, id, _) in others {
        unlocked(document, *id)?;
        changes.push(Change::Remove { id: *id });
    }
    document.apply(changes)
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
    let name = style.name_in(document, &Shape::Brush(Mask::empty()));
    let masks = images.iter().zip(0..).filter_map(|(image, z)| {
        let mut roi = style.roi(Shape::Brush(region.mask(z)?));
        roi.name.clone_from(&name);
        Some(Change::Add { image: *image, roi })
    });
    document.apply(masks)
}
