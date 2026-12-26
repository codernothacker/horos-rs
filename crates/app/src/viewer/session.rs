//! What a view shows, in a form that can be written to a file, so that the program can show
//! it again after a new start.
//!
//! Library ids and view settings only: nothing in here may name a patient.
//!
//! New values get a field with a default. A file from another version is then read as far as
//! it is understood: unknown fields are ignored, and missing or damaged ones are the default.
//! Raise [`VERSION`] only when an old field gets another meaning.

use super::arranged::Arranged;
use super::changes::SavedChanges;
use super::fusion::SavedOver;
use super::order::SavedOrder;
use super::phases::KeptPhase;
use super::remade::Joined;
use super::slab::{SavedSlab, Slab};
use super::{Kept, StudyView, Tile};
use crate::tasks::Services;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use viewer_engine::{Clut, Command, Grid, Interpolation, Viewport, WindowChoice, Windowing, Zoom};
use viewer_library::{FrameEntry, Library, SeriesId, StudyId};
use viewer_types::{VoiFunction, Window};

const VERSION: u32 = 1;
/// 0 was along the normal, whatever the numbers of the images are.
const ORDER: u32 = 1;
/// More rows or columns than any layout has. The file may be damaged.
const MOST: u32 = 16;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedView {
    #[serde(deserialize_with = "lenient")]
    version: u32,
    #[serde(deserialize_with = "lenient")]
    study: i64,
    /// The rule that puts the images of a series in order, which [`SavedTile::image`] counts
    /// by. See [`SavedView::follow_order`].
    #[serde(deserialize_with = "lenient")]
    order: u32,
    /// Rows and columns.
    #[serde(deserialize_with = "lenient")]
    layout: [u32; 2],
    #[serde(deserialize_with = "lenient")]
    active: usize,
    /// The active tile is shown alone.
    #[serde(deserialize_with = "lenient")]
    enlarged: bool,
    /// None for an empty one.
    #[serde(deserialize_with = "lenient")]
    tiles: Vec<Option<SavedTile>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct SavedTile {
    #[serde(deserialize_with = "lenient")]
    series: i64,
    /// From 0.
    #[serde(deserialize_with = "lenient")]
    image: usize,
    #[serde(deserialize_with = "lenient")]
    window: SavedWindow,
    /// The values that `window` came to. Only for [`SavedPicture`].
    #[serde(deserialize_with = "lenient")]
    seen: SavedWindow,
    /// Width and height of one image in screen pixels, and pixels per point. 0 when it was
    /// never drawn. Only for [`SavedPicture`].
    #[serde(deserialize_with = "lenient")]
    size: [f64; 2],
    #[serde(deserialize_with = "lenient")]
    scale: f64,
    #[serde(deserialize_with = "lenient")]
    invert: bool,
    #[serde(deserialize_with = "lenient")]
    flip_h: bool,
    #[serde(deserialize_with = "lenient")]
    flip_v: bool,
    #[serde(deserialize_with = "lenient")]
    rotation: f64,
    /// Screen pixels per column. None shows the whole image.
    #[serde(deserialize_with = "lenient")]
    zoom: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    interpolation: Interpolation,
    /// Image coordinate in the middle, if it was moved.
    #[serde(deserialize_with = "lenient")]
    center: Option<[f64; 2]>,
    /// Rows and columns of images side by side.
    #[serde(deserialize_with = "lenient")]
    images: [u32; 2],
    /// The first of these.
    #[serde(deserialize_with = "lenient")]
    first: usize,
    #[serde(deserialize_with = "lenient")]
    only_key_images: bool,
    /// All images of a series in time in one row, without phases.
    #[serde(deserialize_with = "lenient")]
    one_row: bool,
    /// One of the tiles with all phases side by side.
    #[serde(deserialize_with = "lenient")]
    held: bool,
    /// The images of the phase that was shown. Only for [`SavedPicture`]: `image` and `first`
    /// count all images of the series.
    #[serde(skip)]
    phase: Option<KeptPhase>,
    /// Several images in one.
    #[serde(deserialize_with = "lenient")]
    slab: Option<SavedSlab>,
    /// Another series on top.
    #[serde(deserialize_with = "lenient")]
    over: Option<SavedOver>,
    /// What was done to the values.
    #[serde(deserialize_with = "lenient")]
    changes: SavedChanges,
    /// Only for [`SavedPicture`], and only while the program runs.
    #[serde(skip)]
    joined: Joined,
    /// Another order than that of the library. The places of images count by it.
    #[serde(deserialize_with = "lenient")]
    sorted: Option<SavedOrder>,
    /// What it is made of, when it is no series of the library. Then `series` is the first of
    /// those that it is made of.
    #[serde(deserialize_with = "lenient")]
    arranged: Option<Arranged>,
    /// Name of the colour table.
    #[serde(deserialize_with = "lenient")]
    colors: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
enum SavedWindow {
    #[default]
    Default,
    PerFrame,
    AutoRange,
    Fixed {
        center: f64,
        width: f64,
        function: SavedFunction,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum SavedFunction {
    Linear,
    LinearExact,
    Sigmoid,
    Lut,
}

/// The default for a value that cannot be read, so that it does not take the others along.
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

impl SavedView {
    /// None when the values may have another meaning.
    pub fn study(&self) -> Option<StudyId> {
        (self.version == VERSION).then_some(StudyId(self.study))
    }

    /// Views of versions before count the images in another order. Afterwards they show the same
    /// images as then; where those cannot be found, the first one of the series. Asks the
    /// library, but only once for each view.
    pub fn follow_order(&mut self, library: &Library) {
        if self.order >= ORDER {
            return;
        }
        self.order = ORDER;
        for tile in self.tiles.iter_mut().flatten() {
            let series = SeriesId(tile.series);
            let places = |entries: Vec<FrameEntry>| -> Vec<_> {
                let shown = entries
                    .into_iter()
                    .filter(|e| e.key_image || !tile.only_key_images);
                shown.map(|e| (e.image, e.source.frame)).collect()
            };
            let before = library.frame_entries_before(series).map(places);
            let now = library.frame_entries(series).map(places);
            let image = match (before, now) {
                (Ok(before), Ok(now)) if before == now => continue,
                (Ok(before), Ok(now)) => {
                    // A slab begins with the image that is on the screen, and now it goes on
                    // the other way.
                    let slab = tile.slab.map_or(1, |s| s.slab().images.max(1));
                    let shown = before.iter().skip(tile.image).take(slab);
                    let places = shown.map(|p| now.iter().position(|n| n == p));
                    places.min().flatten()
                }
                _ => None,
            };
            // The image stays in its place among those beside it, as far as there are any.
            let left = tile.image.saturating_sub(tile.first);
            tile.image = image.unwrap_or(0);
            tile.first = tile.image.saturating_sub(left);
        }
    }

    /// Rows and columns, for example for a page that shows the same. One tile when that one
    /// covers the others.
    pub fn grid(&self) -> [u32; 2] {
        if self.enlarged {
            return [1, 1];
        }
        self.layout.map(|n| n.clamp(1, MOST))
    }

    /// Without what is only known of tiles that were drawn: their size, and the window seen.
    #[cfg(test)]
    pub fn without_measures(&self, of: impl Fn(usize) -> bool) -> Self {
        let mut view = self.clone();
        for (i, tile) in view.tiles.iter_mut().enumerate() {
            if let Some(tile) = tile.as_mut().filter(|_| of(i)) {
                tile.seen = SavedWindow::Default;
                (tile.size, tile.scale) = Default::default();
            }
        }
        view
    }

    /// The place of the active tile in [`Self::pictures`].
    pub fn active(&self) -> usize {
        if self.enlarged { 0 } else { self.active }
    }

    /// The tiles of [`Self::grid`], row by row: the series, and how it is shown. None for an
    /// empty one. The frame of the viewport is the place in the series, or among its key
    /// images when `only_key_images` is set.
    pub fn pictures(&self) -> Vec<Option<SavedPicture>> {
        let all = self.tiles.iter().enumerate();
        let shown = all.filter(|(i, _)| !self.enlarged || *i == self.active);
        let picture = |tile: &SavedTile| SavedPicture {
            series: tile.shown_series(),
            viewport: tile.on_screen(),
            points: tile.points(),
            seen: tile.seen.fixed(),
            images: tile.images.map(|n| n.clamp(1, MOST)),
            first: tile.place()[1],
            part: tile.phase.as_ref().map(|p| Arc::clone(&p.images)),
            only_key_images: tile.only_key_images,
            slab: tile.slab.map(SavedSlab::slab),
            fused: tile.over.is_some() && !tile.changes.joins(),
            changes: tile.changes.clone(),
            joined: tile.joined.clone(),
            order: tile.sorted.clone(),
        };
        let mut pictures: Vec<_> = shown.map(|(_, t)| t.as_ref().map(picture)).collect();
        let [rows, columns] = self.grid();
        pictures.resize_with((rows * columns) as usize, || None);
        pictures
    }
}

/// One tile of a [`SavedView`].
#[derive(Clone)]
pub struct SavedPicture {
    pub series: SeriesId,
    /// Its size is that of one image in screen pixels, or 1 x 1 when it was never drawn.
    pub viewport: Viewport,
    /// The same size in points.
    pub points: Option<[f64; 2]>,
    /// The window that was on the screen. None for colours, and as long as no image was there.
    pub seen: Option<Windowing>,
    /// Rows and columns of images in this tile.
    pub images: [u32; 2],
    /// The first of them, counted as the frame of the viewport, which is among them.
    pub first: usize,
    pub only_key_images: bool,
    /// Of the phase that is shown, by file and frame. Places of images count these only.
    pub part: Option<Arc<HashSet<(i64, u32)>>>,
    pub slab: Option<Slab>,
    /// Another series lies on top, and is not in the pixels.
    pub fused: bool,
    /// What was done to the values. The window is one for these.
    pub changes: SavedChanges,
    pub joined: Joined,
    /// Places of images count by this one.
    pub order: Option<SavedOrder>,
}

impl SavedTile {
    fn new(series: SeriesId, kept: &Kept) -> Self {
        let state = kept.viewport.state();
        let arranged = Arranged::of(series);
        let base = arranged.as_ref().and_then(Arranged::base);
        Self {
            series: base.unwrap_or(series).0,
            arranged,
            image: kept.phase.as_ref().map_or(state.frame, |p| p.image),
            window: SavedWindow::new(state.window),
            seen: kept.viewport.windowing().map_or(SavedWindow::Default, |w| {
                SavedWindow::new(WindowChoice::Fixed(w))
            }),
            size: kept.viewport.size(),
            scale: kept.scale,
            invert: state.invert,
            flip_h: state.flip_h,
            flip_v: state.flip_v,
            rotation: state.rotation,
            zoom: match state.zoom {
                Zoom::Fit => None,
                Zoom::Scale(scale) => Some(scale),
            },
            interpolation: state.interpolation,
            center: state.center,
            images: [kept.grid.rows(), kept.grid.columns()],
            first: kept.phase.as_ref().map_or(kept.first, |p| p.first),
            only_key_images: kept.only_keys,
            one_row: kept.one_row,
            held: kept.held,
            phase: kept.phase.clone(),
            slab: kept.slab.map(SavedSlab::from),
            over: kept.over.clone(),
            changes: kept.changes.clone(),
            joined: kept.joined.clone(),
            sorted: kept.order.clone(),
            colors: match &state.clut {
                Clut::Gray => None,
                Clut::Named(name) => Some(name.clone()),
            },
        }
    }

    /// The commands refuse values that make no sense.
    fn viewport(&self) -> Viewport {
        let mut viewport = Viewport::new(self.image.saturating_add(1), [1.0, 1.0]);
        if self.flip_h {
            viewport.apply(Command::FlipHorizontal);
        }
        if self.flip_v {
            viewport.apply(Command::FlipVertical);
        }
        for command in [
            Command::GoTo(self.image),
            Command::SetWindow(self.window.choice()),
            Command::SetInvert(self.invert),
            Command::SetRotation(self.rotation),
            Command::SetInterpolation(self.interpolation),
            Command::SetZoom(self.zoom.map_or(Zoom::Fit, Zoom::Scale)),
            Command::SetCenter(self.center),
            Command::SetClut(self.colors.clone().map_or(Clut::Gray, Clut::Named)),
        ] {
            viewport.apply(command);
        }
        viewport
    }
}

impl SavedTile {
    fn shown_series(&self) -> SeriesId {
        let own = self.arranged.as_ref().and_then(Arranged::id);
        own.unwrap_or(SeriesId(self.series))
    }

    /// The image, and the first one of those side by side, among the images that are shown.
    fn place(&self) -> [usize; 2] {
        match &self.phase {
            Some(phase) => phase.shown,
            None => [self.image, self.first.min(self.image)],
        }
    }

    fn points(&self) -> Option<[f64; 2]> {
        let good = |v: &f64| v.is_finite() && *v > 1.0;
        let known = self.size.iter().all(good) && self.scale.is_finite() && self.scale > 0.0;
        known.then(|| self.size.map(|v| v / self.scale))
    }

    /// With the size that it had.
    fn on_screen(&self) -> Viewport {
        let mut viewport = self.viewport();
        if self.phase.is_some() {
            let image = self.place()[0];
            viewport.renumber(image.saturating_add(1), |_| image);
        }
        if self.points().is_some() {
            viewport.resize(self.size);
        }
        viewport
    }
}

impl SavedWindow {
    fn new(choice: WindowChoice) -> Self {
        match choice {
            WindowChoice::Default => Self::Default,
            WindowChoice::PerFrame => Self::PerFrame,
            WindowChoice::AutoRange => Self::AutoRange,
            WindowChoice::Fixed(w) => Self::Fixed {
                center: w.window.center,
                width: w.window.width,
                function: match w.function {
                    VoiFunction::Linear => SavedFunction::Linear,
                    VoiFunction::LinearExact => SavedFunction::LinearExact,
                    VoiFunction::Sigmoid => SavedFunction::Sigmoid,
                    VoiFunction::Lut => SavedFunction::Lut,
                },
            },
        }
    }

    fn choice(self) -> WindowChoice {
        match self {
            Self::Default => WindowChoice::Default,
            Self::PerFrame => WindowChoice::PerFrame,
            Self::AutoRange => WindowChoice::AutoRange,
            Self::Fixed {
                center,
                width,
                function,
            } => WindowChoice::Fixed(Windowing {
                window: Window { center, width },
                function: match function {
                    SavedFunction::Linear => VoiFunction::Linear,
                    SavedFunction::LinearExact => VoiFunction::LinearExact,
                    SavedFunction::Sigmoid => VoiFunction::Sigmoid,
                    SavedFunction::Lut => VoiFunction::Lut,
                },
            }),
        }
    }

    fn fixed(self) -> Option<Windowing> {
        match self.choice() {
            WindowChoice::Fixed(w) => Some(w),
            _ => None,
        }
    }
}

impl StudyView {
    pub fn save(&self) -> SavedView {
        if let Some(saved) = &self.saved {
            return saved.clone();
        }
        let tile = |tile: &Tile| {
            let kept = match tile {
                Tile::Open(content) => content.keep(),
                Tile::Waiting(request, _) => {
                    let before = self.before.iter().find(|b| b.0 == *request);
                    before.map(|b| b.1.clone()).unwrap_or_default()
                }
                Tile::Empty | Tile::Failed(..) => Kept::default(),
            };
            Some(SavedTile::new(tile.series()?, &kept))
        };
        SavedView {
            version: VERSION,
            order: ORDER,
            study: self.study.0,
            layout: [self.grid.rows(), self.grid.columns()],
            active: self.active,
            enlarged: self.enlarged.is_some(),
            tiles: self.tiles.iter().map(tile).collect(),
        }
    }

    /// Call right after [`Self::open`]. The tiles follow when the study has been read.
    pub fn restore(&mut self, saved: SavedView) {
        if saved.study() == Some(self.study) {
            self.saved = Some(saved);
        }
    }

    /// The study has been read. Tiles whose series does not exist any more stay empty, and an
    /// image that does not becomes the last one there is. Returns whether something is shown.
    pub(super) fn show_saved(&mut self, services: Services) -> bool {
        let Some(saved) = self.saved.take() else {
            return false;
        };
        let [rows, columns] = saved.layout.map(|n| n.clamp(1, MOST));
        self.grid = Grid::new(rows, columns);
        self.laid_out = true;
        self.hung.shown_as_saved();
        self.tiles.clear();
        self.tiles.resize_with(self.grid.cells(), Tile::default);
        self.active = saved.active.min(self.tiles.len() - 1);
        let alone = saved.enlarged && self.tiles.len() > 1;
        self.enlarged = alone.then_some(self.active);
        for (i, tile) in saved.tiles.iter().enumerate().take(self.tiles.len()) {
            let Some(tile) = tile else {
                continue;
            };
            match &tile.arranged {
                Some(arranged) => self.arrange(i, arranged, services),
                None => self.show_series(i, SeriesId(tile.series), services),
            }
            if let Tile::Waiting(request, _) = self.tiles[i] {
                let [rows, columns] = tile.images.map(|n| n.clamp(1, MOST));
                let kept = Kept {
                    viewport: tile.viewport(),
                    source: None,
                    grid: Grid::new(rows, columns),
                    only_keys: tile.only_key_images,
                    slab: tile.slab.map(SavedSlab::slab),
                    over: tile.over.clone(),
                    changes: tile.changes.clone(),
                    joined: Joined::default(),
                    order: tile.sorted.clone(),
                    scale: 0.0,
                    first: tile.first,
                    meaning: None,
                    windows: Vec::new(),
                    phase: None,
                    one_row: tile.one_row,
                    held: tile.held,
                };
                self.before.push((request, kept));
            }
        }
        let any = self.tiles.iter().any(|t| t.series().is_some());
        // With nothing at all it is damage, and the study opens as always.
        self.hung.keeps_empty = any;
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use serde_json::{Value, json};

    #[test]
    fn a_view_comes_back_as_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
        app(&mut p).report = None;
        open(&mut p, "EX-0100");
        let id = view(app(&mut p)).unwrap().id;
        app(&mut p).set_layout(id, 2, 2);
        until(&mut p, "tiles", |a| view(a).unwrap().settled());
        let v = app(&mut p).view_mut(id).unwrap();
        v.activate(0);
        for command in [
            Command::GoTo(1),
            Command::DragWindow { dx: 40.0, dy: 9.0 },
            Command::FlipHorizontal,
            Command::Rotate(1.0),
            Command::ToggleInvert,
            Command::SetZoom(Zoom::Scale(2.5)),
            Command::Pan { dx: 30.0, dy: -7.0 },
            Command::SetClut(Clut::Named("Viridis".into())),
        ] {
            v.apply(command);
        }
        v.set_images(1, 2);
        v.toggle_enlarged();
        until(&mut p, "image", |a| view(a).unwrap().settled());
        let saved = view(app(&mut p)).unwrap().save();
        let study = saved.study().unwrap();
        // What printing gets of it.
        let shown = view(app(&mut p)).unwrap();
        let series = shown.tiles[shown.active].series().unwrap();
        let state = shown.active().unwrap().viewport.state().clone();
        let alone = saved.pictures();
        assert_eq!((saved.grid(), alone.len()), ([1, 1], 1));
        let picture = alone[0].as_ref().unwrap();
        assert_eq!((picture.series, picture.images), (series, [1, 2]));
        // The row began with the second image when it was made.
        assert_eq!((picture.first, saved.active()), (1, 0));
        assert_eq!(*picture.viewport.state(), state);
        let real = shown.active().unwrap();
        assert_eq!(picture.viewport.size(), real.viewport.size());
        assert!(real.viewport.size()[0] > 100.0);
        assert_eq!(picture.points, Some(real.viewport.size()));
        assert!(picture.seen.is_some());
        assert_eq!(picture.seen, real.viewport.windowing());
        let all = SavedView {
            enlarged: false,
            ..saved.clone()
        };
        assert_eq!((all.grid(), all.pictures().len()), ([2, 2], 4));
        // The window of the file is not known without reading it, but it was on the screen.
        let others: Vec<_> = all.pictures().into_iter().flatten().collect();
        let shown: Vec<_> = shown.tiles.iter().filter_map(Tile::content).collect();
        assert!(
            others.iter().any(|p| {
                p.viewport.state().window == WindowChoice::Default && p.seen.is_some()
            })
        );
        for (picture, content) in others.iter().zip(shown) {
            assert_eq!(picture.seen, content.viewport.windowing());
        }
        let text = serde_json::to_string(&saved).unwrap();
        for name in ["Example", "EX-", "1.2.", "2.25"] {
            assert!(!text.contains(name), "{name} in {text}");
        }

        let again = |p: &mut Program, saved: Value| {
            let old = view(app(p)).unwrap().id;
            app(p).close_view(old);
            let id = app(p).open(study, None).unwrap();
            let saved: SavedView = serde_json::from_value(saved).unwrap();
            app(p).view_mut(id).unwrap().restore(saved.clone());
            // Also when it is saved before the study has been read.
            if saved.version == VERSION {
                assert_eq!(app(p).view(id).unwrap().save(), saved);
            }
            until(p, "restored", |a| view(a).unwrap().settled());
            view(app(p)).unwrap().save()
        };
        let value = serde_json::to_value(&saved).unwrap();
        // Tiles behind the enlarged one have not been drawn again, and nobody prints them.
        let known = |view: &SavedView| view.without_measures(|i| i != view.active);
        assert_eq!(known(&again(&mut p, value.clone())), known(&saved));

        // A series and an image that are gone, and fields that nobody knows.
        let mut other = value.clone();
        other["later"] = json!({ "sync": true });
        other["tiles"][1]["series"] = json!(987_654);
        other["tiles"][0]["image"] = json!(5000);
        other["tiles"][0]["colour"] = json!("hot");
        other["tiles"][0]["window"] = json!({ "Clever": 7 });
        let now = again(&mut p, other);
        assert_eq!((now.tiles[1].clone(), now.layout), (None, [2, 2]));
        let tile = now.tiles[0].as_ref().unwrap();
        let before = saved.tiles[0].as_ref().unwrap();
        assert!(
            tile.image < 100 && tile.image > before.image,
            "{tile:?} {before:?}"
        );
        assert_eq!(tile.window, SavedWindow::Default);
        assert_eq!((tile.zoom, tile.flip_h), (Some(2.5), true));

        // Nothing usable: the study opens as always.
        for broken in [
            json!({ "version": 1, "study": study.0, "tiles": 5, "layout": "x" }),
            json!({ "version": 1, "study": study.0, "layout": [4_000_000_000_u32, 0] }),
            json!({ "version": 2, "study": study.0, "layout": [2, 2] }),
        ] {
            let now = again(&mut p, broken);
            assert!(now.tiles[0].is_some());
        }
        assert!(serde_json::from_value::<SavedView>(json!({})).is_ok());
    }
}
