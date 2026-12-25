use crate::edit::by_hand;
use crate::transform::{bounds, transformed};
use crate::{Affine, Change, Document, ImageInfo, ImageKey, Refusal, RoiId, image::pixel_size};
use std::collections::HashMap;
use std::sync::Arc;
use viewer_roi::{Roi, Shape};

/// Where a copy goes on another image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    /// The same place in the patient, moved along the normal of the image. Needs
    /// parallel images with known positions; one may be flipped, turned or have other
    /// pixels. With gantry tilt the pixel coordinates differ from slice to slice.
    #[default]
    PatientPosition,
    /// The same pixels. Needs images of the same size, and says nothing about the
    /// position in the patient.
    SamePixels,
}

/// One new ROI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub id: RoiId,
    pub image: ImageKey,
    /// The kind changed, because a rectangle or ellipse cannot be turned.
    pub converted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pasted {
    pub placed: Vec<Placed>,
    /// What was left out, and why: the image, and the number of the ROI in the clipboard.
    pub refused: Vec<(ImageKey, usize, Refusal)>,
    /// See [`crate::Applied::undoable`].
    pub undoable: bool,
}

/// ROIs copied from one image.
#[derive(Clone, Debug)]
pub struct Clipboard {
    source: ImageInfo,
    rois: Vec<Arc<Roi>>,
}

/// How far a copy on the same image is moved, in pixels.
const SHIFT: f64 = 10.0;

impl Clipboard {
    /// All of `ids` that lie on `source`, in drawing order.
    pub fn copy(document: &Document, source: &ImageInfo, ids: &[RoiId]) -> Result<Self, Refusal> {
        let rois: Vec<_> = document
            .rois(source.key)
            .filter(|(id, _)| ids.contains(id))
            .map(|(_, roi)| Arc::clone(roi))
            .collect();
        if rois.is_empty() {
            return Err(Refusal::NoSuchRoi);
        }
        Ok(Clipboard {
            source: source.clone(),
            rois,
        })
    }

    pub fn rois(&self) -> &[Arc<Roi>] {
        &self.rois
    }

    /// Pastes on every target where it is possible, as one undo step. On the image it was
    /// copied from, a copy is moved by 10 pixels so that it can be seen.
    pub fn paste(
        &self,
        document: &mut Document,
        targets: &[ImageInfo],
        placement: Placement,
    ) -> Pasted {
        let mut out = Pasted::default();
        let mut changes = Vec::new();
        let mut placed = Vec::new();
        // Copies are groups of their own.
        let mut free = document.free_group();
        let mut groups = HashMap::new();
        for target in targets {
            let map = self.map(target, placement);
            for (n, roi) in self.rois.iter().enumerate() {
                let moved = match map {
                    Ok(None) => Ok((shifted(roi, target), false)),
                    Ok(Some(map)) => {
                        transformed(roi, &map, pixel_size(self.source.spacing), target)
                    }
                    Err(e) => Err(e),
                };
                match moved {
                    Ok((mut roi, converted)) => {
                        let image = target.key;
                        roi.group = roi.group.map(|old| {
                            *groups.entry((image, old)).or_insert_with(|| {
                                free += 1;
                                free - 1
                            })
                        });
                        by_hand(&mut roi);
                        placed.push((image, converted));
                        changes.push(Change::Add { image, roi });
                    }
                    Err(e) => out.refused.push((target.key, n, e)),
                }
            }
        }
        out.undoable = true;
        // Adding cannot fail.
        if let Ok(applied) = document.apply(changes) {
            out.undoable = applied.undoable;
            let with_id = applied.added.into_iter().zip(placed);
            out.placed = with_id
                .map(|(id, (image, converted))| Placed {
                    id,
                    image,
                    converted,
                })
                .collect();
        }
        out
    }

    /// `None` for the image itself.
    fn map(&self, target: &ImageInfo, placement: Placement) -> Result<Option<Affine>, Refusal> {
        if target.key == self.source.key {
            return Ok(None);
        }
        match placement {
            Placement::PatientPosition => Affine::between(&self.source, target).map(Some),
            Placement::SamePixels => {
                let size = |i: &ImageInfo| (i.width, i.height);
                if size(target) != size(&self.source) {
                    return Err(Refusal::DifferentSize);
                }
                Ok(Some(Affine {
                    m: [[1.0, 0.0], [0.0, 1.0]],
                    t: [0.0, 0.0],
                }))
            }
        }
    }
}

/// Moved a little, to the side where there is room.
fn shifted(roi: &Roi, image: &ImageInfo) -> Roi {
    let [_, _, right, bottom] = bounds(roi);
    let side = |end: f64, size: u32| {
        if end + SHIFT < f64::from(size) {
            SHIFT
        } else {
            -SHIFT
        }
    };
    let (dx, dy) = (side(right, image.width), side(bottom, image.height));
    let shape: Shape = roi.shape.translated(dx, dy);
    Roi {
        shape,
        ..roi.clone()
    }
}

/// Copies ROIs of `source` to other images, usually of the same series, by patient
/// position. `source` itself is skipped if it is among the targets.
pub fn propagate(
    document: &mut Document,
    source: &ImageInfo,
    ids: &[RoiId],
    targets: &[ImageInfo],
) -> Result<Pasted, Refusal> {
    let clipboard = Clipboard::copy(document, source, ids)?;
    let others: Vec<_> = targets
        .iter()
        .filter(|t| t.key != source.key)
        .cloned()
        .collect();
    Ok(clipboard.paste(document, &others, Placement::PatientPosition))
}
