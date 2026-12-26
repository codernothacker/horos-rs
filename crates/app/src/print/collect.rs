//! Which images are printed, and how each is shown.

use crate::films;
use crate::made::Made;
use crate::roi::{Drawing, Sheet, is_roi_series};
use crate::viewer::remade::{OneOf, Remade};
use crate::viewer::shutter::Shutters;
use crate::viewer::{SavedPicture, SavedView, marked};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use viewer_engine::{
    CancelToken, Command, FilmFacts, FrameHeader, FrameMaker, FrameSource, ImageInfo,
    Interpolation, LoadError, LoadedFrame, Viewport, WindowChoice, Zoom,
};
use viewer_film::Picture;
use viewer_library::{FrameEntry, Library, SeriesId, SeriesRow, StudyId};
use viewer_types::FrameRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// All that a view had on the screen.
    Shown,
    /// The image of its active tile.
    Image,
    KeyImages,
    /// Without those of other patients whose studies are merged into this one.
    KeyImagesOfPatient,
    Series(SeriesId),
    AllSeries,
}

/// What the images depend on.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub study: StudyId,
    pub shown: Option<SavedView>,
    pub what: What,
    /// Of a series only the first image and every n-th after it.
    pub every: usize,
    /// Enlarged images stay enlarged. Otherwise all of each image is shown.
    pub same_part: bool,
    /// The shutters of files are on, where a tile has no choice of its own.
    pub shutter: bool,
    /// For series that no tile shows.
    pub smooth: bool,
    /// Pictures of a window for volumes, instead of all of these.
    pub made: Option<Arc<Made>>,
}

/// An image of a series, from 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Which of the series that were collected.
    pub part: usize,
    pub place: usize,
    pub key_image: bool,
    /// Whose image it is. Not the study that was ordered when it belongs to one that was merged
    /// into that.
    pub study: Option<StudyId>,
}

#[derive(Clone, Debug, Default)]
pub struct Collected {
    pub pictures: Vec<Picture>,
    /// Images whose files cannot be read.
    pub unreadable: usize,
    /// Which image each of the pictures is.
    pub places: Vec<Place>,
    /// What makes each of the pictures, and its place there. None for those of the files.
    pub made: Vec<Option<(Arc<Remade>, usize)>>,
    /// Number and description of each series.
    pub series: Vec<(Option<i32>, String)>,
    /// The images that cannot be read.
    pub lost: Vec<(Place, FrameRef)>,
    /// What the user has to know about the videos among them.
    pub notes: Vec<String>,
    /// The ROIs on each of the pictures. The choices say which of them are printed.
    pub drawings: Vec<Arc<[Drawing]>>,
    /// ROIs on other images than these.
    pub elsewhere: usize,
}

/// Images of one series, by their place in it.
struct Part<'a> {
    row: &'a SeriesRow,
    /// How its tile shows it.
    tile: Option<&'a SavedPicture>,
    entries: Vec<FrameEntry>,
    places: Vec<usize>,
    /// What the tile does to them.
    made: Option<Arc<Remade>>,
}

/// Reads the header of each image. `progress` gets the number of those that are done, and of
/// all.
pub fn collect(
    library: &Library,
    source: &dyn FrameSource,
    order: &Order,
    rois: Option<&Sheet>,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Collected, String> {
    if let Some(made) = &order.made {
        return made.collect(library, cancel);
    }
    let tiles = order.shown.as_ref().map(SavedView::pictures);
    let tiles = tiles.unwrap_or_default();
    let active = order.shown.as_ref().map_or(0, SavedView::active);
    let active = tiles.get(active).and_then(Option::as_ref);
    let mut rows = library.series(order.study).map_err(|e| e.to_string())?;
    let whose: HashMap<_, _> = library
        .study_files(order.study)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|f| (f.image, f.study))
        .collect();
    // Files with ROIs are no images of the patient, their ROIs are drawn on the images.
    rows.retain(|r| !is_roi_series(r));
    let shown = tiles.iter().flatten().map(|t| t.series);
    let marked: Vec<_> = shown
        .filter_map(|id| marked::row_of(order.study, &rows, id))
        .collect();
    let every = order.every.max(1);
    let row = |id: SeriesId| rows.iter().chain(&marked).find(|r| r.id == id);
    let tile = |id: SeriesId| {
        let all = tiles.iter().flatten();
        active.into_iter().chain(all).find(|t| t.series == id)
    };

    // Two series over each other have two windows and more. There is a picture of them as soon
    // as the user makes one out of both.
    let fused = |t: &&SavedPicture| t.fused;
    let two = match order.what {
        What::Shown => tiles.iter().flatten().any(|t| fused(&t)),
        What::Image => active.as_ref().is_some_and(fused),
        _ => false,
    };
    if two {
        return Err(
            "The view shows a fusion of two series. Choose \u{201c}Flatten Fused Image\u{201d} \
                    there to print it as it is, or print the series."
                .into(),
        );
    }

    let mut parts = Vec::new();
    let mut videos = Videos::default();
    let as_shown = matches!(order.what, What::Shown | What::Image);
    let mut unmade: Option<String> = None;
    let mut add =
        |row, tile: Option<_>, places: &dyn Fn(&[FrameEntry]) -> Vec<usize>, all: bool| {
            let row: &SeriesRow = row;
            let entries = marked::frame_entries(library, order.study, row.id)?;
            let mut entries: Vec<FrameEntry> = entries;
            let mut whole = entries.clone();
            if let Some(order) = tile.and_then(|t: &SavedPicture| t.order.as_ref()) {
                order.arrange(&mut whole);
            }
            if !all && tile.is_some_and(|t: &SavedPicture| t.only_key_images) {
                entries.retain(|e| e.key_image);
            }
            if let Some(part) = tile.and_then(|t| t.part.as_ref()).filter(|_| !all) {
                entries.retain(|e| part.contains(&(e.image.0, e.source.frame)));
            }
            videos.ask(&entries, source, cancel);
            let count = |e: &FrameEntry| Some(videos.facts.get(&e.source.path)?.frames);
            let mut entries = films::with_all_frames(entries, count);
            if let Some(order) = tile.and_then(|t| t.order.as_ref()) {
                order.arrange(&mut entries);
            }
            let mut places = places(&entries);
            // Pages of excuses are of no use.
            places.retain(|p| !videos.failed.contains(&entries[*p].source.path));
            let made = tile.and_then(|t| {
                // Of a whole series there are the single images.
                let slab = t.slab.filter(|_| as_shown);
                Remade::of(&t.changes, &t.joined, slab, &entries, &whole)
            });
            let made = match made {
                // On the screen the user sees what is meant.
                Some(Err(why)) if as_shown => return Err(why),
                Some(Err(why)) => {
                    unmade.get_or_insert(why);
                    None
                }
                made => made.and_then(Result::ok).map(Arc::new),
            };
            parts.push(Part {
                row,
                tile,
                entries,
                places,
                made,
            });
            Ok::<_, String>(())
        };
    let some = |entries: &[FrameEntry]| (0..entries.len()).step_by(every).collect();
    match order.what {
        What::Shown => {
            for tile in tiles.iter().flatten() {
                let count = tile.images.iter().product::<u32>() as usize;
                let shown = |e: &[FrameEntry]| (tile.first..e.len()).take(count).collect();
                if let Some(row) = row(tile.series) {
                    add(row, Some(tile), &shown, false)?;
                }
            }
        }
        What::Image => {
            let tile = active.ok_or("No image was on the screen.")?;
            let last = |e: &[FrameEntry]| e.len().checked_sub(1);
            let one = |e: &[FrameEntry]| {
                let at = last(e).map(|last| tile.viewport.state().frame.min(last));
                at.into_iter().collect()
            };
            if let Some(row) = row(tile.series) {
                add(row, Some(tile), &one, false)?;
            }
        }
        What::KeyImages | What::KeyImagesOfPatient => {
            let of_all = order.what == What::KeyImages;
            let theirs = |r: &&SeriesRow| r.merged_from.as_ref().is_some_and(|m| m.other_patient);
            let keys = |e: &[FrameEntry]| (0..e.len()).filter(|i| e[*i].key_image).collect();
            for row in rows
                .iter()
                .filter(|r| r.key_image_count > 0 && (of_all || !theirs(r)))
            {
                add(row, tile(row.id), &keys, true)?;
            }
        }
        What::Series(id) => {
            let row = row(id).ok_or("The series is not in the library any more.")?;
            add(row, tile(id), &some, true)?;
        }
        What::AllSeries => {
            for row in rows.iter().filter(|r| r.frame_count > 0) {
                add(row, tile(row.id), &some, true)?;
            }
        }
    }

    let total = parts.iter().map(|p| p.places.len()).sum();
    let mut notes = videos.notes;
    let thick = |p: &Part| p.tile.is_some_and(|t| t.slab.is_some());
    if !as_shown && parts.iter().any(thick) {
        notes.push("These are the single images, not the thick slab of the view.".into());
    }
    if parts.iter().any(|p| p.tile.as_ref().is_some_and(fused)) {
        notes.push("The series is shown without the other one that is fused with it.".into());
    }
    if let Some(why) = unmade {
        notes.push(format!(
            "These are the images of the files, without what the view does to them. {why}"
        ));
    }
    let made = |p: &Part| p.made.as_ref().and(p.tile?.changes.told());
    if let Some(changes) = parts.iter().find_map(made) {
        notes.push(format!(
            "The images are changed as in the view, and say so: {changes}."
        ));
    }
    let mut collected = Collected {
        notes,
        series: parts
            .iter()
            .map(|p| (p.row.series_number, p.row.description.clone()))
            .collect(),
        ..Collected::default()
    };
    let mut done = 0;
    let mut seen = HashSet::new();
    let mut rois_here = 0;
    for (number, part) in parts.iter().enumerate() {
        let mut viewport: Option<Viewport> = None;
        for place in &part.places {
            if cancel.is_cancelled() {
                return Err("Cancelled.".into());
            }
            let entry = &part.entries[*place];
            let of_series = Place {
                part: number,
                place: *place,
                key_image: entry.key_image,
                study: whose.get(&entry.image).copied(),
            };
            let header = match &part.made {
                None => source.header(&entry.source).map(Arc::new),
                Some(made) => made.header(source, *place),
            };
            match header {
                Ok(header) => {
                    // As the first image that can be read asks for.
                    let shared = viewport
                        .get_or_insert_with(|| part.viewport(source, &header, order, cancel));
                    let mut viewport = shared.clone();
                    viewport.apply_unrecorded(Command::GoTo(*place));
                    let (image, frame) = (entry.image, entry.source.frame);
                    let view = viewport.showing(*place, info(&header)).view();
                    let to_image = |way: [f64; 2]| {
                        let (points, size) = (part.tile?.points?, viewport.size());
                        let way = std::array::from_fn(|i| way[i] * size[i] / points[i]);
                        Some(view?.screen_to_pixel(size).vector(way))
                    };
                    let thick =
                        header.slab.is_some() && rois.is_some_and(|r| r.count_on(image, frame) > 0);
                    // ROIs measure the slab, but nothing that was done to it.
                    let thick = part.made.as_ref().filter(|_| thick);
                    let thick = thick.and_then(|m| m.make(source, *place, cancel).ok());
                    let thick = thick.map(|m| {
                        let m = Arc::new(m);
                        Measured(m.before.clone().unwrap_or(m))
                    });
                    let values = thick.as_ref().map_or(source, |t| t);
                    let drawings =
                        rois.map(|r| r.drawings(image, frame, values, cancel, &to_image));
                    collected.drawings.push(drawings.unwrap_or_default().into());
                    if seen.insert((image, frame)) {
                        rois_here += rois.map_or(0, |r| r.count_on(image, frame));
                    }
                    collected.places.push(of_series);
                    let shutter = match part.tile {
                        Some(tile) => tile.changes.shutter.of(&header, order.shutter),
                        None => Shutters::of_file(&header, order.shutter),
                    };
                    let made = part.made.as_ref();
                    let made = made.map(|made| (Arc::clone(made), *place));
                    collected.made.push(made);
                    collected.pictures.push(Picture {
                        shutter,
                        source: entry.source.clone(),
                        header,
                        maker: part.made.as_ref().map(|made| {
                            let one: Arc<dyn FrameMaker> =
                                Arc::new(OneOf(Arc::clone(made), *place));
                            one
                        }),
                        viewport,
                        marks: [].into(),
                        withheld: 0,
                    });
                }
                Err(_) => {
                    collected.unreadable += 1;
                    collected.lost.push((of_series, entry.source.clone()));
                }
            }
            done += 1;
            progress(done, total);
        }
    }
    collected.elsewhere = rois.map_or(0, Sheet::len) - rois_here;
    Ok(collected)
}

/// One image, whichever is asked for.
struct Measured(Arc<LoadedFrame>);

impl FrameSource for Measured {
    fn header(&self, _: &FrameRef) -> Result<FrameHeader, LoadError> {
        Ok(FrameHeader::clone(&self.0.header))
    }

    fn decode(&self, _: &FrameRef, _: &CancelToken) -> Result<LoadedFrame, LoadError> {
        Ok(LoadedFrame::clone(&self.0))
    }
}

#[derive(Default)]
struct Videos {
    facts: HashMap<PathBuf, Arc<FilmFacts>>,
    /// They cannot be played.
    failed: HashSet<PathBuf>,
    notes: Vec<String>,
}

impl Videos {
    /// Reads those among the files, because their headers can be wrong about the frames.
    fn ask(&mut self, entries: &[FrameEntry], source: &dyn FrameSource, cancel: &CancelToken) {
        let mut last = None;
        for entry in entries {
            let path = &entry.source.path;
            if last.replace(path) == Some(path)
                || cancel.is_cancelled()
                || self.facts.contains_key(path)
                || self.failed.contains(path)
                || !source.header(&entry.source).is_ok_and(|h| h.file.video)
            {
                continue;
            }
            let facts = films::films().read_facts(path, &|| cancel.is_cancelled());
            let notes = match facts {
                Some(Ok(facts)) => {
                    let notes = facts.notes.clone();
                    self.facts.insert(path.clone(), facts);
                    notes
                }
                Some(Err(e)) => {
                    self.failed.insert(path.clone());
                    vec![format!("A video is left out: {e}")]
                }
                None => Vec::new(),
            };
            for note in notes {
                if !self.notes.contains(&note) {
                    self.notes.push(note);
                }
            }
        }
    }
}

impl Part<'_> {
    /// For all of its images.
    fn viewport(
        &self,
        source: &dyn FrameSource,
        header: &FrameHeader,
        order: &Order,
        cancel: &CancelToken,
    ) -> Viewport {
        debug_assert!(self.row.frame_count > 0);
        let Some(tile) = self.tile else {
            let mut viewport = Viewport::new(self.entries.len(), [1.0; 2]);
            if !order.smooth {
                viewport.apply_unrecorded(Command::SetInterpolation(Interpolation::Nearest));
            }
            self.base(source, &mut viewport, cancel);
            return viewport;
        };
        let state = tile.viewport.state();
        let mut viewport = Viewport::new(self.entries.len(), tile.viewport.size());
        // The part that is enlarged was chosen on an image of this size.
        let shown = self
            .entries
            .iter()
            .filter(|e| !tile.only_key_images || e.key_image)
            .filter(|e| {
                let part = tile.part.as_ref();
                part.is_none_or(|p| p.contains(&(e.image.0, e.source.frame)))
            });
        let shown = shown.clone().nth(state.frame);
        let shown = shown.and_then(|e| source.header(&e.source).ok());
        viewport.set_image(info(shown.as_ref().unwrap_or(header)));
        if state.flip_h {
            viewport.apply_unrecorded(Command::FlipHorizontal);
        }
        if state.flip_v {
            viewport.apply_unrecorded(Command::FlipVertical);
        }
        for command in [
            Command::SetWindow(state.window),
            Command::SetInvert(state.invert),
            Command::SetRotation(state.rotation),
            Command::SetInterpolation(state.interpolation),
            Command::SetClut(state.clut.clone()),
        ] {
            viewport.apply_unrecorded(command);
        }
        if order.same_part {
            viewport.apply_unrecorded(Command::SetZoom(state.zoom));
            viewport.apply_unrecorded(Command::SetCenter(state.center));
        }
        if state.window == WindowChoice::Default {
            // That of the image which was opened first, whatever is printed.
            match tile.seen {
                Some(seen) => {
                    let choice = WindowChoice::Fixed(seen);
                    viewport.apply_unrecorded(Command::SetWindow(choice));
                }
                None => self.base(source, &mut viewport, cancel),
            }
        }
        viewport
    }

    /// The window of the first image that can be read, as when the series is opened.
    fn base(&self, source: &dyn FrameSource, viewport: &mut Viewport, cancel: &CancelToken) {
        let mut images = self.entries.iter().enumerate().take(3);
        let first = images.find_map(|(i, e)| match &self.made {
            None => source.decode(&e.source, cancel).ok(),
            Some(made) => made.make(source, i, cancel).ok(),
        });
        if let Some(first) = first {
            viewport.set_image(ImageInfo::of(&first));
        }
    }
}

/// Size and shape only.
fn info(header: &FrameHeader) -> ImageInfo {
    ImageInfo {
        size: [header.width, header.height],
        pixel_aspect: header.pixel_aspect,
        window: None,
        function: Default::default(),
        lut_range: None,
        range: None,
        usual: None,
        fractional: false,
    }
}

/// Whether a view has something enlarged or moved, so that there is a choice.
pub fn has_parts(view: &SavedView) -> bool {
    let pictures = view.pictures();
    let states = pictures.iter().flatten().map(|p| p.viewport.state());
    states
        .into_iter()
        .any(|s| s.zoom != Zoom::Fit || s.center.is_some())
}
