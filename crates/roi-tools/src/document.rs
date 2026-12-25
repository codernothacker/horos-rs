use crate::Refusal;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use viewer_roi::{Point, Roi, Shape};

/// An image, by a number that the caller chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImageKey(pub u64);

/// An ROI of a [`Document`]. Never used again for another one, also not after undo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RoiId(u64);

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// On top of the others of this image.
    Add {
        image: ImageKey,
        roi: Roi,
    },
    Replace {
        id: RoiId,
        roi: Roi,
    },
    Remove {
        id: RoiId,
    },
}

/// How much the undo and redo steps may hold together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub steps: usize,
    /// Counted as if no ROI were shared between steps or with the document, so the
    /// real use is lower.
    pub bytes: usize,
}

impl Default for Limits {
    /// 1000 steps, 256 MiB.
    fn default() -> Self {
        Limits {
            steps: 1000,
            bytes: 256 << 20,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The new ROIs, in the order of the changes.
    pub added: Vec<RoiId>,
    /// `false` if the step alone is larger than the limit. It then cannot be undone,
    /// and neither can the steps before it. Tell the user.
    pub undoable: bool,
}

/// Position among the ROIs of the image, and the ROI.
type Place = (usize, Arc<Roi>);

#[derive(Debug)]
struct Record {
    id: RoiId,
    image: ImageKey,
    before: Option<Place>,
    after: Option<Place>,
}

#[derive(Debug)]
struct Step {
    records: Vec<Record>,
    bytes: usize,
}

/// The ROIs of a set of images, in drawing order, with undo and redo.
#[derive(Debug, Default)]
pub struct Document {
    /// No empty lists.
    images: BTreeMap<ImageKey, Vec<(RoiId, Arc<Roi>)>>,
    image_of: HashMap<RoiId, ImageKey>,
    next_id: u64,
    limits: Limits,
    /// Oldest first.
    undo: VecDeque<Step>,
    /// The next one to redo is last.
    redo: Vec<Step>,
    bytes: usize,
    revision: u64,
}

impl Document {
    pub fn new(limits: Limits) -> Self {
        Document {
            limits,
            ..Default::default()
        }
    }

    pub fn get(&self, id: RoiId) -> Option<&Arc<Roi>> {
        let list = self.images.get(self.image_of.get(&id)?)?;
        list.iter().find(|(i, _)| *i == id).map(|(_, roi)| roi)
    }

    pub fn image_of(&self, id: RoiId) -> Option<ImageKey> {
        self.image_of.get(&id).copied()
    }

    /// The ROIs of an image, the lowest first.
    pub fn rois(&self, image: ImageKey) -> impl DoubleEndedIterator<Item = (RoiId, &Arc<Roi>)> {
        let list = self.images.get(&image).map_or(&[][..], Vec::as_slice);
        list.iter().map(|(id, roi)| (*id, roi))
    }

    /// The images with at least one ROI.
    pub fn images(&self) -> impl Iterator<Item = ImageKey> {
        self.images.keys().copied()
    }

    /// These ROIs, and the others of their groups that can be selected.
    pub fn with_groups(&self, ids: impl IntoIterator<Item = RoiId>) -> BTreeSet<RoiId> {
        let mut all: BTreeSet<RoiId> = ids.into_iter().collect();
        let groups: BTreeSet<(ImageKey, u64)> = all
            .iter()
            .filter_map(|id| Some((self.image_of(*id)?, self.get(*id)?.group?)))
            .collect();
        for (image, group) in groups {
            let members = self.rois(image);
            let members = members.filter(|(_, r)| r.selectable && r.group == Some(group));
            all.extend(members.map(|(id, _)| id));
        }
        all
    }

    /// A number that no group has.
    pub(crate) fn free_group(&self) -> u64 {
        // Those of Horos are the bits of a number and far larger. After the largest comes 1.
        let used: BTreeSet<u64> = (self.images.values().flatten())
            .filter_map(|(_, roi)| roi.group)
            .collect();
        let small = used.range(..1 << 52).next_back();
        small.map_or(1, |g| g + 1)
    }

    /// Changes with every edit, undo and redo.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Makes all changes as one undo step, or none of them. Replacing an ROI by an equal
    /// one does nothing, and if nothing changes there is no step.
    pub fn apply(&mut self, changes: impl IntoIterator<Item = Change>) -> Result<Applied, Refusal> {
        let mut records = Vec::new();
        let mut added = Vec::new();
        for change in changes {
            match self.record(change) {
                Ok(Some(record)) => {
                    if record.before.is_none() {
                        added.push(record.id);
                    }
                    self.put(&record, true);
                    records.push(record);
                }
                Ok(None) => {}
                Err(e) => {
                    records.iter().rev().for_each(|r| self.put(r, false));
                    return Err(e);
                }
            }
        }
        if records.is_empty() {
            return Ok(Applied {
                added,
                undoable: true,
            });
        }
        self.revision += 1;
        for step in self.redo.drain(..) {
            self.bytes -= step.bytes;
        }
        let bytes = records.iter().map(record_bytes).sum::<usize>();
        let undoable = bytes <= self.limits.bytes && self.limits.steps > 0;
        self.undo.push_back(Step { records, bytes });
        self.bytes += bytes;
        while self.bytes > self.limits.bytes || self.undo.len() > self.limits.steps {
            let Some(step) = self.undo.pop_front() else {
                break;
            };
            self.bytes -= step.bytes;
        }
        Ok(Applied { added, undoable })
    }

    /// Adds ROIs that were loaded, which is not an undo step.
    pub fn load(&mut self, image: ImageKey, rois: impl IntoIterator<Item = Roi>) -> Vec<RoiId> {
        let ids = rois
            .into_iter()
            .map(|roi| {
                let id = self.new_id();
                self.image_of.insert(id, image);
                let list = self.images.entry(image).or_default();
                list.push((id, Arc::new(roi)));
                id
            })
            .collect();
        self.revision += 1;
        ids
    }

    /// Takes back the last step. `false` if there is none.
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop_back() else {
            return false;
        };
        step.records.iter().rev().for_each(|r| self.put(r, false));
        self.redo.push(step);
        self.revision += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        step.records.iter().for_each(|r| self.put(r, true));
        self.undo.push_back(step);
        self.revision += 1;
        true
    }

    /// Steps that can be undone and redone.
    pub fn steps(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    /// Size of all steps, as [`Limits::bytes`] counts.
    pub fn history_bytes(&self) -> usize {
        self.bytes
    }

    fn new_id(&mut self) -> RoiId {
        self.next_id += 1;
        RoiId(self.next_id)
    }

    fn record(&mut self, change: Change) -> Result<Option<Record>, Refusal> {
        let (id, roi) = match change {
            Change::Add { image, roi } => {
                let index = self.images.get(&image).map_or(0, Vec::len);
                return Ok(Some(Record {
                    id: self.new_id(),
                    image,
                    before: None,
                    after: Some((index, Arc::new(roi))),
                }));
            }
            Change::Replace { id, roi } => (id, Some(roi)),
            Change::Remove { id } => (id, None),
        };
        let image = self.image_of(id).ok_or(Refusal::NoSuchRoi)?;
        let mut list = self.rois(image).enumerate();
        let (index, old) = list
            .find(|(_, (i, _))| *i == id)
            .map(|(n, (_, old))| (n, Arc::clone(old)))
            .ok_or(Refusal::NoSuchRoi)?;
        if roi.as_ref() == Some(&*old) {
            return Ok(None);
        }
        Ok(Some(Record {
            id,
            image,
            before: Some((index, old)),
            after: roi.map(|r| (index, Arc::new(r))),
        }))
    }

    /// Brings one ROI to its state after the record (`forward`) or before it.
    fn put(&mut self, record: &Record, forward: bool) {
        let to = if forward {
            &record.after
        } else {
            &record.before
        };
        let list = self.images.entry(record.image).or_default();
        let at = list.iter().position(|(id, _)| *id == record.id);
        match (at, to) {
            (Some(at), Some((_, roi))) => list[at].1 = Arc::clone(roi),
            (Some(at), None) => {
                list.remove(at);
                self.image_of.remove(&record.id);
            }
            (None, Some((index, roi))) => {
                list.insert((*index).min(list.len()), (record.id, Arc::clone(roi)));
                self.image_of.insert(record.id, record.image);
            }
            (None, None) => {}
        }
        if list.is_empty() {
            self.images.remove(&record.image);
        }
    }
}

fn record_bytes(record: &Record) -> usize {
    let places = [&record.before, &record.after];
    let rois = places.into_iter().flatten().map(|(_, roi)| roi_bytes(roi));
    size_of::<Record>() + rois.sum::<usize>()
}

fn roi_bytes(roi: &Roi) -> usize {
    let shape = match &roi.shape {
        Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => {
            p.capacity() * size_of::<Point>()
        }
        Shape::Text { text, .. } => text.capacity(),
        Shape::Brush(mask) => mask.data().len(),
        _ => 0,
    };
    size_of::<Roi>() + roi.name.capacity() + roi.comments.capacity() + shape
}
