//! One tile: a series, how it is shown, and what the mouse does to it.

use super::Settings;
use super::arranged::Arranged;
use super::cell::{Cell, Images};
use super::changes::{Changes, KeptWindow, Meaning, SavedChanges};
use super::cine::Player;
use super::controls;
use super::flat::Shades;
use super::fusion::{Mark, Over, SavedOver};
use super::gpu::{Gfx, table_name};
use super::key_images::KeyImages;
use super::link::{Changed, Follow, Marks, in_short};
use super::made::Recipe;
use super::magnifier::Lens;
use super::mouse::{Buttons, Drag, Scrolling, Turning};
use super::order::{By, SavedOrder};
use super::pet::PetDefaults;
use super::phases::{InTile, KeptPhase};
use super::remade::Joined;
use super::settings::Annotations;
use super::slab::Slab;
use super::text;
use super::text::{Choice, ImageText, Title, image_text};
use crate::browser::series_title;
use crate::films;
use crate::roi::{Canvas, Place};
use crate::theme;
use eframe::egui::{
    self, Align2, Color32, Painter, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};
use std::collections::HashMap;
use std::sync::Arc;
use viewer_engine::{
    AnnotationField, AnnotationInput, AnnotationLine, Command, CursorHit, Edits, Focus,
    FrameHeader, FrameLoader, Grid, Identity, ImageInfo, Interpolation, JoinedHow, LoadedFrame,
    OpeningWindow, Rect as Area, Series, Tiling, ViewState, Viewport, annotation_field,
    color_table, probe,
};
use viewer_library::{FrameEntry, SeriesId, SeriesRow};
use viewer_types::{FrameRef, Vec3};

/// Scroll distance on a trackpad, in points, that counts as one step of a wheel.
const POINTS_PER_SLICE: f32 = 12.0;
/// Between images of one tile, in screen pixels.
const CELL_GAP: f64 = 1.0;

/// How a series is shown, for when its images are read again.
#[derive(Clone, Default)]
pub struct Kept {
    pub viewport: Viewport,
    /// The image that was on screen.
    pub source: Option<FrameRef>,
    /// Images side by side, and the first of them.
    pub grid: Grid,
    pub first: usize,
    pub only_keys: bool,
    pub slab: Option<Slab>,
    pub over: Option<SavedOver>,
    pub changes: SavedChanges,
    /// The other series in the pixels, which is too much for the files of the program.
    pub joined: Joined,
    pub order: Option<SavedOrder>,
    /// Screen pixels per point.
    pub scale: f64,
    /// Of the values on the screen, and the windows that others had.
    pub(super) meaning: Option<Meaning>,
    pub(super) windows: Vec<KeptWindow>,
    /// The images of a phase in time, and how the image and the first one count among all.
    pub(super) phase: Option<KeptPhase>,
    /// See the same fields of [`Content`].
    pub one_row: bool,
    pub held: bool,
}

/// A series in a tile.
pub struct Content {
    pub row: SeriesRow,
    pub(super) series: Series,
    /// Its frame is the current one, also when several images are shown.
    pub viewport: Viewport,
    /// Screen pixels per point when it was last drawn, or 0.
    scale: f64,
    tiling: Tiling,
    /// Several images in one, see `slab.rs`.
    pub(super) slab: Option<Slab>,
    /// Another series on top, see `fusion.rs`.
    pub(super) over: Option<Over>,
    /// To the values, see `changes.rs`.
    pub(super) changes: Changes,
    /// Of the values on the screen, and the windows that others had.
    pub(super) meaning: Option<Meaning>,
    pub(super) windows: Vec<KeptWindow>,
    /// To be done when all files are read, and whether to go to the first image.
    pub(super) sort_soon: Option<(By, bool)>,
    /// To be used when the image is known.
    pub(super) window_soon: Option<OpeningWindow>,
    /// A PET begins as the settings say.
    pub(super) pet_soon: bool,
    /// Those settings, for a PET.
    pub(super) pet: Option<PetDefaults>,
    /// To begin in the middle, if the first image turns out to be empty.
    pub(super) middle_soon: bool,
    /// ROIs lie on the images.
    pub(super) has_rois: bool,
    /// Images with more ROIs than values can be shown.
    pub(super) crowded: Vec<(Place, usize)>,
    /// An image in sight could not be read.
    pub(super) failed: bool,
    /// What must be read about the images, painted after the ROIs.
    above: Vec<Notice>,
    cells: Vec<Cell>,
    /// What the loader was last told. `None` while the tile is not visible.
    focus: Option<Focus>,
    /// Where no controls are, and what these cover at each side of the first image, in screen
    /// pixels.
    free: Rect,
    margins: [f64; 4],
    /// Where the lowest text ends at most, see [`ImageText::line`].
    pub(super) text_line: f32,
    /// The size of the text is for this width at most.
    pub(super) text_width: f32,
    /// The reason why it does not follow, and since when that is written there, in seconds.
    told: Option<(String, f64)>,
    /// Of the last step: positive, negative, or 0.
    direction: i32,
    wheel: f32,
    turning: Turning,
    /// The magnifying glass, and the wheel over it.
    pub(super) lens: Option<Lens>,
    pub(super) lens_turn: f32,
    pub(super) dragging: Option<Drag>,
    /// By the user, since the other tiles followed for the last time.
    pub changed: Changed,
    /// To be done when all positions are known.
    pub follow: Option<Follow>,
    /// The image from which the tiles that scroll together are counted, see [`super::SyncBy`].
    pub(super) linked_at: Option<i64>,
    /// Steps of the wheel, for the view.
    pub(super) steps: i64,
    /// Drawn on top.
    pub marks: Marks,
    pub player: Option<Player>,
    pub key_images: KeyImages,
    /// Phases, see `phases.rs`.
    pub(super) phases: InTile,
    /// The user does not want phases: all images are in one row.
    pub one_row: bool,
    /// One of the tiles that show all phases side by side.
    pub held: bool,
    /// See `true_size.rs`.
    pub(super) true_size: Option<super::true_size::Shown>,
    /// What the series is made of, when it is none of the library, and whether its images have
    /// different frames of reference, as soon as that is known.
    pub(super) arranged: Option<Arranged>,
    pub(super) spaces: Option<bool>,
    /// The pointer is at the mark of the place in the series, and whether it is drawn along.
    pub(super) slider: Option<bool>,
    /// Where it was taken, from its top.
    taken_at: f32,
}

/// What the image asked for is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Shown,
    Loading,
    Stalled,
    Failed(String),
}

#[derive(Default)]
pub enum Tile {
    #[default]
    Empty,
    /// The list of images is being read. The number identifies the request.
    Waiting(u64, SeriesRow),
    Failed(SeriesRow, String),
    Open(Box<Content>),
}

pub struct TileInput<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    pub settings: &'a Settings,
    pub active: bool,
    /// Only with several tiles does the active one need a mark.
    pub mark: ActiveMark,
    /// Without it the corners have all, also at the simple level.
    pub title: Option<&'a Title>,
}

/// Which image the keys and the controls are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveMark {
    /// Another one, or there is no other one.
    None,
    Here,
    /// The one of a study that has not the keys now.
    OfOther,
}

impl TileInput<'_> {
    /// Of the study.
    fn color(&self) -> eframe::egui::Color32 {
        self.title.map_or(theme::ACTIVE, |t| t.color)
    }
}

/// The place of a warning, and it in lines.
type Notice = (Rect, Arc<egui::Galley>);
/// The cell, the text, and how it is shown.
type Fault = (usize, String, Notice);

impl Tile {
    pub fn series(&self) -> Option<SeriesId> {
        match self {
            Self::Empty => None,
            Self::Waiting(_, row) | Self::Failed(row, _) => Some(row.id),
            Self::Open(content) => Some(content.row.id),
        }
    }

    pub fn content(&self) -> Option<&Content> {
        match self {
            Self::Open(content) => Some(content),
            _ => None,
        }
    }

    pub fn content_mut(&mut self) -> Option<&mut Content> {
        match self {
            Self::Open(content) => Some(content),
            _ => None,
        }
    }

    /// Nothing more will change without the user.
    pub fn settled(&self) -> bool {
        match self {
            Self::Empty | Self::Failed(..) => true,
            Self::Waiting(..) => false,
            Self::Open(content) => content.settled(),
        }
    }

    /// First what the mouse does to all tiles, then [`Self::draw`] for all, so that one frame
    /// shows everything that an input changes. The ROI tools can have the main button.
    pub fn input(
        &mut self,
        ui: &Ui,
        rect: Rect,
        response: &Response,
        main_button: bool,
        buttons: Buttons,
        scrolling: Scrolling,
    ) {
        if let Self::Open(content) = self {
            content.input(ui, rect, response, main_button, buttons, scrolling);
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, rect: Rect, response: &Response, input: &TileInput) {
        if !matches!(self, Self::Open(_)) {
            ui.painter().rect_filled(rect, 0.0, theme::IMAGE);
        }
        match self {
            Self::Empty => {
                let text = "Drag a series here";
                theme::notice(ui, rect, text, "", theme::DIM);
            }
            Self::Waiting(..) => theme::notice(ui, rect, "Loading", "", theme::DIM),
            Self::Failed(_, reason) => {
                theme::notice(
                    ui,
                    rect,
                    "This series cannot be opened",
                    reason,
                    theme::ERROR,
                );
            }
            Self::Open(content) => content.draw(ui, rect, response, input),
        }
        match input.mark {
            ActiveMark::None => {}
            ActiveMark::Here => {
                // The dark line keeps it apart from a light image.
                for (rect, width, color) in [
                    (rect.shrink(ACTIVE), 1.0, Color32::from_black_alpha(150)),
                    (rect, ACTIVE, input.color()),
                ] {
                    let line = Stroke::new(width, color);
                    ui.painter()
                        .rect_stroke(rect, 0.0, line, StrokeKind::Inside);
                }
            }
            ActiveMark::OfOther => {
                let line = Stroke::new(1.0, input.color().gamma_multiply(0.6));
                ui.painter()
                    .rect_stroke(rect, 0.0, line, StrokeKind::Inside);
            }
        }
    }
}

impl Content {
    pub fn with(row: SeriesRow, key_images: KeyImages, loader: &FrameLoader) -> Self {
        let frames = key_images.frames();
        let arranged = Arranged::of(row.id);
        Self {
            viewport: Viewport::new(frames.len(), [1.0; 2]),
            series: loader.open(frames),
            row,
            scale: 0.0,
            tiling: Tiling::default(),
            slab: None,
            over: None,
            changes: Changes::default(),
            meaning: None,
            windows: Vec::new(),
            sort_soon: None,
            window_soon: None,
            pet_soon: false,
            pet: None,
            middle_soon: false,
            has_rois: false,
            crowded: Vec::new(),
            failed: false,
            above: Vec::new(),
            cells: vec![Cell::default()],
            focus: None,
            free: Rect::EVERYTHING,
            margins: [0.0; 4],
            text_line: f32::INFINITY,
            text_width: f32::INFINITY,
            told: None,
            direction: 0,
            wheel: 0.0,
            turning: Turning::default(),
            linked_at: None,
            steps: 0,
            lens: None,
            lens_turn: 0.0,
            dragging: None,
            changed: Changed::NOTHING,
            follow: None,
            marks: Marks::default(),
            player: None,
            phases: InTile::with(&key_images, loader),
            key_images,
            one_row: false,
            held: false,
            true_size: None,
            arranged,
            spaces: None,
            slider: None,
            taken_at: 0.0,
        }
    }

    pub fn keep(&self) -> Kept {
        Kept {
            viewport: self.viewport.clone(),
            source: self.source().cloned(),
            grid: self.tiling.grid,
            first: self.tiling.first,
            only_keys: self.key_images.only(),
            slab: self.slab,
            over: self.over.as_ref().map(Over::save),
            changes: self.save_changes(),
            joined: Joined {
                flat: self.changes.flat.clone(),
                less: self.less_ready(),
            },
            order: self.key_images.save_order(),
            scale: self.scale,
            meaning: self.meaning,
            windows: self.windows.clone(),
            phase: self.keep_phase(),
            one_row: self.one_row,
            held: self.held,
        }
    }

    /// Shows the images in the same way as before they were read again.
    pub fn restore(&mut self, kept: &Kept, loader: &FrameLoader) {
        let (before, last) = (&kept.viewport, kept.source.as_ref());
        self.set_grid(kept.grid);
        self.tiling.first = kept.first;
        self.slab = kept.slab;
        self.restore_changes(&kept.changes, loader);
        self.meaning = kept.meaning;
        self.windows.clone_from(&kept.windows);
        let at = |i: &usize| self.series.frame_ref(*i);
        let place = (0..self.series.len()).find(|i| last.is_some() && at(i) == last);
        let old = before.state();
        if before.frame_count() == self.viewport.frame_count() {
            self.viewport = before.clone();
        } else {
            if old.flip_h {
                self.viewport.apply_unrecorded(Command::FlipHorizontal);
            }
            if old.flip_v {
                self.viewport.apply_unrecorded(Command::FlipVertical);
            }
            for command in [
                Command::SetWindow(old.window),
                Command::SetInvert(old.invert),
                Command::SetRotation(old.rotation),
                Command::SetInterpolation(old.interpolation),
                Command::SetClut(old.clut.clone()),
                Command::SetZoom(old.zoom),
                Command::SetCenter(old.center),
            ] {
                self.viewport.apply_unrecorded(command);
            }
        }
        self.go_to(place.unwrap_or(old.frame));
    }

    /// Takes over the images that the series has now. The image on screen stays, and so does
    /// all that the user has set.
    pub fn renew(&mut self, row: SeriesRow, entries: Vec<FrameEntry>, loader: &FrameLoader) {
        self.row = row;
        self.key_images = self.key_images.renewed(entries);
        self.phases.renew(&self.key_images, loader);
        if self.follow_frames(loader)
            && let Some(by) = self.order().by.filter(|_| !self.order().flipped)
        {
            self.sort_soon.get_or_insert((by, false));
        }
    }

    /// The images have another order, or there are more. The one on the screen stays there.
    /// Returns whether something is different.
    pub(super) fn follow_frames(&mut self, loader: &FrameLoader) -> bool {
        let frames = self.key_images.frames();
        let old = (0..self.series.len()).filter_map(|i| self.series.frame_ref(i));
        if frames.iter().eq(old.clone()) {
            return false;
        }
        let mut now: HashMap<&FrameRef, usize> = HashMap::new();
        for (i, frame) in frames.iter().enumerate() {
            now.entry(frame).or_insert(i);
        }
        let last = frames.len().saturating_sub(1);
        // One that is gone gives its place to its successor.
        let places = old.enumerate();
        let places = places.map(|(i, f)| now.get(f).copied().unwrap_or(i.min(last)));
        let places: Vec<usize> = places.collect();
        self.reopen(frames, &places, loader);
        true
    }

    /// Shows these images instead. `places` says for each one from before which it is now.
    pub(super) fn reopen(&mut self, frames: Vec<FrameRef>, places: &[usize], loader: &FrameLoader) {
        let (count, last) = (frames.len(), frames.len().saturating_sub(1));
        let place = |i: usize| places.get(i).copied().unwrap_or(last);
        // The old one is closed after this, so that decoded images stay in memory.
        self.series = loader.open(frames);
        let cell = (self.viewport.state().frame).saturating_sub(self.tiling.first);
        self.viewport.renumber(count, place);
        let frame = self.viewport.state().frame;
        self.tiling.first = frame.saturating_sub(cell);
        self.tiling.show(frame, count);
        for cell in &mut self.cells {
            cell.renumber(place);
        }
        if let Some(player) = &mut self.player {
            player.renumber(count, frame, place);
        }
        if self.focus.take().is_some() {
            self.aim();
        }
    }

    /// Takes over what the videos on the screen say about themselves: frames that the file
    /// header does not count, the speed, and faults.
    pub fn learn(&mut self, loader: &FrameLoader) {
        let mut longer = false;
        for (index, cell) in self.wanted() {
            let Some(entry) = self.key_images.entry(index) else {
                continue;
            };
            let shown = self.cells.get(cell).and_then(Cell::on_screen);
            let film = match shown.filter(|o| o.index == index) {
                Some(shown) => shown.frame.film.clone(),
                // This frame may be the only one that cannot be decoded.
                None if self.is_video(index) => films::films().facts(&entry.source.path),
                None => None,
            };
            let image = entry.image;
            if let Some(film) = film
                && self.key_images.learn(image, &film)
            {
                longer = true;
            }
        }
        if longer {
            self.renew(self.row.clone(), self.key_images.entries(), loader);
            self.take_film_rate();
        }
    }

    fn is_video(&self, index: usize) -> bool {
        let header = self.series.header(index);
        header.is_some_and(|h| h.is_ok_and(|h| h.file.video))
    }

    pub fn index_of(&self, place: &Place) -> Option<usize> {
        self.key_images.index_of(place.image, place.source.frame)
    }

    /// The phase that has this image, whichever is shown.
    pub fn phase_of(&self, place: &Place) -> Option<usize> {
        self.key_images.phase_of(place.image, place.source.frame)
    }

    /// The file and frame asked for.
    pub fn source(&self) -> Option<&FrameRef> {
        self.series.frame_ref(self.viewport.state().frame)
    }

    /// Something that the user does to this tile, and that others may follow. Going to another
    /// image by hand stops a loop.
    pub fn apply(&mut self, command: Command) {
        if matches!(command, Command::GoTo(_) | Command::Scroll(_)) {
            self.stop();
            self.middle_soon = false;
        }
        let before = self.viewport.state().clone();
        self.apply_alone(command);
        self.note(&before);
    }

    /// The current image, from 0.
    pub(super) fn frame(&self) -> i64 {
        self.viewport.state().frame as i64
    }

    pub fn undo(&mut self) {
        let before = self.viewport.state().clone();
        self.viewport.undo();
        self.note(&before);
    }

    /// Not a step to undo.
    pub fn set_smooth(&mut self, on: bool) {
        let interpolation = if on {
            Interpolation::Linear
        } else {
            Interpolation::Nearest
        };
        self.viewport
            .apply_unrecorded(Command::SetInterpolation(interpolation));
    }

    pub fn is_smooth(&self) -> bool {
        self.viewport.state().interpolation == Interpolation::Linear
    }

    pub fn redo(&mut self) {
        let before = self.viewport.state().clone();
        self.viewport.redo();
        self.note(&before);
    }

    fn note(&mut self, before: &ViewState) {
        self.changed = self
            .changed
            .or(Changed::between(before, self.viewport.state()));
    }

    /// Shows another image because of something outside this tile.
    pub fn go_to(&mut self, frame: usize) {
        self.go(frame, None);
    }

    /// `ahead` says where the next images are, if it is not in the direction of this step.
    pub fn go(&mut self, frame: usize, ahead: Option<i32>) {
        self.middle_soon = false;
        let before = self.viewport.state().clone();
        self.viewport.apply_unrecorded(Command::GoTo(frame));
        // Also when nothing changed, for a viewport that was just put in here.
        let (frame, count) = (self.viewport.state().frame, self.viewport.frame_count());
        self.tiling.show(frame, count);
        self.changed_from(&before);
        if let Some(ahead) = ahead {
            self.direction = ahead;
            if self.focus.is_some() {
                self.aim();
            }
        }
    }

    /// A step of several images is a row of them. No other tile follows.
    pub fn apply_alone(&mut self, command: Command) {
        let before = self.viewport.state().clone();
        let count = self.viewport.frame_count();
        let command = match command {
            Command::Scroll(by) if self.tiling.grid.cells() > 1 => {
                let by = by.saturating_mul(self.tiling.grid.columns().into());
                self.tiling.scroll(by, count);
                Command::Scroll(by)
            }
            command => command,
        };
        self.viewport.apply(command);
        self.changed_from(&before);
    }

    /// Follows up on a change of the viewport.
    pub fn changed_from(&mut self, before: &ViewState) {
        let (old, new) = (before.frame, self.viewport.state().frame);
        if old != new {
            self.direction = if new > old { 1 } else { -1 };
            self.tiling.show(new, self.viewport.frame_count());
            if self.focus.is_some() {
                self.aim();
            }
        }
    }

    /// Tells the loader what is visible.
    fn aim(&mut self) {
        let focus = if self.film_leads() {
            // The same image of the other phases is needed, not those beside it.
            Focus::default()
        } else {
            Focus {
                first: self.tiling.first,
                // All images of a slab have to be there.
                count: self.tiling.grid.cells() + self.slab.map_or(0, |s| s.images - 1),
                direction: self.direction,
                wrap: self.loops(),
            }
        };
        if self.focus != Some(focus) {
            self.focus = Some(focus);
            self.series.set_focus(focus);
        }
    }

    /// After something that says which images are needed.
    pub(super) fn aim_again(&mut self) {
        if self.focus.is_some() {
            self.aim();
        }
    }

    /// The tile is not visible any more: it needs no memory, neither for decoded images nor on
    /// the graphics card.
    pub fn hide(&mut self) {
        self.stop();
        self.stop_phases();
        self.phases.film = None;
        if self.focus.take().is_some() {
            self.series.set_focus(Focus::default());
            for cell in &mut self.cells {
                cell.clear();
            }
        }
    }

    pub fn retry(&mut self) {
        let more = self.slab.map_or(1, |s| s.images);
        for (i, _) in self.wanted() {
            (i..i + more).for_each(|i| self.series.retry(i));
        }
        if let Some(mask) = &self.changes.mask {
            mask.series.retry(0);
        }
    }

    /// Frames to show, with the number of their cell.
    fn wanted(&self) -> Vec<(usize, usize)> {
        let frames = self.tiling.frames(self.viewport.frame_count());
        let cells = frames.into_iter().enumerate();
        cells.filter_map(|(cell, i)| Some((i?, cell))).collect()
    }

    /// Of the current image.
    pub fn state(&self) -> State {
        let frame = self.viewport.state().frame;
        match self.current() {
            Some(cell) => {
                let at = (frame, self.phase_tag());
                cell.state(&self.series, at, &self.recipe(frame))
            }
            None => State::Failed("the series has no images".into()),
        }
    }

    /// Nothing more will change without the user.
    pub fn settled(&self) -> bool {
        let done = |s| matches!(s, State::Shown | State::Failed(_));
        if self.over.as_ref().is_some_and(|o| !o.settled()) {
            return false;
        }
        self.wanted()
            .iter()
            .all(|(i, cell)| done(self.cell_state(*cell, *i)))
            && self.sort_soon.is_none()
            && self.changes.flatten == self.changes.flat.is_some()
            && !self.awaits_windows()
            && !self.phases.waits()
    }

    fn cell_state(&self, cell: usize, index: usize) -> State {
        let at = (index, self.phase_tag());
        self.cells[cell].state(&self.series, at, &self.recipe(index))
    }

    /// The cell of the current image.
    fn current(&self) -> Option<&Cell> {
        let at = self.viewport.state().frame.checked_sub(self.tiling.first)?;
        self.cells.get(at)
    }

    /// The current image, if it or an older one is on screen, and its index.
    pub fn shown(&self) -> Option<(usize, &Arc<LoadedFrame>)> {
        let shown = self.current()?.on_screen()?;
        Some((shown.index, &shown.frame))
    }

    /// Images side by side in this tile.
    pub fn grid(&self) -> Grid {
        self.tiling.grid
    }

    pub fn set_grid(&mut self, grid: Grid) {
        self.tiling.grid = grid;
        self.tiling
            .show(self.viewport.state().frame, self.viewport.frame_count());
        self.cells.resize_with(grid.cells(), Cell::default);
        if self.focus.is_some() {
            self.aim();
        }
    }

    // Positions, see `link.rs`.

    /// The positions of all images are known, as far as the files have them.
    pub fn is_placed(&self) -> bool {
        self.series.headers_done() == self.series.len()
    }

    /// Images that are still to be decoded, for `--flow`.
    pub fn frames_wait(&self) -> usize {
        self.series.frames_wait()
    }

    /// Of any image, for `--flow`.
    pub fn header_of(&self, index: usize) -> Option<Arc<FrameHeader>> {
        self.series.header(index)?.ok()
    }

    /// Whether a window means the same for both.
    pub fn same_unit(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (self.header(), other.header()) else {
            return true;
        };
        a.file.modality == b.file.modality
            && a.unit == b.unit
            && a.color == b.color
            && self.meaning.unwrap_or_default() == other.meaning.unwrap_or_default()
    }

    /// Cells that show an image, and its index.
    pub fn frames_on_screen(&self) -> impl Iterator<Item = (usize, usize)> {
        let cells = self.cells.iter().enumerate();
        cells.filter_map(|(i, c)| Some((i, c.on_screen()?.index)))
    }

    /// The point of the patient under the pointer, and where it is in this series.
    pub fn point_at(&self, pointer: Pos2, rect: Rect, scale: f64) -> Option<(CursorHit, Vec3)> {
        let places = self.places(rect, scale);
        let at = places.iter().position(|(r, _)| r.contains(pointer))?;
        let (rect, place) = places[at];
        let cell = self.cells.get(at)?;
        let shown = cell.on_screen()?;
        let viewport = cell.viewport(&self.viewport, [place.width, place.height])?;
        let on = (pointer - rect.min) * scale as f32;
        let pixel = viewport.screen_to_pixel([on.x, on.y].map(f64::from))?;
        let size = [shown.frame.frame.width, shown.frame.frame.height].map(f64::from);
        let plane = shown.frame.header.geometry.as_ref()?;
        let inside = (0..2).all(|i| pixel[i] >= -0.5 && pixel[i] <= size[i] - 0.5);
        let hit = CursorHit {
            index: shown.index,
            pixel,
            distance: 0.0,
        };
        inside.then(|| (hit, plane.pixel_to_patient(pixel[0], pixel[1])))
    }

    /// `free` is where no controls are. There the text goes, and the image is fitted into `fit`.
    /// How wide the image is for its height, as it is turned. `None` before there is one, and
    /// for several images side by side.
    pub fn shape_on_screen(&self) -> Option<f32> {
        if self.cells.len() != 1 {
            return None;
        }
        let [columns, rows] = self.viewport.image()?.size.map(|n| f64::from(n) - 0.5);
        let corners = [[-0.5, -0.5], [columns, -0.5], [columns, rows], [-0.5, rows]];
        let mut all = Rect::NOTHING;
        for corner in corners {
            let [x, y] = self.viewport.pixel_to_screen(corner)?;
            all.extend_with(pos2(x as f32, y as f32));
        }
        (all.is_positive()).then(|| all.width() / all.height())
    }

    pub fn leave_free(&mut self, rect: Rect, free: Rect, fit: Rect, scale: f64) {
        let large = |r: Rect| r.width() > 60.0 && r.height() > 60.0;
        self.free = if large(free) { free } else { rect };
        let fit = if large(fit) { fit } else { self.free };
        let sides = [
            fit.left() - rect.left(),
            fit.top() - rect.top(),
            rect.right() - fit.right(),
            rect.bottom() - fit.bottom(),
        ];
        self.margins = sides.map(|v| (f64::from(v) * scale).round().max(0.0));
        self.viewport.set_margins(self.margins);
    }

    /// The images on the screen, for the ROI tools.
    pub fn canvases(&self, rect: Rect, scale: f64) -> Vec<Canvas> {
        let places = self.places(rect, scale).into_iter();
        let canvas = |((rect, place), cell): ((Rect, Area), &Cell)| {
            let shown = cell.on_screen()?;
            if shown.phase != self.phase_tag() {
                // Of the phase before, until this one is there.
                return None;
            }
            let entry = self.key_images.entry(shown.index)?;
            let size = [place.width, place.height];
            let viewport = cell.viewport(&self.viewport, size)?;
            let view = viewport.view()?;
            let place = Place {
                image: entry.image,
                source: entry.source.clone(),
            };
            // ROIs measure the pixels before a filter or a mask, as in Horos, and not what a
            // plug-in has made.
            let frame = cell.original()?;
            let mut canvas = Canvas::new(place, frame, rect, view, size, scale);
            canvas.shades = Some(Shades::of(&viewport));
            let over = cell.slice().filter(|_| !self.is_joined());
            canvas.fused = over.and_then(super::fusion::Slice::fused);
            canvas.room = self.free.intersect(rect);
            canvas.texts = cell.written.iter().map(|w| w.1).collect();
            Some(canvas)
        };
        places.zip(&self.cells).filter_map(canvas).collect()
    }

    /// The place in the series of the first one of the images side by side.
    pub(super) fn first_shown(&self) -> usize {
        self.tiling.first
    }

    /// Of the image on the screen, which can be from the phase before.
    pub(super) fn shown_phase(&self) -> Option<usize> {
        Some(self.current()?.on_screen()?.phase)
    }

    pub(super) fn cells_mut(&mut self) -> &mut [Cell] {
        &mut self.cells
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub(super) fn set_preview(&mut self, preview: &Option<Arc<super::Preview>>) {
        self.cells
            .iter_mut()
            .for_each(|c| c.preview.clone_from(preview));
    }

    /// Puts the wanted images on screen.
    pub fn update(&mut self, ui: &Ui, gfx: Option<&Arc<Gfx>>) {
        self.aim();
        self.cells
            .resize_with(self.tiling.grid.cells(), Cell::default);
        let frames = self.tiling.frames(self.viewport.frame_count());
        // Images that only move to another place are not sent to the GPU again.
        for i in 0..frames.len() {
            let is_at = |cell: &Cell, frame: Option<usize>| {
                frame.is_some() && cell.on_screen().map(|o| o.index) == frame
            };
            if !is_at(&self.cells[i], frames[i])
                && let Some(from) = (0..frames.len()).find(|j| {
                    is_at(&self.cells[*j], frames[i]) && !is_at(&self.cells[*j], frames[*j])
                })
            {
                self.cells.swap(i, from);
            }
        }
        let playing = self.playing() || self.plays_phases();
        self.flatten_when_ready();
        let recipe = |i: &Option<usize>| i.map(|i| self.recipe(i)).unwrap_or_default();
        let recipes: Vec<Recipe> = frames.iter().map(recipe).collect();
        let images = Images {
            series: &self.series,
            mask: self.changes.mask.as_ref().map(|m| &m.series),
            phase: self.phase_tag(),
        };
        for ((cell, frame), recipe) in self.cells.iter_mut().zip(&frames).zip(&recipes) {
            match frame {
                Some(frame) => cell.update(&images, *frame, recipe, gfx, playing, ui),
                None => cell.clear(),
            }
        }
        let wanted = self.over.as_ref().and_then(Over::wanted);
        for cell in &mut self.cells {
            cell.update_slice(wanted.as_ref(), gfx);
        }
        self.count_images();
        self.follow_meaning();
        // The window for the series comes from the current image, or from another one when that
        // cannot be shown.
        let failed = matches!(self.state(), State::Failed(_));
        let mut info = self.shown().map(|(_, frame)| ImageInfo::of(frame));
        if info.is_none() && failed && self.viewport.image().is_none() {
            let any = self.cells.iter().find_map(Cell::on_screen);
            info = any.map(|o| ImageInfo::of(&o.frame));
        }
        if let Some(info) = info.filter(|i| self.viewport.image() != Some(i)) {
            self.viewport.set_image(info);
        }
    }

    /// Places of the cells in points, and in screen pixels.
    pub(super) fn places(&self, rect: Rect, scale: f64) -> Vec<(Rect, Area)> {
        let px = |v: f32| (f64::from(v) * scale).round();
        let area = Area {
            x: px(rect.left()),
            y: px(rect.top()),
            width: px(rect.width()),
            height: px(rect.height()),
        };
        let pt = |v: f64| (v / scale) as f32;
        let place = |r: Area| {
            let at = pos2(pt(r.x), pt(r.y));
            (Rect::from_min_size(at, vec2(pt(r.width), pt(r.height))), r)
        };
        let cells = self.tiling.grid.split(area, CELL_GAP);
        cells.into_iter().map(place).collect()
    }

    fn input(
        &mut self,
        ui: &Ui,
        rect: Rect,
        response: &Response,
        main_button: bool,
        buttons: Buttons,
        scrolling: Scrolling,
    ) {
        let scale = f64::from(ui.pixels_per_point());
        self.scale = scale;
        let places = self.places(rect, scale);
        if let Some((_, first)) = places.first() {
            self.viewport
                .resize([first.width, first.height].map(|v| v.max(1.0)));
            self.viewport.set_margins(self.margins);
        }
        let under = |p: Pos2| places.iter().position(|(r, _)| r.contains(p));
        if self.cells.len() > 1
            && response.is_pointer_button_down_on()
            && let Some(at) = response.interact_pointer_pos().and_then(under)
            && let Some((frame, _)) = self.wanted().get(at)
        {
            self.apply(Command::GoTo(*frame));
        }
        let cell = response
            .interact_pointer_pos()
            .or(response.hover_pos())
            .and_then(under)
            .map(|i| places[i].0);
        if !main_button {
            // The image must stay while something is drawn on it.
            self.stop();
            self.stop_phases();
        }
        let cell = cell.unwrap_or(rect);
        self.mouse(ui, cell, response, main_button, buttons, scrolling);
    }

    fn draw(&mut self, ui: &mut Ui, rect: Rect, response: &Response, input: &TileInput) {
        let scale = f64::from(ui.pixels_per_point());
        response.widget_info(|| {
            let text = format!(
                "Image {} of {}",
                self.viewport.state().frame + 1,
                self.viewport.frame_count()
            );
            WidgetInfo::labeled(Role::Image, true, text)
        });
        let places = self.places(rect, scale);
        let spots = self.free_of_text(&places, input.settings);
        let current = self.viewport.state().frame.checked_sub(self.tiling.first);
        let marks = std::mem::take(&mut self.marks);
        let refused = marks.refused.as_deref();
        let refused = refused.filter(|_| input.settings.annotations);
        let mut refused = refused.zip(spots.first().map(|p| p.0));
        let told = self.is_told(ui, refused.map(|r| r.0));
        // In a very small tile all of it would lie on the texts.
        let short = told || refused.is_some_and(|(_, at)| text::is_tiny(at));
        let chip = refused.map(|(text, rect)| {
            let shown = if short { in_short(text) } else { text };
            (text, refusal_place(ui, rect, shown, theme::WARN, 0.0))
        });
        // How far down the next one goes, for each cell.
        let mut down = vec![0.0; places.len()];
        let mut placed = |cell: usize, place: &Notice| {
            if let (Some(down), Some((rect, _))) = (down.get_mut(cell), spots.get(cell)) {
                *down = place.0.bottom() - rect.top() - 26.0 + 4.0;
            }
        };
        if let Some((_, place)) = &chip {
            placed(0, place);
        }
        let faults = self.faults(ui, &spots, chip.as_ref().map(|c| c.1.0.height()));
        faults.iter().for_each(|f| placed(f.0, &f.2));
        self.compare_spaces();
        let more = self.kinds(ui, &spots, &down, input.settings);
        // Once it is in the pixels, it is not drawn again.
        let is_flat = self.changes.flat.is_some() || self.changes.less.is_some();
        for (i, (rect, place)) in places.iter().enumerate() {
            let over = self.over.as_ref().filter(|_| !is_flat);
            let cell = &mut self.cells[i];
            let fault = faults.iter().filter(|f| f.0 == i).map(|f| f.2.0);
            let kinds = more.iter().filter(|m| m.0 == i).map(|m| m.2.0);
            let fault = fault.chain(kinds).reduce(|a, b| a.union(b));
            cell.notice =
                fault.map(|r| [r.top() - rect.top() - 1.0, r.bottom() - rect.top() + 1.0]);
            cell.place = [place.x, place.y, place.width, place.height].map(|v| v as u32);
            cell.written.clear();
            cell.choices.clear();
            let viewport = cell.viewport(&self.viewport, [place.width, place.height]);
            if let Some(viewport) = &viewport {
                cell.update_overlay(input.settings.overlays, viewport, input.gfx);
            }
            let (shutters, usual) = (&self.changes.shutter, input.settings.shutter);
            cell.update_cover(|header| shutters.of(header, usual));
            let drawn = viewport
                .as_ref()
                .is_some_and(|v| cell.paint(ui, *rect, v, over, input.gfx));
            if !drawn {
                ui.painter().rect_filled(*rect, 0.0, theme::IMAGE);
            }
            let Some(viewport) = &viewport else {
                continue;
            };
            let to_screen = |pixel: [f64; 2]| {
                let at = viewport.pixel_to_screen(pixel).unwrap_or_default();
                rect.min + vec2(at[0] as f32, at[1] as f32) / scale as f32
            };
            let painter = ui.painter().with_clip_rect(*rect);
            for (_, line, main) in marks.lines.iter().filter(|l| l.0 == i) {
                reference_line(&painter, [line.from, line.to].map(to_screen), *main);
            }
            let point = marks.point;
            if let Some(hit) = point.filter(|h| Some(h.index) == cell.on_screen().map(|o| o.index))
            {
                cross(&painter, to_screen(hit.pixel));
            }
            if input.settings.annotations {
                let index = cell.on_screen().map(|o| o.index);
                if index.is_some_and(|i| self.key_images.is_key(i)) {
                    let line = Stroke::new(FRAME, theme::KEY);
                    // Beside the frame of the view.
                    let place = rect.shrink(FRAME);
                    painter.rect_stroke(place, 0.0, line, StrokeKind::Inside);
                }
                let chip = refused.take().and(chip.as_ref()).map(|c| c.1.0);
                let fault = faults.iter().filter(|f| f.0 == i).map(|f| f.2.0);
                let kinds = more.iter().filter(|m| m.0 == i).map(|m| m.2.0);
                let taken = chip.into_iter().chain(fault).chain(kinds).collect();
                self.annotate(ui, i, *rect, viewport, response, scale, input, taken);
            }
            if places.len() > 1 && current == Some(i) {
                let line = Stroke::new(2.0, input.color());
                ui.painter()
                    .rect_stroke(*rect, 0.0, line, StrokeKind::Inside);
            }
        }
        self.position_mark(ui, rect);
        self.status(ui, &places);
        if let Some((text, place)) = chip {
            let hint = if short { text } else { "" };
            self.above.push(refusal(ui, "refusal", text, place, hint));
        }
        for (cell, text, place) in faults {
            let place = refusal(ui, ("film", cell), &text, place, "");
            self.above.push(place);
        }
        for (i, (cell, mark, place)) in more.into_iter().enumerate() {
            let slab = self.cells[cell].on_screen();
            let slab = slab.and_then(|o| o.frame.header.slab.as_ref());
            if slab.is_some_and(|s| s.text() == mark.text) {
                self.cells[cell].choices.push((Choice::Slab, place.0));
            }
            self.cells[cell].written.push((mark.text.clone(), place.0));
            let place = refusal(ui, ("kind", cell, i), &mark.text, place, &mark.hint);
            self.above.push(place);
        }
        self.marks = marks;
    }

    /// After the ROIs, which would cover it otherwise.
    pub fn draw_above(&mut self, painter: &Painter) {
        for (rect, galley) in self.above.drain(..) {
            painter.rect_filled(rect, theme::RADIUS, Color32::from_black_alpha(190));
            // Its lines are around its place.
            let at = rect.center() - galley.rect.center().to_vec2();
            painter.galley(at, galley, theme::WARN);
        }
    }

    /// Whether the reason was there long enough to be read. Then a few words are enough, and
    /// the rest comes with the mouse.
    fn is_told(&mut self, ui: &Ui, reason: Option<&str>) -> bool {
        let Some(reason) = reason else {
            self.told = None;
            return false;
        };
        let now = ui.input(|i| i.time);
        let since = match &self.told {
            Some((text, since)) if text == reason => *since,
            _ => {
                self.told = Some((reason.to_owned(), now));
                now
            }
        };
        let rest = since + READING - now;
        if rest > 0.0 {
            let rest = std::time::Duration::from_secs_f64(rest);
            ui.ctx().request_repaint_after(rest);
        }
        rest <= 0.0
    }

    /// Where notices can begin in each cell: not below controls, and not on the date and the
    /// name.
    fn free_of_text(&self, places: &[(Rect, Area)], settings: &Settings) -> Vec<(Rect, Area)> {
        let simple = settings.level() == Annotations::Simple;
        let spot = |(at, (rect, area)): (usize, &(Rect, Area))| {
            let mut free = self.free.intersect(*rect);
            // In a wide image they have room between these.
            if simple && text::is_tiny(free) {
                *free.top_mut() += 26.0;
            } else if simple && at == 0 && free.width() < 800.0 {
                let height = if free.width() < 330.0 { 30.0 } else { 40.0 };
                *free.top_mut() += height;
            }
            (free, *area)
        };
        places.iter().enumerate().map(spot).collect()
    }

    /// What is wrong with the videos on the screen, with the number of the cell. This is not an
    /// annotation that can be hidden.
    fn faults(&self, ui: &Ui, places: &[(Rect, Area)], below: Option<f32>) -> Vec<Fault> {
        let fault = |(index, cell): (usize, usize)| {
            let film = self.key_images.film(self.key_images.entry(index)?.image)?;
            if film.notes.is_empty() {
                return None;
            }
            let text = format!("This video has faults: {}", film.notes.join(" "));
            let down = below
                .filter(|_| cell == 0)
                .map_or(0.0, |height| height + 4.0);
            let place = refusal_place(ui, places.get(cell)?.0, &text, theme::WARN, down);
            Some((cell, text, place))
        };
        self.wanted().into_iter().filter_map(fault).collect()
    }

    /// Images that are made of several ones say so all the time, also without annotations: a
    /// thick slab, and then a fusion. `down` is how much of the top is taken in each cell.
    fn kinds(
        &self,
        ui: &Ui,
        places: &[(Rect, Area)],
        down: &[f32],
        settings: &Settings,
    ) -> Vec<(usize, Mark, Notice)> {
        let mut all = Vec::new();
        for ((cell, (rect, _)), down) in places.iter().enumerate().zip(down) {
            let Some(cell_shown) = self.cells.get(cell) else {
                continue;
            };
            let shown = cell_shown.on_screen();
            let slab = shown.and_then(|o| o.frame.header.slab.as_ref());
            let told = |f: &FrameHeader| text::tells_slab(f, settings);
            let slab = slab.filter(|_| !shown.is_some_and(|o| told(&o.frame.header)));
            let slab = slab.map(|facts| {
                // Where less is in it than the user may think.
                let less = facts.is_short() || facts.gap.is_some();
                Mark {
                    text: facts.text(),
                    hint: facts.text(),
                    color: if less { theme::WARN } else { theme::ANNOTATION },
                }
            });
            let arranged = shown.and_then(|o| self.arranged_text(&o.frame.header));
            let arranged = arranged.map(|(text, warns)| Mark {
                hint: format!("{text}\nOnly the view is like this. The files are not changed."),
                text,
                color: if warns {
                    theme::WARN
                } else {
                    theme::ANNOTATION
                },
            });
            let changed = shown.is_some_and(|o| o.frame.header.changed).then(|| Mark {
                text: viewer_engine::CHANGED.into(),
                hint: "The file is not changed. \u{201c}Set Pixel Values to\u{201d} in the menu \
                       \u{201c}ROI\u{201d} brings its values back."
                    .into(),
                color: theme::WARN,
            });
            let covered = (cell_shown.covered_by() == Some(true)).then(|| Mark {
                text: viewer_engine::COVERED.into(),
                hint: "\u{201c}Shutter\u{201d} switches it off. No value is changed: ROIs measure \
                       what is below it too."
                    .into(),
                color: theme::ANNOTATION,
            });
            let mut down = *down;
            let edits = shown.and_then(|o| o.frame.header.edits.as_ref());
            let edits = edits.map(|e| self.edit_marks(e)).unwrap_or_default();
            let entry = shown.and_then(|o| self.key_images.entry(o.index));
            let crowded = entry.and_then(|entry| {
                let here = |p: &Place| p.image == entry.image && p.source == entry.source;
                self.crowded.iter().find(|c| here(&c.0))
            });
            let crowded = crowded.map(|(_, rois)| Mark {
                text: crate::roi::left_out(*rois),
                hint: "The list of the ROIs shows the values of every one.".into(),
                color: theme::ANNOTATION,
            });
            // The marks of the fusion tell a flattened one.
            let less = shown.and_then(|o| o.frame.header.joined.as_ref());
            let less = less.filter(|j| j.how != JoinedHow::Flattened);
            let less = less.map_or_else(Vec::new, |joined| {
                let mut lines: Vec<String> = joined.words.lines().map(str::to_owned).collect();
                if joined.how == JoinedHow::Colour && lines.len() > 1 {
                    // The windows of both.
                    let ours = lines.remove(1);
                    lines[0] += &format!("\n{ours}");
                }
                lines
            });
            let less = less.into_iter().map(|text| Mark {
                hint: format!(
                    "{text}\nThe files are not changed. ROIs, MPR and 3D use their values."
                ),
                text,
                color: theme::ANNOTATION,
            });
            let preview = cell_shown.preview_mark();
            let marks = arranged
                .into_iter()
                .chain(changed)
                .chain(preview)
                .chain(slab)
                .chain(covered);
            let marks = marks.chain(less).chain(edits).chain(crowded);
            for mark in marks.chain(self.over_marks(cell_shown)) {
                // Only the names where there is more, and all of it with the mouse.
                let short = match mark.text.split_once(", WL:") {
                    Some((name, more)) if more.contains('\n') => name,
                    _ => &mark.text,
                };
                let place = refusal_place(ui, *rect, short, mark.color, down);
                down += place.0.height() + 4.0;
                all.push((cell, mark, place));
            }
        }
        all
    }

    /// What was done to the values, and that ROIs do not take part in it.
    fn edit_marks(&self, edits: &Edits) -> Vec<Mark> {
        let mark = |text: String| Mark {
            hint: format!("{text}\nThe file is not changed. ROIs, MPR and 3D use its values."),
            text,
            color: theme::ANNOTATION,
        };
        let mut all: Vec<Mark> = edits.lines().into_iter().map(mark).collect();
        if self.has_rois && edits.changes_pixels() {
            all.push(mark("ROIs measure the values before these changes".into()));
        }
        all
    }

    /// `cell` is the place of the image under the pointer.
    fn mouse(
        &mut self,
        ui: &Ui,
        cell: Rect,
        response: &Response,
        main_button: bool,
        buttons: Buttons,
        scrolling: Scrolling,
    ) {
        let scale = f64::from(ui.pixels_per_point());
        self.drag(ui, cell, response, main_button, buttons, scrolling);
        let Some(pointer) = response.hover_pos() else {
            return;
        };
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            let anchor = if scrolling.at_pointer {
                let at = (pointer - cell.min) * scale as f32;
                [at.x, at.y].map(f64::from)
            } else {
                self.viewport.middle()
            };
            self.apply(Command::ZoomAbout {
                factor: zoom.into(),
                anchor,
            });
        }
        // Raw events, because egui smooths scrolling over several frames and one notch of a
        // mouse wheel must move exactly one slice.
        // Trackpads have their own way to be fast.
        let mut notches = 0.0;
        ui.input(|i| {
            for event in &i.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                    && !modifiers.command
                    && !modifiers.ctrl
                    && !self.turns_lens(modifiers.shift, delta.x + delta.y)
                {
                    let turned = match unit {
                        egui::MouseWheelUnit::Point => delta.y / POINTS_PER_SLICE,
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Page => delta.y * 10.0,
                    };
                    let turned = if scrolling.reversed { turned } else { -turned };
                    match unit {
                        egui::MouseWheelUnit::Line if scrolling.faster => notches += turned,
                        _ => self.wheel += turned,
                    }
                }
            }
        });
        if notches != 0.0 {
            self.wheel += self.turning.images(notches, ui.input(|i| i.time));
        }
        if !main_button {
            self.wheel = 0.0;
        }
        let whole = self.wheel.trunc();
        if whole != 0.0 {
            self.wheel -= whole;
            self.steps = whole as i64;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn annotate(
        &mut self,
        ui: &Ui,
        at: usize,
        rect: Rect,
        viewport: &Viewport,
        response: &Response,
        scale: f64,
        input: &TileInput,
        mut taken: Vec<Rect>,
    ) {
        let settings = input.settings;
        let player = self.player.as_ref().filter(|p| at == 0 && p.playing());
        let shown = self.cells[at].on_screen().map(|o| o.index);
        let line = |text: String, rank| AnnotationLine { text, rank };
        let mut more = Vec::new();
        more.extend(player.map(|p| line(p.speed(), 0)));
        let film = self.phases.player.as_ref();
        let film = film.filter(|p| at == 0 && p.playing());
        more.extend(film.map(|p| line(p.speed().replace("images", "phases"), 0)));
        let phase = self.cells[at].on_screen().map(|o| o.phase);
        let phase = phase.filter(|_| self.key_images.phase().is_some());
        let time = self.key_images.time();
        let phase = phase.and_then(|p| time?.label(p));
        more.extend(self.true_size_text().map(|t| line(t.into(), 0)));
        if let Some(index) = shown {
            if self.key_images.is_key(index) {
                // It is marked alone, and shown alone wherever key images are collected.
                let alone = self.slab.is_some();
                let text = if alone {
                    format!("Key image: image {} alone, without the slab", index + 1)
                } else {
                    "Key image".into()
                };
                more.push(line(text, 0));
            }
            // The other number counts key images only.
            let number = self.key_images.number(index);
            if let Some(number) = number.filter(|_| self.key_images.only()) {
                more.push(line(format!("Image {number} of the series"), 1));
            }
            more.extend(self.order().text().map(|text| line(text, 1)));
        }
        let painter = ui.painter().with_clip_rect(rect);
        let bar = table_name(viewport).and_then(color_table);
        let mut beside = self.free.intersect(rect);
        if settings.level() == Annotations::Simple {
            // Below it are the lines about the image.
            *beside.bottom_mut() -= (0.2 * beside.height()).min(72.0);
        }
        let bar = bar.and_then(|t| color_bar(&painter, beside, t, viewport, &self.cells[at]));
        let right = if let Some(labels) = bar {
            taken.extend(labels);
            BAR + 6.0
        } else {
            0.0
        };
        let preset = self.preset_name();
        let on_top = self.window_on_top(&self.cells[at]);
        let cell = &mut self.cells[at];
        if settings.overlays {
            more.extend(cell.overlay_problem().map(|text| line(text.into(), 1)));
        }
        let fault = cell
            .on_screen()
            .is_some_and(|o| o.frame.header.shutter_fault);
        if fault && settings.shutter {
            more.push(line("The shutter of the file cannot be used".into(), 1));
        }
        let no_suv = cell.on_screen().and_then(|o| {
            let header = &o.frame.header;
            let why = header
                .suv_fault
                .as_ref()
                .filter(|_| header.joined.is_none())?;
            Some(line(format!("No SUV: {why}"), 1))
        });
        more.extend(no_suv);
        let Some(o) = cell.on_screen() else {
            return;
        };
        let pointer = response.hover_pos().filter(|p| rect.contains(*p));
        let pointed = pointer.and_then(|p| {
            let at = (p - rect.min) * scale as f32;
            let pixel = viewport.screen_to_pixel([at.x, at.y].map(f64::from))?;
            let place = probe(&o.frame, pixel)?.position?;
            Some(crate::mpr::position(place))
        });
        let probe = pointer.map(|p| {
            let at = (p - rect.min) * scale as f32;
            let pixel = viewport.screen_to_pixel([at.x, at.y].map(f64::from));
            let value = pixel.and_then(|pixel| probe(&o.frame, pixel));
            let slab = o.frame.header.slab.as_ref();
            let slab = slab.map_or(String::new(), |s| format!(" ({})", s.short_text()));
            // Both values, so that nobody takes one for the other.
            let edits = o.frame.header.edits.as_ref().map(|e| e.short_text());
            let less = self.changes.less.map(|h| h.mode.done().to_owned());
            let flat = match self.changes.flat.is_some() {
                true => Some("flattened".to_owned()),
                false => less,
            };
            let edits = [flat, edits]
                .into_iter()
                .flatten()
                .filter(|t| !t.is_empty());
            let edits = edits.collect::<Vec<_>>().join(", ");
            let before = o
                .frame
                .before
                .as_ref()
                .filter(|_| !edits.is_empty())
                .zip(pixel);
            let before = before.and_then(|(f, pixel)| probe(f, pixel));
            let before = before.map_or(String::new(), |v| format!(" ({edits}), before: {v}"));
            let slab = format!("{before}{slab}");
            let over = self.over.as_ref().zip(pixel);
            let over = over.and_then(|(o, pixel)| o.probe(cell, pixel));
            let over = over.map_or(String::new(), |v| format!("  {v}"));
            value.map_or(String::new(), |v| format!("{v}{slab}{over}"))
        });
        let simple = settings.level() == Annotations::Simple;
        let text = ImageText {
            title: input.title.filter(|_| simple),
            series: series_title(&self.row),
            obstacles: controls::taken(ui.ctx()),
            free: self.free.intersect(rect),
            line: self.text_line,
            above: rect.top() + self.margins[1] as f32 / scale as f32,
            width: self.text_width,
            header: &o.frame.header,
            viewport,
            settings,
            // All phases side by side are one series too: the tile that is used says it.
            repeated: at > 0 || (self.held && !input.active),
            phase,
            covered: cell.covered_by() == Some(false),
            probe,
            pointed,
            preset,
            on_top,
            clut: table_name(viewport).map(|name| format!("CLUT: {name}")),
            more,
            taken,
            right,
            scale,
        };
        let written = text.draw(&ui.painter().with_clip_rect(rect), rect);
        let about = AnnotationInput {
            header: text.header,
            viewport,
            identity: Identity::Hide,
        };
        let window = annotation_field(AnnotationField::Window, &about);
        let lines = window.map_or([None, None, None], |w| text.about_window(w));
        let mut choices = Vec::new();
        for (line, choice) in lines
            .into_iter()
            .zip([Choice::Window, Choice::OnTop, Choice::Clut])
        {
            let place = written.iter().find(|w| Some(&w.0) == line.as_ref());
            choices.extend(place.map(|w| (choice, w.1)));
        }
        let slab = text.header.slab.is_some();
        let number = [
            text::image_number(text.header, viewport),
            annotation_field(AnnotationField::Image, &about).unwrap_or_default(),
        ];
        let number = written.iter().find(|w| slab && number.contains(&w.0));
        choices.extend(number.map(|w| (Choice::Slab, w.1)));
        cell.choices.extend(choices);
        cell.written.extend(written);
    }

    /// Where the image is in the series, along the right edge. A slider for the mouse near it.
    fn position_mark(&self, ui: &Ui, rect: Rect) {
        let count = self.viewport.frame_count();
        if count < 2 {
            return;
        }
        if self.slider.is_some() {
            let track = Rect::from_min_max(rect.right_top() - vec2(SLIDER, 0.0), rect.max);
            ui.painter()
                .rect_filled(track, 0.0, Color32::from_black_alpha(170));
        }
        let height = (rect.height() / count as f32).max(2.0);
        for i in self.key_images.indices() {
            let top = rect.top() + rect.height() * i as f32 / count as f32;
            let at = pos2(rect.right() - 3.0, top);
            let mark = Rect::from_min_size(at, vec2(3.0, height));
            ui.painter().rect_filled(mark, 0.0, theme::WARN);
        }
        let Some(held) = self.slider else {
            let mark = self.place_in_series(rect, 6.0);
            let mark = mark.with_min_x(rect.right() - 3.0);
            let mark = mark.with_max_x(rect.right() - 1.0);
            ui.painter().rect_filled(mark, 0.0, theme::ACCENT);
            return;
        };
        let mark = self.place_in_series(rect, KNOB);
        ui.painter()
            .rect_filled(mark.shrink2(vec2(1.5, 0.0)), 3.0, theme::ACCENT);
        if held {
            let frame = self.viewport.state().frame + 1;
            image_text(
                &ui.painter().with_clip_rect(rect),
                mark.left_center() - vec2(8.0, 0.0),
                Align2::RIGHT_CENTER,
                format!("{frame} of {count}"),
                14.0,
                Color32::WHITE,
            );
        }
    }

    /// Of the mark at the right edge, which is at least so high.
    fn place_in_series(&self, rect: Rect, least: f32) -> Rect {
        let count = self.viewport.frame_count().max(2) as f32;
        let at = self.viewport.state().frame as f32 / (count - 1.0);
        let length = (rect.height() / count).clamp(least, 60.0_f32.max(least));
        let top = rect.top() + at * (rect.height() - length);
        Rect::from_min_size(pos2(rect.right() - SLIDER, top), vec2(SLIDER, length))
    }

    /// The mark at the right edge can be drawn along it. `response` is that of the image, and
    /// keeps the wheel there.
    pub(super) fn slide(&mut self, ui: &Ui, id: egui::Id, rect: Rect, response: &mut Response) {
        let count = self.viewport.frame_count();
        let track = Rect::from_min_max(rect.right_top() - vec2(SLIDER, 0.0), rect.max);
        let slider = ui.interact(track, id, Sense::drag());
        let frame = self.viewport.state().frame + 1;
        slider.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Slider, true, PLACE);
            info.value = Some(frame as f64);
            info
        });
        let held = slider.is_pointer_button_down_on() || slider.dragged();
        if held && let Some(at) = slider.interact_pointer_pos() {
            let knob = self.place_in_series(rect, KNOB);
            if ui.input(|i| i.pointer.any_pressed()) {
                // Where it was taken, or in its middle after a click beside it.
                let on = knob.y_range().contains(at.y);
                self.taken_at = if on {
                    at.y - knob.top()
                } else {
                    knob.height() / 2.0
                };
            }
            let way = (rect.height() - knob.height()).max(1.0);
            let part = ((at.y - self.taken_at - rect.top()) / way).clamp(0.0, 1.0);
            let to = (part * (count - 1) as f32).round() as usize;
            if to != self.viewport.state().frame {
                self.apply(Command::GoTo(to));
            }
        }
        self.slider = (held || slider.hovered()).then_some(held);
        if !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            *response |= slider;
        }
    }

    fn status(&mut self, ui: &mut Ui, places: &[(Rect, Area)]) {
        let count = self.viewport.frame_count();
        let mut failed = false;
        for (index, cell) in self.wanted() {
            let (rect, number) = (places[cell].0, index + 1);
            match self.cell_state(cell, index) {
                State::Shown => {}
                State::Failed(reason) => {
                    let c = &self.changes;
                    let mask = c.mask.is_some() && self.slab.is_none();
                    let less = c.less.map(|h| h.mode.result());
                    let title = if let Some(what) = less.or(mask.then_some("subtraction")) {
                        format!("No {what} for image {number} of {count}")
                    } else if self.slab.is_some() {
                        format!("No thick slab from image {number} of {count} on")
                    } else {
                        format!("Image {number} of {count} cannot be shown")
                    };
                    theme::notice(ui, rect, &title, &reason, theme::ERROR);
                    failed = true;
                }
                // The image before stays until this one is there or its time is over.
                State::Loading if self.playing() || self.plays_phases() => {}
                state => {
                    let text = match state {
                        // All of it can have to be read before its first frame.
                        State::Stalled if self.is_video(index) => "Reading the video",
                        State::Stalled => "The disk does not answer",
                        _ => "Loading",
                    };
                    let at = rect.center_bottom() - vec2(0.0, 26.0);
                    image_text(
                        &ui.painter().with_clip_rect(rect),
                        at,
                        Align2::CENTER_BOTTOM,
                        format!("{text}: image {number} of {count}"),
                        12.0,
                        theme::WARN,
                    );
                }
            }
        }
        self.failed = failed;
    }
}

/// What a slider for the place in the series is called.
pub const PLACE: &str = "Place in the series";
/// Its width, and its least height.
const SLIDER: f32 = 10.0;
const KNOB: f32 = 28.0;
/// Width of the frame of the view that is used.
pub(super) const ACTIVE: f32 = 2.5;
/// Width of the frame of key images, and their distance from the edge.
const FRAME: f32 = 3.0;

/// Where the image of another tile cuts this one.
fn reference_line(painter: &Painter, ends: [Pos2; 2], main: bool) {
    let (width, color) = if main {
        (1.5, theme::CUT)
    } else {
        (1.0, theme::CUT.gamma_multiply(0.8))
    };
    painter.line_segment(
        ends,
        Stroke::new(width + 2.0, Color32::from_black_alpha(140)),
    );
    if main {
        painter.line_segment(ends, Stroke::new(width, color));
    } else {
        let line = Stroke::new(width, color);
        painter.extend(egui::Shape::dashed_line(&ends, line, 5.0, 4.0));
    }
}

/// Leaves the point itself free.
fn cross(painter: &Painter, at: Pos2) {
    for (width, color) in [(3.5, Color32::BLACK), (1.5, theme::WARN)] {
        for direction in [
            vec2(1.0, 0.0),
            vec2(-1.0, 0.0),
            vec2(0.0, 1.0),
            vec2(0.0, -1.0),
        ] {
            let line = [at + direction * 4.0, at + direction * 13.0];
            painter.line_segment(line, Stroke::new(width, color));
        }
    }
}

/// Below the letter at the top. A long reason takes two lines, so that the corners keep their
/// room, and more only in a small tile. It is never cut.
fn refusal_place(ui: &Ui, rect: Rect, reason: &str, color: Color32, down: f32) -> Notice {
    let lay = |width: f32| {
        let font = theme::font(theme::SMALL);
        let mut job = egui::text::LayoutJob::simple(reason.to_owned(), font, color, width);
        job.halign = egui::Align::Center;
        ui.painter().layout_job(job)
    };
    let whole = (rect.width() - 22.0).max(20.0);
    let widths = [0.44 * rect.width(), 0.6 * rect.width(), whole];
    let galley = widths.map(|w| w.min(whole)).into_iter().map(lay);
    let mut galley = galley.skip_while(|g| g.rows.len() > 2);
    let galley = galley.next().unwrap_or_else(|| lay(whole));
    let size = galley.size() + vec2(10.0, 3.0);
    let top = pos2(rect.center().x - size.x / 2.0, rect.top() + 26.0 + down);
    (Rect::from_min_size(top, size), galley)
}

/// Its place for the mouse. It is painted later, see [`Content::draw_above`].
fn refusal(
    ui: &Ui,
    id: impl egui::AsIdSalt,
    reason: &str,
    (rect, galley): Notice,
    hint: &str,
) -> Notice {
    let is_short = galley.text() != reason;
    let mark = ui.interact(rect, ui.scope_id().with(id), Sense::hover());
    mark.widget_info(|| WidgetInfo::labeled(Role::Label, true, reason));
    if !hint.is_empty() && (hint != reason || is_short) {
        mark.on_hover_text(hint);
    }
    (rect, galley)
}

/// Seconds for a reason why an image does not follow.
const READING: f64 = 6.0;

/// Width of the colour bar.
const BAR: f32 = 10.0;

/// The colours beside the image, with the values at both ends. Returns the places of these.
fn color_bar(
    painter: &Painter,
    rect: Rect,
    table: &[[u8; 4]; 256],
    viewport: &Viewport,
    cell: &Cell,
) -> Option<[Rect; 2]> {
    let window = viewport.windowing()?.to_exact().window;
    let inverted = cell.on_screen()?.frame.frame.inverted != viewport.state().invert;
    let height = (rect.height() * 0.5).min(256.0);
    let bar = Rect::from_center_size(
        pos2(rect.right() - 5.0 - BAR / 2.0, rect.center().y),
        vec2(BAR, height),
    );
    let mut mesh = egui::Mesh::default();
    for i in 0..256_u16 {
        // The highest value is at the top.
        let place = usize::from(if inverted { i } else { 255 - i });
        let [r, g, b, _] = table[place];
        let y = |i: u16| bar.top() + height * f32::from(i) / 256.0;
        let row = Rect::from_x_y_ranges(bar.x_range(), y(i)..=y(i + 1));
        mesh.add_colored_rect(row, Color32::from_rgb(r, g, b));
    }
    painter.rect_filled(bar.expand(1.0), 0.0, Color32::BLACK);
    painter.add(mesh);
    let text = |value: f64, y: f32| {
        let decimals = usize::from(window.width < 20.0) * 2;
        let text = format!("{value:.decimals$}");
        let at = pos2(bar.left() - 4.0, y);
        image_text(
            painter,
            at,
            Align2::RIGHT_CENTER,
            text,
            10.5,
            theme::ANNOTATION,
        )
    };
    let half = window.width / 2.0;
    Some([
        text(window.center + half, bar.top()),
        text(window.center - half, bar.bottom()),
    ])
}
