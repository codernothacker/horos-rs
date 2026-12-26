//! ROIs for a page of paper: what the viewer shows, or what the library has when no viewer is
//! open. The lines, places and texts are those of [`super::paint`]; `viewer-film` draws them.

use super::images::{Facts, Place};
use super::store::{Loaded, Store, count};
use super::values::{self, Pixels};
use super::{Reading, Rois, Settings, paint};
use crate::theme;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;
use viewer_engine::{CancelToken, FrameSource};
use viewer_film::{Ends, Mark};
use viewer_library::{ImageId, Library, SpaceShape, StudyId};
use viewer_roi::{Channel, Point, Roi, Shape};
use viewer_roi_tools::ImageKey;

/// All ROIs of a study at one moment.
#[derive(Clone, Debug, Default)]
pub struct Sheet {
    rois: Vec<Entry>,
    /// The files with ROIs that were there at that moment.
    files: HashSet<ImageId>,
    /// Whether they are on the images in the viewer.
    pub shown: bool,
    /// Whether their values are.
    pub values: bool,
    /// Those that no image can show.
    pub left_out: usize,
    /// About the files. They name nobody.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug)]
struct Entry {
    place: Place,
    roi: Arc<Roi>,
    /// How far the user has moved the values, in points.
    moved: Option<[f64; 2]>,
}

/// One ROI on one image. What may name the patient can still be left out.
#[derive(Clone, Debug)]
pub struct Drawing {
    outline: Vec<Mark>,
    around: Vec<[f64; 2]>,
    name: Option<String>,
    /// Without the name, something that nobody has typed.
    instead: Option<String>,
    values: Vec<String>,
    color: [u8; 3],
    moved: Option<[f64; 2]>,
    /// Text that somebody has typed on the image.
    pub is_text: bool,
}

/// Something that was measured or drawn in a volume, in pixels of the picture.
pub struct InVolume {
    pub shape: Option<SpaceShape>,
    /// The whole line. An arrow begins with its head.
    pub line: Vec<[f64; 2]>,
    /// It lies beside the plane, or its place is not certain.
    pub dashed: bool,
    /// What somebody has typed. It is nowhere else.
    pub name: String,
    pub values: Vec<String>,
    pub color: [u8; 3],
}

fn pair(p: Point) -> [f64; 2] {
    [p.x, p.y]
}

impl Drawing {
    pub fn in_volume(m: InVolume) -> Self {
        let (color, width, alpha) = (m.color, 1.6, 1.0);
        let is_arrow = m.shape == Some(SpaceShape::Arrow);
        let outline = match m.line[..] {
            [at] => Mark::Ring {
                at,
                width,
                color,
                alpha,
            },
            _ => Mark::Line {
                // The one on paper is at the end.
                points: match is_arrow {
                    true => m.line.iter().rev().copied().collect(),
                    false => m.line.clone(),
                },
                closed: false,
                ends: if is_arrow { Ends::Arrow } else { Ends::Plain },
                dashed: m.dashed,
                width,
                color,
                alpha,
            },
        };
        Self {
            outline: vec![outline],
            around: m.line,
            name: Some(m.name).filter(|n| !n.is_empty()),
            instead: None,
            values: m.values,
            color,
            moved: None,
            is_text: m.shape == Some(SpaceShape::Text),
        }
    }

    /// The text about a body, which is in the picture already, `around` it.
    pub fn about_body(
        around: Vec<[f64; 2]>,
        name: &str,
        instead: String,
        value: String,
        color: [u8; 3],
    ) -> Self {
        Self {
            outline: Vec::new(),
            around,
            name: Some(name.to_owned()).filter(|n| !n.is_empty()),
            instead: Some(instead),
            values: vec![value],
            color,
            moved: None,
            is_text: false,
        }
    }

    /// All of it is in a picture of this size.
    pub fn is_inside(&self, size: [u32; 2]) -> bool {
        let inside = |p: &[f64; 2]| (0..2).all(|i| (0.0..f64::from(size[i])).contains(&p[i]));
        self.around.iter().all(inside)
    }

    /// The same in a picture that begins further to the left.
    pub fn moved_right(mut self, by: f64) -> Self {
        for mark in &mut self.outline {
            match mark {
                Mark::Line { points, .. } => points.iter_mut().for_each(|p| p[0] += by),
                Mark::Ring { at, .. } | Mark::Text { at, .. } => at[0] += by,
                _ => {}
            }
        }
        self.around.iter_mut().for_each(|p| p[0] += by);
        self
    }

    /// `to_image` turns a way in points on the screen into one on the image.
    fn new(
        entry: &Entry,
        values: Vec<String>,
        to_image: &dyn Fn([f64; 2]) -> Option<[f64; 2]>,
    ) -> Self {
        let roi = &*entry.roi;
        let color = paint::color_of(roi);
        let color = [color.r(), color.g(), color.b()];
        let alpha = f64::from(roi.opacity.clamp(0.0, 1.0));
        let width = f64::from(roi.thickness.clamp(0.5, 20.0));
        let line = |points, closed, ends, dashed, width| Mark::Line {
            points,
            closed,
            ends,
            dashed,
            width,
            color,
            alpha,
        };
        let ends = match roi.shape {
            Shape::Length { .. } => Ends::Across,
            Shape::Arrow { .. } => Ends::Arrow,
            _ => Ends::Plain,
        };
        let mut outline: Vec<Mark> = paint::paths(roi)
            .into_iter()
            .map(|path| {
                let points = path.points.into_iter().map(pair).collect();
                line(points, path.closed, ends, false, width)
            })
            .collect();
        match &roi.shape {
            Shape::Cobb { first, second } => {
                let middle = |l: &[Point; 2]| [(l[0].x + l[1].x) / 2.0, (l[0].y + l[1].y) / 2.0];
                let middles = vec![middle(first), middle(second)];
                outline.push(line(middles, false, Ends::Plain, true, 1.0));
            }
            Shape::Axis(_) | Shape::Perpendicular { .. } => {
                let letters = paint::letters(&roi.shape).into_iter();
                outline.extend(letters.map(|(at, letter)| Mark::Text {
                    at: pair(at),
                    text: letter.into(),
                    size: 13.0,
                    color,
                }));
            }
            Shape::Point(p) => outline.push(Mark::Ring {
                at: pair(*p),
                width,
                color,
                alpha,
            }),
            Shape::Text { at, text } => outline.push(Mark::Text {
                at: pair(*at),
                text: text.clone(),
                size: 12.0 + width,
                color,
            }),
            // Its frame is there already.
            Shape::Layer(layer) => outline.push(Mark::Text {
                at: pair(layer.corners[0]),
                text: super::layer::NOT_PRINTED.into(),
                size: 12.0,
                color,
            }),
            Shape::Brush(mask) => {
                let (x, y, w, h) = mask.bounds();
                outline.push(Mark::Area {
                    at: [x, y],
                    size: [w, h],
                    inside: mask.data().into(),
                    color,
                    alpha: alpha / 2.0,
                });
            }
            _ => {}
        }
        let dark = roi.color.iter().sum::<f32>() < 0.6;
        let usual = theme::ANNOTATION;
        Self {
            outline,
            around: around(roi),
            name: Some(roi.name.clone()).filter(|n| !n.is_empty()),
            instead: None,
            values,
            color: if dark {
                [usual.r(), usual.g(), usual.b()]
            } else {
                color
            },
            moved: entry.moved.and_then(to_image),
            is_text: matches!(roi.shape, Shape::Text { .. }),
        }
    }

    /// None when all of it may name the patient, and `names` are not wanted.
    pub fn marks(&self, names: bool) -> Option<Vec<Mark>> {
        if self.is_text && !names {
            return None;
        }
        let mut marks = self.outline.clone();
        let name = self.name.as_ref().filter(|_| names);
        let name = name.or(self.instead.as_ref()).into_iter();
        let lines: Vec<String> = name.chain(&self.values).cloned().collect();
        if !lines.is_empty() {
            marks.push(Mark::Label {
                around: self.around.clone(),
                lines,
                color: self.color,
                moved: self.moved,
            });
        }
        Some(marks)
    }

    pub fn has_name(&self) -> bool {
        self.name.is_some()
    }
}

/// The points that the values stay away from.
pub(super) fn around(roi: &Roi) -> Vec<[f64; 2]> {
    match &roi.shape {
        Shape::Brush(mask) => {
            let (x, y, w, h) = mask.bounds();
            let (right, bottom) = (x + w as i32, y + h as i32);
            [[x, y], [right, bottom]].map(|p| p.map(f64::from)).to_vec()
        }
        shape => shape.ends().into_iter().map(pair).collect(),
    }
}

fn can_be_drawn(roi: &Roi) -> bool {
    let points = around(roi);
    let something = match &roi.shape {
        Shape::Brush(mask) => mask.count() > 0,
        Shape::Text { text, .. } => !text.trim().is_empty(),
        _ => !points.is_empty(),
    };
    something && points.as_flattened().iter().all(|v| v.is_finite())
}

/// What a look into the library has found.
pub enum InLibrary {
    /// No other files.
    Same,
    /// Other files with the same ROIs. The sheet knows them now.
    Equal(Arc<Sheet>),
    /// The number of ROIs that are others.
    Changed(usize),
}

/// FNV-1a. Nobody has to be kept from finding two with the same number.
struct Hash(u64);

impl Write for Hash {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        for byte in text.bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        Ok(())
    }
}

pub(super) fn mark(roi: &Roi) -> u64 {
    let Roi {
        shape,
        smooth,
        name,
        color,
        opacity,
        thickness,
        // Nothing of the others is on paper.
        ..
    } = roi;
    let mut hash = Hash(0xcbf2_9ce4_8422_2325);
    let seen = (shape, smooth, name, color, opacity, thickness);
    write!(hash, "{seen:?}").expect("a hash takes everything");
    hash.0
}

type OnImage<'a> = (&'a Place, &'a Arc<Roi>);

/// ROIs that are only in one of two states. One that was changed or moved is counted once.
fn changes(old: &[OnImage], new: &[OnImage]) -> usize {
    let same = |a: &OnImage, b: &OnImage| a.0 == b.0 && (Arc::ptr_eq(a.1, b.1) || a.1 == b.1);
    if old.len() == new.len() && old.iter().zip(new).all(|(a, b)| same(a, b)) {
        return 0;
    }
    // Most are the very same ones. Of the others few have the same number, so few are compared.
    let place = |one: &OnImage| (one.0.image, one.0.source.frame);
    let same_one = |one: &OnImage| (place(one), Arc::as_ptr(one.1));
    let mut left: HashMap<_, Vec<&OnImage>> = HashMap::new();
    for one in new {
        left.entry(same_one(one)).or_default().push(one);
    }
    let mut others = Vec::new();
    let mut kept = 0;
    for one in old {
        let here = left.get_mut(&same_one(one));
        match here.and_then(|here| here.pop_if(|n| same(one, n))) {
            Some(_) => kept += 1,
            None => others.push(one),
        }
    }
    let mut alike: HashMap<_, Vec<&OnImage>> = HashMap::new();
    for one in left.into_values().flatten() {
        let key = (place(one), mark(one.1));
        alike.entry(key).or_default().push(one);
    }
    for one in others {
        let here = alike.get_mut(&(place(one), mark(one.1)));
        if let Some(here) = here
            && let Some(i) = here.iter().position(|n| same(one, n))
        {
            here.swap_remove(i);
            kept += 1;
        }
    }
    old.len().max(new.len()) - kept
}

impl Sheet {
    fn all(&self) -> Vec<OnImage<'_>> {
        self.rois.iter().map(|e| (&e.place, &e.roi)).collect()
    }

    fn changes(&self, now: &Self) -> usize {
        changes(&self.all(), &now.all()) + self.left_out.abs_diff(now.left_out)
    }

    /// Whether the library still has these ROIs. While a viewer shows them, only files that it
    /// does not know yet count. Waits for files.
    pub fn look(
        &self,
        library: &Library,
        study: StudyId,
        settings: &Settings,
        in_viewer: bool,
    ) -> Result<InLibrary, String> {
        let store = Store {
            library: library.clone(),
            study,
        };
        let files = store.files()?;
        // One that an open viewer has just removed is no news.
        if files == self.files || in_viewer && files.is_subset(&self.files) {
            return Ok(InLibrary::Same);
        }
        let now = Self::read(library, study, settings)?;
        Ok(match self.changes(&now) {
            0 => InLibrary::Equal(Arc::new(Self {
                files: now.files,
                ..self.clone()
            })),
            n => InLibrary::Changed(n),
        })
    }

    fn new(settings: &Settings, all: Vec<Entry>, left_out: usize, notes: Vec<String>) -> Self {
        let before = all.len();
        let rois: Vec<Entry> = all.into_iter().filter(|e| can_be_drawn(&e.roi)).collect();
        Self {
            shown: settings.shown,
            values: settings.values,
            left_out: left_out + before - rois.len(),
            notes,
            rois,
            files: HashSet::new(),
        }
    }

    /// The ROIs of a study that no viewer shows. Waits for files.
    pub fn read(library: &Library, study: StudyId, settings: &Settings) -> Result<Self, String> {
        let library = library.clone();
        let loaded = Store { library, study }.load()?;
        Ok(Self::of(loaded, settings))
    }

    pub(super) fn of(mut loaded: Loaded, settings: &Settings) -> Self {
        let mut notes = std::mem::take(&mut loaded.notes);
        let mut left_out = loaded.left_out;
        if !loaded.choices.is_empty() {
            let numbers: Vec<String> = (loaded.choices.iter())
                .map(|c| c.rois.len().to_string())
                .collect();
            left_out += loaded.choices.iter().map(|c| c.rois.len()).sum::<usize>();
            notes.push(format!(
                "There are {} versions of the same ROIs, with {} of them. Open the study and \
                 choose one, then print again.",
                numbers.len(),
                numbers.join(" and ")
            ));
        }
        let rois = std::mem::take(&mut loaded.rois);
        let all = rois.into_iter().map(|found| Entry {
            place: found.place,
            roi: Arc::new(found.roi),
            moved: None,
        });
        let mut sheet = Self::new(settings, all.collect(), left_out, notes);
        sheet.files = std::mem::take(&mut loaded.files);
        sheet
    }

    pub fn len(&self) -> usize {
        self.rois.len()
    }

    fn on(&self, image: ImageId, frame: u32) -> impl Iterator<Item = &Entry> {
        let here = move |e: &&Entry| e.place.image == image && e.place.source.frame == frame;
        self.rois.iter().filter(here)
    }

    /// What can be seen of each ROI as a number, with its image and frame. It is the same
    /// after the next start.
    pub fn marks(&self) -> impl Iterator<Item = (ImageId, u32, u64)> {
        let mark = |e: &Entry| (e.place.image, e.place.source.frame, mark(&e.roi));
        self.rois.iter().map(mark)
    }

    /// How many are on an image.
    pub fn count_on(&self, image: ImageId, frame: u32) -> usize {
        self.on(image, frame).count()
    }

    /// Those on an image, the lowest first, with the values that the viewer writes beside
    /// them. Reads the file, and the pixels if they are counted.
    pub fn drawings(
        &self,
        image: ImageId,
        frame: u32,
        images: &dyn FrameSource,
        cancel: &CancelToken,
        to_image: &dyn Fn([f64; 2]) -> Option<[f64; 2]>,
    ) -> Vec<Drawing> {
        let mut facts = None;
        let mut pixels = None;
        let mut lines = |entry: &Entry| {
            if !self.values {
                return Vec::new();
            }
            let place = &entry.place;
            let facts = facts
                .get_or_insert_with(|| Facts::read(ImageKey(0), place, &crate::films::source()));
            let facts = match facts {
                Ok(facts) => facts,
                Err(why) => return vec![format!("Not measured: {why}")],
            };
            let roi = &entry.roi;
            if !values::shows_pixels(&roi.shape) {
                return values::lines(roi, facts, Pixels::Coming);
            }
            let read = || images.decode(&place.source, cancel).ok();
            match pixels.get_or_insert_with(read) {
                Some(loaded) => {
                    let stats = roi.statistics(&loaded.frame, Channel::Value);
                    values::lines(roi, facts, Pixels::Known(&stats))
                }
                None => values::lines(roi, facts, Pixels::Unreadable),
            }
        };
        self.on(image, frame)
            .map(|entry| Drawing::new(entry, lines(entry), to_image))
            .collect()
    }
}

impl Rois {
    /// Whether they were read. Before that, those of the library count.
    pub fn can_be_printed(&self) -> bool {
        self.loaded && !matches!(self.reading, Reading::Failed(_))
    }

    /// How many are not as on the sheet any more. Asked before each frame.
    pub fn changed_since(&self, sheet: &mut Arc<Sheet>, settings: &Settings) -> usize {
        let images = self.document.images();
        let on = |key| {
            let place = self.images.place(key);
            let rois = self.document.rois(key);
            rois.filter_map(move |(_, roi)| Some((place?, roi)))
        };
        let now: Vec<OnImage> = images.flat_map(on).collect();
        let old = sheet.all();
        let known = |(a, b): (&OnImage, &OnImage)| Arc::ptr_eq(a.1, b.1) && a.0 == b.0;
        let left_out = self.left_out == sheet.left_out;
        if left_out && old.len() == now.len() && old.iter().zip(&now).all(known) {
            if sheet.files != self.files {
                Arc::make_mut(sheet).files = self.files.clone();
            }
            return 0;
        }
        let Some(now) = self.for_paper(settings) else {
            return 0;
        };
        let changed = sheet.changes(&now);
        if changed == 0 {
            // So that the next look is quick.
            *sheet = Arc::new(Sheet {
                rois: now.rois,
                files: now.files,
                ..Sheet::clone(sheet)
            });
        }
        changed
    }

    /// Everything as it is now, also what is not saved yet. None while the library has not
    /// been read.
    pub fn for_paper(&self, settings: &Settings) -> Option<Sheet> {
        if !self.can_be_printed() {
            return None;
        }
        let on = |key| {
            let place = self.images.place(key).cloned();
            self.document.rois(key).filter_map(move |(id, roi)| {
                let moved = self.moved_labels.get(&id);
                Some(Entry {
                    place: place.clone()?,
                    roi: Arc::clone(roi),
                    moved: moved.map(|v| [v.x, v.y].map(f64::from)),
                })
            })
        };
        let all: Vec<Entry> = self.document.images().flat_map(on).collect();
        let mut notes = self.notes.clone();
        if let Some(conflict) = &self.conflict {
            let versions = count(conflict.choices.len(), "version", "versions");
            notes.push(format!(
                "There are {versions} of the same ROIs, and none is chosen yet. The pages have \
                 those that were on the screen."
            ));
        }
        let mut sheet = Sheet::new(settings, all, self.left_out, notes);
        sheet.shown |= self.tool.is_some();
        sheet.files = self.files.clone();
        Some(sheet)
    }
}

#[cfg(test)]
impl Rois {
    /// On the first image of a tile, as if they had been drawn there. The values of the first
    /// one are moved, in points.
    pub fn put_moved(&mut self, tile: usize, rois: Vec<Roi>, moved: [f32; 2]) {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let key = on.expect("an image").1.key;
        let ids = self.document.load(key, rois);
        self.moved_labels.insert(ids[0], moved.into());
    }

    /// Moves the first one, or deletes it.
    pub fn change_first(&mut self, by: Option<f64>) {
        let key = self.document.images().next().expect("an image");
        let (id, roi) = self.document.rois(key).next().expect("an ROI");
        let change = match by {
            Some(by) => {
                let roi = Roi {
                    shape: roi.shape.translated(by, 0.0),
                    ..Roi::clone(roi)
                };
                viewer_roi_tools::Change::Replace { id, roi }
            }
            None => viewer_roi_tools::Change::Remove { id },
        };
        self.document.apply([change]).expect("a change");
    }
}

/// A new version in the library, as if somebody else had saved it.
#[cfg(test)]
pub fn save_elsewhere(library: &Library, study: StudyId, change: impl FnOnce(&mut Vec<Roi>)) {
    use super::store::{ImageSnapshot, RoiSnapshot, Snapshot};
    let store = Store {
        library: library.clone(),
        study,
    };
    let loaded = store.load().unwrap();
    // All are on one image.
    let place = loaded.rois[0].place.clone();
    let mut rois: Vec<Roi> = loaded.rois.into_iter().map(|f| f.roi).collect();
    change(&mut rois);
    let key = ImageKey(0);
    let ids = viewer_roi_tools::Document::new(Default::default()).load(key, rois.clone());
    let rois = ids.into_iter().zip(rois).map(|(id, roi)| RoiSnapshot {
        id,
        roi: Arc::new(roi),
        uid: None,
        stats: None,
    });
    let images = vec![ImageSnapshot {
        key,
        place: place.clone(),
        facts: None,
        rois: rois.collect(),
    }];
    let snapshot = Snapshot {
        images,
        any: Some(place),
        before: loaded.before,
        known: None,
    };
    store.save(&snapshot).unwrap();
}

#[cfg(test)]
mod tests {
    use super::super::store::{Choice, Found};
    use super::*;
    use viewer_roi::Mask;
    use viewer_types::FrameRef;

    fn found(shape: Shape) -> Found {
        let source = FrameRef {
            path: "none".into(),
            frame: 0,
        };
        Found {
            place: Place {
                image: ImageId(1),
                source,
            },
            roi: Roi::new(shape),
            uid: None,
        }
    }

    #[test]
    fn what_cannot_be_drawn_is_counted() {
        let p = Point::new;
        let rois = [
            Shape::Point(p(3.0, 4.0)),
            Shape::Point(p(f64::NAN, 4.0)),
            Shape::OpenPolygon(Vec::new()),
            Shape::Brush(Mask::empty()),
            Shape::Text {
                at: p(1.0, 1.0),
                text: " \n".into(),
            },
        ];
        let loaded = Loaded {
            rois: rois.map(found).to_vec(),
            left_out: 2,
            notes: vec!["A file could not be read.".into()],
            ..Loaded::default()
        };
        let sheet = Sheet::of(loaded, &Settings::default());
        assert_eq!((sheet.len(), sheet.left_out, sheet.notes.len()), (1, 6, 1));
        assert_eq!(
            (sheet.count_on(ImageId(1), 0), sheet.count_on(ImageId(1), 1)),
            (1, 0)
        );
    }

    #[test]
    fn versions_in_conflict_are_not_mixed() {
        let choice = |n| Choice {
            title: String::new(),
            rois: vec![found(Shape::Point(Point::new(1.0, 1.0))); n],
        };
        let loaded = Loaded {
            choices: vec![choice(3), choice(4)],
            ..Loaded::default()
        };
        let sheet = Sheet::of(loaded, &Settings::default());
        assert_eq!((sheet.len(), sheet.left_out), (0, 7));
        assert!(sheet.notes[0].contains("2 versions") && sheet.notes[0].contains("3 and 4"));
    }
}
