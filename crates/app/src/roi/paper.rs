//! ROIs for a page of paper: what the viewer shows, or what the library has when no viewer is
//! open. The lines, places and texts are those of [`super::paint`]; `viewer-film` draws them.

use super::images::{Facts, Place};
use super::store::{Loaded, Store, count};
use super::values::{self, Pixels};
use super::{Reading, Rois, Settings, paint};
use crate::theme;
use std::sync::Arc;
use viewer_engine::{CancelToken, DicomSource, FrameSource};
use viewer_film::{Ends, Mark};
use viewer_library::{ImageId, Library, StudyId};
use viewer_roi::{Channel, Point, Roi, Shape};
use viewer_roi_tools::ImageKey;

/// All ROIs of a study at one moment.
#[derive(Debug, Default)]
pub struct Sheet {
    rois: Vec<Entry>,
    /// Whether they are on the images in the viewer.
    pub shown: bool,
    /// Whether their values are.
    pub values: bool,
    /// Those that no image can show.
    pub left_out: usize,
    /// About the files. They name nobody.
    pub notes: Vec<String>,
}

#[derive(Debug)]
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
    values: Vec<String>,
    color: [u8; 3],
    moved: Option<[f64; 2]>,
    /// Text that somebody has typed on the image.
    pub is_text: bool,
}

fn pair(p: Point) -> [f64; 2] {
    [p.x, p.y]
}

impl Drawing {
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
        let name = self.name.iter().filter(|_| names);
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
fn around(roi: &Roi) -> Vec<[f64; 2]> {
    match &roi.shape {
        Shape::Brush(mask) => {
            let (x, y, w, h) = mask.bounds();
            let (right, bottom) = (x + w as i32, y + h as i32);
            [[x, y], [right, bottom]].map(|p| p.map(f64::from)).to_vec()
        }
        shape => shape.handles().into_iter().map(pair).collect(),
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

impl Sheet {
    fn new(settings: &Settings, all: Vec<Entry>, left_out: usize, notes: Vec<String>) -> Self {
        let before = all.len();
        let rois: Vec<Entry> = all.into_iter().filter(|e| can_be_drawn(&e.roi)).collect();
        Self {
            shown: settings.shown,
            values: settings.values,
            left_out: left_out + before - rois.len(),
            notes,
            rois,
        }
    }

    /// The ROIs of a study that no viewer shows. Waits for files.
    pub fn read(library: &Library, study: StudyId, settings: &Settings) -> Result<Self, String> {
        let library = library.clone();
        let loaded = Store { library, study }.load()?;
        Ok(Self::of(loaded, settings))
    }

    fn of(mut loaded: Loaded, settings: &Settings) -> Self {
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
        let all = loaded.rois.into_iter().map(|found| Entry {
            place: found.place,
            roi: Arc::new(found.roi),
            moved: None,
        });
        Self::new(settings, all.collect(), left_out, notes)
    }

    pub fn len(&self) -> usize {
        self.rois.len()
    }

    fn on(&self, image: ImageId, frame: u32) -> impl Iterator<Item = &Entry> {
        let here = move |e: &&Entry| e.place.image == image && e.place.source.frame == frame;
        self.rois.iter().filter(here)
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
                .get_or_insert_with(|| Facts::read(ImageKey(0), place, &DicomSource::default()));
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
    /// Everything as it is now, also what is not saved yet. None while the library has not
    /// been read.
    pub fn for_paper(&self, settings: &Settings) -> Option<Sheet> {
        if !self.loaded || matches!(self.reading, Reading::Failed(_)) {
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
        Some(sheet)
    }
}

#[cfg(test)]
impl Rois {
    /// On the first image of a tile, as if they had been drawn there. The values of the first
    /// one are moved, in points.
    pub fn put(&mut self, tile: usize, rois: Vec<Roi>, moved: [f32; 2]) {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let key = on.expect("an image").1.key;
        let ids = self.document.load(key, rois);
        self.moved_labels.insert(ids[0], moved.into());
    }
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
