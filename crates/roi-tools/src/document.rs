use crate::Refusal;
use crate::transform::bounds;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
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

/// An ROI with where it is.
#[derive(Debug)]
struct Entry {
    roi: Arc<Roi>,
    /// Of the outline, worked out when it is asked for the first time.
    bounds: OnceLock<[f64; 4]>,
}

impl From<Arc<Roi>> for Entry {
    fn from(roi: Arc<Roi>) -> Self {
        Entry {
            roi,
            bounds: OnceLock::new(),
        }
    }
}

#[derive(Debug)]
struct Record {
    id: RoiId,
    image: ImageKey,
    before: Option<Arc<Roi>>,
    after: Option<Arc<Roi>>,
}

#[derive(Debug)]
struct Step {
    records: Vec<Record>,
    bytes: usize,
}

/// The ROIs of a set of images, in drawing order, with undo and redo.
#[derive(Debug, Default)]
pub struct Document {
    /// None is empty. A newer ROI has a larger number and lies on top of the others, also when
    /// it comes back with undo or redo.
    images: BTreeMap<ImageKey, BTreeMap<RoiId, Entry>>,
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
        Some(&self.images.get(self.image_of.get(&id)?)?.get(&id)?.roi)
    }

    pub fn image_of(&self, id: RoiId) -> Option<ImageKey> {
        self.image_of.get(&id).copied()
    }

    /// The ROIs of an image, the lowest first.
    pub fn rois(&self, image: ImageKey) -> impl DoubleEndedIterator<Item = (RoiId, &Arc<Roi>)> {
        let all = self.images.get(&image).into_iter().flatten();
        all.map(|(id, entry)| (*id, &entry.roi))
    }

    /// The same, with `[left, top, right, bottom]` of each outline. It is not finite for an
    /// ROI without points.
    pub(crate) fn placed(
        &self,
        image: ImageKey,
    ) -> impl DoubleEndedIterator<Item = (RoiId, &Arc<Roi>, [f64; 4])> {
        let all = self.images.get(&image).into_iter().flatten();
        all.map(|(id, e)| (*id, &e.roi, *e.bounds.get_or_init(|| bounds(&e.roi))))
    }

    /// Those whose outline is within a distance of a point, in columns and rows.
    pub(crate) fn near(
        &self,
        image: ImageKey,
        at: Point,
        [x, y]: [f64; 2],
    ) -> impl DoubleEndedIterator<Item = (RoiId, &Arc<Roi>)> {
        // A brush ends half a pixel beside the centre of its last one.
        let (x, y) = (x + 1.0, y + 1.0);
        let is_near = move |b: &[f64; 4]| {
            b[0] - x <= at.x && at.x <= b[2] + x && b[1] - y <= at.y && at.y <= b[3] + y
        };
        let all = self.placed(image).filter(move |(.., b)| is_near(b));
        all.map(|(id, roi, _)| (id, roi))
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
        all.extend(self.members(&groups, true));
        all
    }

    /// All that are in one of these groups.
    pub(crate) fn members(
        &self,
        groups: &BTreeSet<(ImageKey, u64)>,
        only_selectable: bool,
    ) -> Vec<RoiId> {
        let images: BTreeSet<ImageKey> = groups.iter().map(|g| g.0).collect();
        let on = |image: ImageKey| {
            let wanted = move |r: &Roi| {
                let in_one = r.group.is_some_and(|g| groups.contains(&(image, g)));
                in_one && (r.selectable || !only_selectable)
            };
            self.rois(image).filter(move |(_, r)| wanted(r))
        };
        images.into_iter().flat_map(on).map(|(id, _)| id).collect()
    }

    /// A number that no group has.
    pub(crate) fn free_group(&self) -> u64 {
        // Those of Horos are the bits of a number and far larger. After the largest comes 1.
        let used: BTreeSet<u64> = (self.images.values().flatten())
            .filter_map(|(_, entry)| entry.roi.group)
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
                list.insert(id, Arc::new(roi).into());
                id
            })
            .collect();
        self.revision += 1;
        ids
    }

    /// Whether taking all of these away is a step that can be undone.
    pub fn keeps(&self, ids: &[RoiId]) -> bool {
        let rois = ids.iter().filter_map(|id| self.get(*id));
        self.limits.steps > 0 && rois.map(|r| roi_bytes(r)).sum::<usize>() <= self.limits.bytes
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
                return Ok(Some(Record {
                    id: self.new_id(),
                    image,
                    before: None,
                    after: Some(Arc::new(roi)),
                }));
            }
            Change::Replace { id, roi } => (id, Some(roi)),
            Change::Remove { id } => (id, None),
        };
        let image = self.image_of(id).ok_or(Refusal::NoSuchRoi)?;
        let old = Arc::clone(self.get(id).ok_or(Refusal::NoSuchRoi)?);
        if roi.as_ref() == Some(&*old) {
            return Ok(None);
        }
        Ok(Some(Record {
            id,
            image,
            before: Some(old),
            after: roi.map(Arc::new),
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
        match to {
            Some(roi) => {
                list.insert(record.id, Arc::clone(roi).into());
                self.image_of.insert(record.id, record.image);
            }
            None => {
                list.remove(&record.id);
                self.image_of.remove(&record.id);
            }
        }
        if list.is_empty() {
            self.images.remove(&record.image);
        }
    }
}

fn record_bytes(record: &Record) -> usize {
    let places = [&record.before, &record.after];
    let rois = places.into_iter().flatten().map(|roi| roi_bytes(roi));
    // A layer that is moved keeps its picture, which the step that made it has counted.
    let shared = match (&record.before, &record.after) {
        (Some(a), Some(b)) => match (&a.shape, &b.shape) {
            (Shape::Layer(a), Shape::Layer(b)) if Arc::ptr_eq(&a.picture, &b.picture) => {
                2 * a.picture.rgba().len()
            }
            _ => 0,
        },
        _ => 0,
    };
    size_of::<Record>() + rois.sum::<usize>() - shared
}

fn roi_bytes(roi: &Roi) -> usize {
    let shape = match &roi.shape {
        Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => {
            p.capacity() * size_of::<Point>()
        }
        Shape::Text { text, .. } => text.capacity(),
        Shape::Brush(mask) => mask.data().len(),
        Shape::Layer(layer) => layer.picture.rgba().len(),
        _ => 0,
    };
    size_of::<Roi>() + roi.name.capacity() + roi.comments.capacity() + shape
}
