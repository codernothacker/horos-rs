//! An open study: tools, series and image tiles. Lives in a tab or in its own window.

pub mod arranged;
#[cfg(test)]
mod arranged_tests;
mod arrivals;
mod cell;
mod changes;
mod check;
mod cine;
mod context;
#[cfg(test)]
mod context_tests;
mod controls;
mod flat;
pub mod fusion;
#[cfg(test)]
mod fusion_tests;
mod gpu;
#[cfg(test)]
mod gpu_tests;
mod guided;
mod hanging;
pub mod icons;
mod key_images;
mod keys;
pub mod less;
mod link;
mod made;
mod magnifier;
pub mod marked;
mod menu;
mod monitor;
mod mouse;
mod navigator;
mod notes;
#[cfg(test)]
mod notes_tests;
pub mod order;
mod others;
#[cfg(test)]
mod others_tests;
mod own;
#[cfg(test)]
mod own_tests;
mod pair;
#[cfg(test)]
mod pair_tests;
#[cfg(test)]
mod patients_tests;
pub mod pet;
#[cfg(test)]
mod pet_tests;
mod phases;
#[cfg(test)]
mod phases_tests;
mod preview;
pub mod remade;
mod scout;
mod scrolling;
#[cfg(test)]
mod scrolling_tests;
mod session;
mod settings;
pub mod shutter;
#[cfg(test)]
mod shutter_tests;
mod single;
pub mod slab;
#[cfg(test)]
mod slab_tests;
#[cfg(test)]
pub(crate) mod tests;
mod text;
mod tile;
mod toolbar;
mod tools;
#[cfg(test)]
mod tools_tests;
mod true_size;
#[cfg(test)]
mod true_size_tests;

pub use changes::ORIGINALS;
pub use check::{Expected, TileRecord};
#[cfg(test)]
pub use controls::taken as floating_places;
pub use controls::{style as floating_style, take as take_place, taken as places_taken};
pub use flat::Shades;
pub use gpu::{Gfx, OVERLAY};
#[cfg(test)]
pub use hanging::Protocols;
pub use mouse::MouseTool;
pub use pair::{Pair, Partner, SavedPair};
pub use preview::{Preview, Subject};
pub use session::{SavedPicture, SavedView};
pub use settings::{Annotations as Level, Settings};
pub use single::Single;
pub use text::{image_text, outlined, whole_lines};
pub use tile::{Content, Kept, State, Tile};

use crate::browser::{Thumbnails, date};
use crate::feature;
use crate::films;
use crate::guide;
use crate::look;
use crate::roi::{self, Leaving, Rois};
use crate::tasks::{Bus, Message, Services};
use crate::theme;
use controls::Stage;
use eframe::egui::{self, Key, Sense, Stroke, Ui, pos2, vec2};
pub use key_images::Many;
use key_images::{KeyChange, KeyImages};
pub use link::SyncBy;
use std::sync::Arc;
use text::Title;
use tile::{ActiveMark, TileInput};
use toolbar::settings_menu;
use viewer_engine::person_name;
use viewer_engine::{Command, CursorHit, Grid, Rect as Area, Refusal, Zoom};
use viewer_library::{FrameEntry, ImageId, SeriesId, SeriesRow, StudyId, StudyRow, StudyStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewId(pub u32);

/// What only the application can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewRequest {
    TearOff,
    Dock,
    Close,
    /// Something in the library is different now, so the study list reads it again.
    LibraryChanged,
    SaveSettings,
    /// The image in front, without names, to the clipboard.
    Copy,
    /// The window with this view covers the screen, and the main window shows nothing else.
    FullScreen(bool),
    /// To the list of studies.
    Database,
    /// Shows the next patient of that list, or the one before, instead of this one.
    OtherPatient(bool),
    /// Opens the study beside this one and links them.
    OpenBeside(StudyId),
    /// The same with this series in front, also when the study is compared already.
    SeriesBeside(StudyId, SeriesId),
    /// With another open study.
    Link(ViewId),
    /// Both studies of the pair next to each other in the main window.
    Beside,
    EndLink,
    /// The command search.
    Search,
    /// Shows the menu bar, or hides it.
    MenuBar,
}

/// A study, its series, and what mammograms are placed by.
type Opened = (StudyRow, Vec<SeriesRow>, hanging::Sides);

/// Results of work on other threads. The numbers tell whether somebody still waits for them.
pub enum Answer {
    Study(u64, Result<Box<Opened>, String>),
    /// Images for a tile.
    Frames(u64, Result<Vec<FrameEntry>, String>),
    Arrived(u64, Result<Box<arrivals::Arrived>, String>),
    /// Marks were written, or not.
    KeyImages(Arc<KeyChange>, Result<(), String>),
    /// Status or comments were written, or not.
    Status(StudyStatus, Result<(), String>),
    /// The comments as they are stored now, and why not all of them were.
    Commented(u64, Box<notes::Texts>, Result<(), String>),
    Comments(u64, Result<Box<notes::Texts>, String>),
    /// Studies that can be compared with this one.
    Earlier(u64, Result<Vec<StudyRow>, String>),
    /// The earlier study that a protocol wants beside this one.
    Previous(u64, Option<StudyId>),
    /// The other studies of the patient, see `others.rs`.
    Others(u64, Result<Vec<StudyRow>, String>),
    /// The series of one of them.
    OthersSeries(u64, StudyId, Result<Vec<SeriesRow>, String>),
    Rois(roi::Answer),
    Phases(u64, phases::Answer),
    Parts(u64, Box<arranged::Parts>),
    /// What a monitor reports about itself.
    Monitor(u64, Option<viewer_engine::Reported>),
}

/// Dragged from the list of series onto a tile.
#[derive(Clone, Copy)]
struct DraggedSeries(ViewId, SeriesId);

/// The same of another study of the patient. Its images are only shown in the view of that study.
#[derive(Clone, Copy)]
struct DraggedOther(StudyId, SeriesId);

pub struct StudyView {
    pub id: ViewId,
    pub study: StudyId,
    row: Option<StudyRow>,
    rois: Rois,
    series: Vec<SeriesRow>,
    /// Series to show first.
    start: Option<SeriesId>,
    grid: Grid,
    tiles: Vec<Tile>,
    active: usize,
    /// The only tile that is shown, until it goes back to its place.
    enlarged: Option<usize>,
    /// The layout was chosen, so none is made for the kind of study.
    laid_out: bool,
    /// By a protocol.
    hung: hanging::Hung,
    /// Something could not be saved.
    problem: Option<String>,
    /// The list of keys is open.
    help: bool,
    /// How new tiles draw pixels.
    smooth: bool,
    /// To be told to the application.
    library_changed: bool,
    error: Option<String>,
    requests: u64,
    /// The request for the study and its series whose answer counts.
    reading: Option<u64>,
    /// The same after images were added, when the tiles keep what they show.
    following: Option<u64>,
    /// How series that are read again were shown, by request.
    before: Vec<(u64, Kept)>,
    /// The image to show when this request is answered.
    jump: Option<(u64, roi::Place)>,
    /// An image to show as soon as the series are known.
    image_soon: Option<(SeriesId, roi::Place)>,
    /// To be shown when the study has been read.
    saved: Option<SavedView>,
    /// Drawn in this frame.
    drawn: bool,
    /// Series on top of others.
    volumes: fusion::Volumes,
    dropped: Option<fusion::Dropped>,
    pairing: pair::Pairing,
    others: others::Others,
    /// What the pill above the tools is about, instead of the mouse.
    extra: Option<controls::Panel>,
    /// What was there before all phases of a series were laid out.
    before_phases: Option<SavedView>,
    true_size: true_size::TrueSize,
    comments: Option<notes::Sheet>,
    held: Option<notes::Held>,
    /// The user has just chosen not to close it.
    stays: bool,
    /// Many key images are to be marked or not.
    marking: Option<key_images::Question>,
    /// Series are to be put together or divided, see `arranged.rs`.
    arranging: Option<arranged::Sheet>,
    parts_asked: Option<u64>,
    /// The series that this request is for begins with its last image.
    from_the_end: Option<u64>,
    /// The user came to this one by scrolling, and it begins with its first image.
    steps_on: Option<u64>,
    /// The small picture of the body.
    scout: Option<scout::Scout>,
    /// The last one of [`Self::panel`].
    last_panel: Option<controls::Panel>,
    /// Of what is told about the other study, see `controls.rs`.
    told_height: f32,
    /// The series of the active tile when the thumbnails were drawn last.
    in_sight: Option<SeriesId>,
    /// The list in sight, and the thumbnail of the active tile.
    #[cfg(test)]
    seen_thumbnail: Option<(egui::Rect, egui::Rect)>,
    /// Its part of the window when it was drawn last.
    own: egui::Rect,
    /// What the date and the name on its images needed then, see [`Title::needs`].
    title_needs: f32,
    /// Beside another study: the tile that is used is alone at first.
    begins_alone: bool,
    /// The mouse is used on an image.
    dragging: bool,
    /// What is chosen with a text of an image, and where that is.
    choosing: Option<(usize, text::Choice, egui::Rect)>,
    /// Filters, subtraction and the panels for them.
    tools: tools::Tools,
    /// See `preview.rs`.
    plugins: preview::Held,
    /// Changed images on their way into the study.
    saving: roi::derived::Saving,
}

/// What a view needs from the application to draw itself.
pub struct ViewContext<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    pub services: Services<'a>,
    pub thumbnails: &'a mut Thumbnails,
    pub settings: &'a mut Settings,
    pub own_window: bool,
    /// Keys go to one view per window.
    pub keys: bool,
    pub full_screen: bool,
    /// The study that is compared with this one.
    pub pair: Option<Partner<'a>>,
    /// The other open studies and their titles.
    pub others: Vec<(ViewId, String)>,
    /// Other tabs are in sight beside this one.
    pub beside: bool,
    /// Where the controls are, when that is not above this view alone.
    pub stage: Option<egui::Rect>,
    /// This one has the tools of the stage.
    pub leads: bool,
    /// The series of the active tile as a volume, when another window has it.
    pub loaded: Option<(SeriesId, Arc<viewer_mpr::SeriesVolume>)>,
    /// Among the studies in sight, the newest first, for its colour.
    pub place: usize,
    /// The other open studies of the patient, and their places.
    pub open: Vec<(StudyId, usize)>,
    /// Another number after every change of the library.
    pub library_changes: u64,
    /// What has to be visible in every window, and why.
    pub notes: Vec<(String, String)>,
    /// The plug-ins that are switched on.
    pub plugins: Arc<Vec<crate::plugins::Offer>>,
    /// For the application.
    pub requests: Vec<ViewRequest>,
}

impl ViewContext<'_> {
    fn toggle_propagate(&mut self) {
        let on = !self.settings.propagates();
        (self.settings.sync_window, self.settings.sync_zoom) = (on, on);
        self.requests.push(ViewRequest::SaveSettings);
    }
}

/// The usual ones, rows first.
pub const LAYOUTS: [(u32, u32); 11] = [
    (1, 1),
    (1, 2),
    (2, 1),
    (2, 2),
    (1, 3),
    (2, 3),
    (3, 3),
    (3, 1),
    (3, 2),
    (1, 4),
    (2, 4),
];
const TILE_GAP: f64 = 2.0;
const SEPARATOR: egui::Color32 = egui::Color32::from_gray(56);

/// Files with ROIs are shown on the images, and are none themselves.
fn is_shown(series: &SeriesRow) -> bool {
    series.frame_count > 0 && !roi::is_roi_series(series)
}

/// Segmentations are other files with pixels. They are shown when somebody asks for them.
fn is_shown_first(series: &SeriesRow) -> bool {
    is_shown(series) && series.modality != "SEG"
}

impl StudyView {
    pub fn open(id: ViewId, study: StudyId, start: Option<SeriesId>, services: Services) -> Self {
        let mut view = Self {
            id,
            study,
            row: None,
            rois: Rois::open(id, study, services),
            series: Vec::new(),
            start,
            grid: Grid::new(1, 1),
            tiles: vec![Tile::Empty],
            active: 0,
            enlarged: None,
            laid_out: false,
            hung: hanging::Hung::default(),
            problem: None,
            help: false,
            smooth: true,
            library_changed: false,
            error: None,
            requests: 0,
            reading: None,
            following: None,
            before: Vec::new(),
            jump: None,
            image_soon: None,
            saved: None,
            drawn: false,
            volumes: fusion::Volumes::new(),
            extra: None,
            before_phases: None,
            true_size: Default::default(),
            comments: None,
            marking: None,
            arranging: None,
            parts_asked: None,
            from_the_end: None,
            steps_on: None,
            held: None,
            stays: false,
            scout: None,
            last_panel: None,
            begins_alone: false,
            told_height: 0.0,
            in_sight: None,
            #[cfg(test)]
            seen_thumbnail: None,
            own: egui::Rect::ZERO,
            title_needs: 0.0,
            dragging: false,
            choosing: None,
            tools: tools::Tools::default(),
            saving: roi::derived::Saving::default(),
            dropped: None,
            pairing: pair::Pairing::default(),
            others: others::Others::default(),
            plugins: preview::Held::default(),
        };
        view.read(services);
        let library = services.library.clone();
        services.tasks.query(move |_| {
            // Only a note for sorting; nothing is lost when it fails.
            let _ = library.mark_opened(study);
        });
        view
    }

    /// Reads the study and its series, again when its files or data have changed.
    pub fn read(&mut self, services: Services) {
        self.requests += 1;
        self.reading = Some(self.requests);
        self.following = None;
        let library = services.library.clone();
        let (view, request, study) = (self.id, self.requests, self.study);
        let to_hang = !self.laid_out;
        services.tasks.query(move |bus: &Bus| {
            let read = || -> Result<_, viewer_library::Error> {
                let row = library.study(study)?;
                let row = row.ok_or(viewer_library::Error::NotFound("study"))?;
                Ok((row, library.series(study)?))
            };
            let result = read().map_err(|e| e.to_string());
            let result = result.map(|(row, series)| {
                let sides = to_hang.then(|| hanging::sides_of(&series));
                Box::new((row, series, sides.unwrap_or_default()))
            });
            bus.send(Message::View(view, Answer::Study(request, result)));
        });
    }

    /// For the tab. It names the patient, so it must not be used as a window title.
    /// For the colours of the studies of one patient.
    pub fn is_same_patient(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (&self.row, &other.row) else {
            return false;
        };
        a.patient_id == b.patient_id
            && a.patient_name == b.patient_name
            && a.patient_birth_date == b.patient_birth_date
    }

    pub fn is_newer_than(&self, other: &Self) -> bool {
        let day = |v: &Self| v.row.as_ref().map(|r| r.study_date.clone());
        (day(self), self.study.0) > (day(other), other.study.0)
    }

    pub fn title(&self) -> String {
        let Some(row) = &self.row else {
            return "Study".into();
        };
        let name = person_name(&row.patient_name);
        let about = format!("{} {}", row.modalities.join(" "), date(&row.study_date));
        let title = match (name.trim(), about.trim()) {
            ("", "") => "Unnamed study".into(),
            ("", text) | (text, "") => text.into(),
            (name, about) => format!("{name}  {about}"),
        };
        if self.rois.is_unsaved() {
            format!("* {title}")
        } else {
            title
        }
    }

    // Results

    pub fn receive(&mut self, answer: Answer, services: Services) {
        match answer {
            Answer::Study(request, result) if self.reading == Some(request) => {
                self.reading = None;
                self.study_arrived(result, services);
            }
            // Asked for once more since then.
            Answer::Study(..) => {}
            Answer::Frames(request, frames) => self.frames_arrived(request, frames, services),
            Answer::Arrived(request, result) => self.arrived(request, result, services),
            Answer::KeyImages(change, result) => self.key_written(&change, result),
            Answer::Status(status, result) => self.status_written(status, result),
            Answer::Commented(request, stored, result) => {
                self.comments_written(request, *stored, result);
            }
            Answer::Comments(request, texts) => self.comments_arrived(request, texts),
            Answer::Earlier(request, rows) => self.pairing.earlier_arrived(request, rows),
            Answer::Previous(request, study) => self.previous_found(request, study, services),
            Answer::Others(request, rows) => self.others.arrived(request, rows),
            Answer::OthersSeries(request, study, series) => {
                self.others.series_arrived(request, study, series);
            }
            Answer::Rois(answer) => self.rois.receive(answer),
            Answer::Monitor(request, report) => self.monitor_reported(request, report),
            Answer::Phases(request, answer) => self.phases_arrived(request, answer, services),
            Answer::Parts(request, parts) => self.parts_arrived(request, *parts, services),
        }
    }

    fn study_arrived(&mut self, result: Result<Box<Opened>, String>, services: Services) {
        match result {
            Ok(study) => {
                let (row, series, sides) = *study;
                self.hung.sides.extend(sides);
                self.rois.set_locked(row.locked);
                if self.row.is_some() {
                    self.rois.look_again();
                }
                self.row = Some(row);
                self.series = series;
                self.error = None;
                self.read_tiles_again(services);
                if self.show_saved(services) {
                    return;
                }
                let known = |id: &SeriesId| {
                    arranged::is_own(*id) || self.series.iter().any(|s| s.id == *id)
                };
                if let Some(first) = self.start.take().filter(known) {
                    self.show_series(0, first, services);
                } else if !std::mem::replace(&mut self.laid_out, true) {
                    self.hang(services);
                }
                if !self.hung.keeps_empty {
                    self.fill_tiles(services);
                }
                if std::mem::take(&mut self.begins_alone) {
                    self.show_alone();
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Tiles whose series is gone become empty. The others show their images as before.
    fn read_tiles_again(&mut self, services: Services) {
        let before = std::mem::take(&mut self.before);
        let mut again = Vec::new();
        for (i, tile) in self.tiles.iter_mut().enumerate() {
            let Some(id) = tile.series() else {
                continue;
            };
            let shown = match &*tile {
                // It was to look like this when its images are there.
                Tile::Waiting(request, _) => {
                    let kept = before.iter().find(|b| b.0 == *request);
                    kept.map(|b| b.1.clone())
                }
                tile => tile.content().map(Content::keep),
            };
            // Closes the series, so that its images can be forgotten.
            *tile = Tile::Empty;
            again.push((i, id, shown));
        }
        if again.is_empty() {
            return;
        }
        // A file may have another content than before.
        self.volumes.clear();
        services.loader.forget_closed();
        films::films().close();
        for (i, id, shown) in again {
            self.show_series(i, id, services);
            if let (Some(kept), Some(Tile::Waiting(request, _))) = (shown, self.tiles.get(i)) {
                self.before.push((*request, kept));
            }
        }
    }

    fn frames_arrived(
        &mut self,
        request: u64,
        entries: Result<Vec<FrameEntry>, String>,
        services: Services,
    ) {
        if self.over_found(request, &entries) {
            return;
        }
        let before = self.before.iter().position(|b| b.0 == request);
        let before = before.map(|i| self.before.swap_remove(i));
        let jump = self.jump.take_if(|j| j.0 == request).map(|j| j.1);
        let from_the_end = self.from_the_end.take_if(|r| *r == request).is_some();
        let steps_on = self.steps_on.take_if(|r| *r == request).is_some();
        let has_a_place = from_the_end || steps_on || jump.is_some();
        let mut again = None;
        let mut new = None;
        for (i, tile) in self.tiles.iter_mut().enumerate() {
            if let Tile::Waiting(id, row) = tile
                && *id == request
            {
                let row = row.clone();
                let mut over = None;
                *tile = match entries {
                    Ok(entries) if entries.is_empty() => {
                        Tile::Failed(row, "It has no images.".into())
                    }
                    Ok(entries) => {
                        let order = before.as_ref().and_then(|b| b.1.order.as_ref());
                        let only = before.as_ref().is_some_and(|b| b.1.only_keys);
                        let images = KeyImages::arranged(entries, only, order);
                        let mut content = Content::with(row, images, services.loader);
                        if let Some((_, kept)) = &before {
                            (content.one_row, content.held) = (kept.one_row, kept.held);
                        }
                        content.set_smooth(self.smooth);
                        if arranged::is_mixed(content.row.id) {
                            // They are of many kinds.
                            content.viewport.apply_unrecorded(Command::SetWindow(
                                viewer_engine::WindowChoice::PerFrame,
                            ));
                        }
                        if before.is_none() {
                            content.middle_soon = !has_a_place && content.may_begin_inside();
                            content.pet_soon = true;
                            new = Some((content.row.id, i));
                        }
                        if let Some((_, kept)) = before {
                            content.restore(&kept, services.loader);
                            over = kept.over;
                        }
                        if let Some(at) = jump.and_then(|p| content.index_of(&p)) {
                            content.go_to(at);
                        }
                        if from_the_end {
                            content.go_to(usize::MAX);
                        }
                        Tile::Open(Box::new(content))
                    }
                    Err(e) => Tile::Failed(row, e),
                };
                again = over.map(|over| (i, over));
                break;
            }
        }
        if let Some((series, i)) = new {
            self.begin_as_hung(series, i);
        }
        if let Some((i, over)) = again {
            self.fuse_as(i, over, services);
        }
    }

    // Commands, used by the widgets, the tests and `--flow`.

    pub fn show_series(&mut self, tile: usize, id: SeriesId, services: Services) {
        let own = self.series.iter().find(|s| s.id == id && is_shown(s));
        let Some(row) = own
            .cloned()
            .or_else(|| marked::row_of(self.study, &self.series, id))
        else {
            return;
        };
        let Some(place) = self.tiles.get_mut(tile) else {
            return;
        };
        if let Some(why) = arranged::refusal(id, &self.series) {
            *place = Tile::Failed(row, why);
            return;
        }
        self.requests += 1;
        *place = Tile::Waiting(self.requests, row);
        if self.read_marked(id, self.requests, services) {
            return;
        }
        let (view, request, library) = (self.id, self.requests, services.library.clone());
        services.tasks.query(move |bus: &Bus| {
            let frames = library.frame_entries(id).map_err(|e| e.to_string());
            bus.send(Message::View(view, Answer::Frames(request, frames)));
        });
    }

    pub fn show_in_active(&mut self, id: SeriesId, services: Services) {
        self.show_series(self.active, id, services);
    }

    /// As soon as the series are known: a document has led to it.
    pub fn show_image_soon(&mut self, series: SeriesId, place: roi::Place) {
        self.image_soon = Some((series, place));
    }

    /// Where it is shown already, else in the active tile.
    fn show_image(&mut self, series: SeriesId, place: roi::Place, services: Services) {
        let find = |tile: &Tile| tile.content()?.index_of(&place);
        let mut tiles = vec![self.active];
        tiles.extend((0..self.tiles.len()).filter(|i| self.is_visible(*i)));
        for i in tiles.iter().copied() {
            if let Some(at) = self.tiles.get(i).and_then(find) {
                self.activate(i);
                self.apply(Command::GoTo(at));
                return;
            }
        }
        // In another phase of what is shown, where all that the user has set can stay.
        let phase = |i: &usize| Some((*i, self.tiles.get(*i)?.content()?.phase_of(&place)?));
        if let Some((tile, phase)) = tiles.iter().find_map(phase) {
            self.activate(tile);
            self.show_phase(phase, services.loader);
            if let Some(at) = self.active().and_then(|c| c.index_of(&place)) {
                self.apply(Command::GoTo(at));
                return;
            }
        }
        self.show_series(self.active, series, services);
        if let Some(Tile::Waiting(request, _)) = self.tiles.get(self.active) {
            self.jump = Some((*request, place));
        }
    }

    pub fn set_layout(&mut self, rows: u32, columns: u32, services: Services) {
        let grid = Grid::new(rows, columns);
        self.laid_out = true;
        self.hung.keeps_empty = false;
        self.before_phases = None;
        self.begins_alone = false;
        self.enlarged = None;
        if grid == self.grid {
            return;
        }
        // The active tile stays when there are fewer.
        if self.active >= grid.cells() {
            self.tiles.swap(0, self.active);
            self.active = 0;
        }
        self.grid = grid;
        self.tiles.resize_with(grid.cells(), Tile::default);
        self.fill_tiles(services);
    }

    fn series_beside(&self, forward: bool) -> Option<SeriesId> {
        self.series_after(self.active, forward, false)
    }

    /// Puts series that are not visible yet into empty tiles.
    fn fill_tiles(&mut self, services: Services) {
        for i in 0..self.tiles.len() {
            if self.tiles[i].series().is_none() {
                let shown: Vec<_> = self.tiles.iter().filter_map(Tile::series).collect();
                let next = self
                    .series
                    .iter()
                    .find(|s| is_shown_first(s) && !shown.contains(&s.id));
                if let Some(id) = next.map(|s| s.id) {
                    self.show_series(i, id, services);
                }
            }
        }
    }

    pub fn activate(&mut self, tile: usize) {
        if tile < self.tiles.len() {
            self.active = tile;
            self.enlarged = self.enlarged.map(|_| tile);
        }
    }

    fn set_smooth(&mut self, on: bool) {
        self.smooth = on;
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.set_smooth(on);
        }
    }

    fn toggle_smooth(&mut self, cx: &mut ViewContext) {
        let on = !self.active().map_or(self.smooth, Content::is_smooth);
        self.set_smooth(on);
        cx.settings.smooth = on;
        cx.requests.push(ViewRequest::SaveSettings);
    }

    /// Of the ROIs while one of their tools is active, else of the view.
    fn undo(&mut self, back: bool) {
        if self.rois.tool().is_some() || (back && self.rois.undoes()) {
            self.rois.undo(back);
            return;
        }
        match self.active_mut() {
            Some(content) if back => content.undo(),
            Some(content) => content.redo(),
            None => {}
        }
    }

    /// Images of the series side by side in the active tile.
    pub fn set_images(&mut self, rows: u32, columns: u32) {
        if let Some(content) = self.active_mut() {
            content.set_grid(Grid::new(rows, columns));
        }
    }

    /// Shows the active tile alone, or all of them again.
    pub fn toggle_enlarged(&mut self) {
        let several = self.tiles.len() > 1 && self.enlarged.is_none();
        self.enlarged = several.then_some(self.active);
    }

    /// Two studies to be compared begin with one image each, of the same size.
    pub fn show_alone(&mut self) {
        if self.series.is_empty() {
            self.begins_alone = true;
        } else if self.tiles.len() > 1 {
            self.enlarged = Some(self.active);
        }
    }

    fn is_visible(&self, tile: usize) -> bool {
        self.enlarged.is_none_or(|e| e == tile)
    }

    /// Changes the active tile. Others follow when they are drawn, if they are linked.
    pub fn apply(&mut self, command: Command) {
        if let Some(content) = self.active_mut() {
            content.apply(command);
        }
    }

    pub fn apply_to_all(&mut self, command: &Command) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.apply_alone(command.clone());
        }
    }

    // State

    /// The series of the active tile and its image, which may be on its way still.
    pub fn front(&self) -> Option<(SeriesId, ImageId)> {
        let content = self.active()?;
        let entry = content.key_images.entry(content.viewport.state().frame)?;
        Some((self.tile_series(self.active)?, entry.image))
    }

    /// Asks for the active series as a film. None without images.
    pub fn movie(&mut self, usual: f64) -> Option<feature::Command> {
        let content = self.active_mut()?;
        if content.viewport.frame_count() == 0 {
            return None;
        }
        let rate = content.player(usual).cine.rate();
        let series = self.tile_series(self.active)?;
        let shown = crate::movie::Shown {
            view: self.save(),
            rate,
            slice: self
                .active()
                .map(Content::slice_in_time)
                .unwrap_or_default(),
        };
        Some(feature::Command::Movie {
            study: self.study,
            series,
            shown: Some(Box::new(shown)),
        })
    }

    /// The same for pictures as files. It begins with the image in front.
    pub fn images(&mut self, format: crate::movie::Format) -> Option<feature::Command> {
        match self.movie(1.0)? {
            feature::Command::Movie {
                study,
                series,
                shown,
            } => Some(feature::Command::Images {
                study,
                series: Some(series),
                shown,
                format,
            }),
            _ => None,
        }
    }

    /// The image in front as a picture for the clipboard.
    pub fn copy(&mut self, named: bool) -> Option<feature::Command> {
        match self.movie(1.0)? {
            feature::Command::Movie {
                study,
                series,
                shown: Some(shown),
            } => Some(feature::Command::Copy {
                study,
                series,
                shown,
                named,
            }),
            _ => None,
        }
    }

    /// How the view shows its images, for pictures of the study.
    pub fn shown_as(&mut self) -> Option<Box<crate::movie::Shown>> {
        match self.movie(1.0)? {
            feature::Command::Movie { shown, .. } => shown,
            _ => None,
        }
    }

    /// The image in front with its ROIs as a DICOM image in the study.
    pub fn capture(&mut self, mark: bool) -> Option<feature::Command> {
        match self.movie(1.0)? {
            feature::Command::Movie {
                study,
                series,
                shown,
            } => Some(feature::Command::Capture {
                study,
                series: Some(series),
                shown,
                which: (crate::movie::Extent::Image, crate::movie::Pictures::Range),
                mark,
            }),
            _ => None,
        }
    }

    /// Asks for all elements of that image. None without images.
    pub fn meta_data(&self) -> Option<feature::Command> {
        let (series, image) = self.front()?;
        Some(feature::Command::MetaData {
            study: self.study,
            series: Some(series),
            image: Some(image),
            view: Some(self.id),
        })
    }

    pub fn active(&self) -> Option<&Content> {
        self.tiles.get(self.active)?.content()
    }

    pub fn active_mut(&mut self) -> Option<&mut Content> {
        self.tiles.get_mut(self.active)?.content_mut()
    }

    #[cfg(test)]
    pub fn active_tile(&self) -> usize {
        self.active
    }

    /// For `--flow` and tests: one tile has all the place.
    pub fn is_enlarged(&self) -> bool {
        self.enlarged.is_some()
    }

    #[cfg(test)]
    pub fn series_ids(&self) -> Vec<SeriesId> {
        self.series.iter().map(|s| s.id).collect()
    }

    /// For the steps of `--flow`.
    pub fn series_rows(&self) -> &[SeriesRow] {
        &self.series
    }

    pub fn tile_series(&self, tile: usize) -> Option<SeriesId> {
        self.tiles.get(tile).and_then(Tile::series)
    }

    pub fn rois(&self) -> &Rois {
        &self.rois
    }

    #[allow(dead_code)] // For the tests and `--flow`.
    pub fn rois_mut(&mut self) -> &mut Rois {
        &mut self.rois
    }

    /// Before each frame, also behind another tab. Returns what can be closed now.
    pub fn logic(&mut self, ctx: &egui::Context, services: Services) -> Option<Leaving> {
        let rois = self.rois.logic(ctx, services);
        self.leave_comments(rois)
    }

    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Everything that can be shown is on screen.
    pub fn settled(&self) -> bool {
        self.answered() && !self.rois.counts_pixels()
    }

    /// The images and ROIs are as the last input made them. Values of pixels may still be
    /// counted, which is said in their place.
    pub fn answered(&self) -> bool {
        let read = self.row.is_some() && self.reading.or(self.following).is_none();
        let read = read && self.parts_asked.is_none();
        let mut visible = self.tiles.iter().enumerate();
        let done =
            visible.all(|(i, t)| t.settled() || (!self.is_visible(i) && t.content().is_some()));
        let mut shown = self.tiles.iter().filter_map(Tile::content);
        let done = done && !shown.any(Content::gets_window) && self.true_size.settled();
        let tools = self.tools.settled();
        self.error.is_some()
            || (read && done && tools && self.pair_settled() && self.rois.answered())
    }

    /// Call after all windows are drawn. A view behind another tab gives its memory back.
    pub fn end_frame(&mut self) {
        if !std::mem::take(&mut self.drawn) {
            for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
                content.hide();
            }
            self.rois.hide();
        }
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        self.drawn = true;
        if cx.gfx.is_some_and(|g| g.is_lost()) {
            cx.services.ask(feature::Request::DeviceLost);
        }
        if self.smooth != cx.settings.smooth {
            self.set_smooth(cx.settings.smooth);
        }
        if std::mem::take(&mut self.library_changed) {
            cx.requests.push(ViewRequest::LibraryChanged);
        }
        self.begin_pets(&cx.settings.pet);
        self.follow_protocol(cx);
        self.fuse_as_hung(cx.settings.pet.fuse, cx.services);
        let salt = ("view", self.id);
        if cx.keys && !ui.ctx().egui_wants_keyboard_input() {
            self.keys(ui, cx);
        }
        self.rois.take_settings(&cx.settings.rois);
        if cx.settings.rois.list {
            egui::Panel::right(ui.scope_id().with((salt, "roi-list")))
                .frame(theme::well().inner_margin(8))
                .exact_size(roi::LIST_WIDTH)
                .resizable(false)
                .show(ui, |ui| self.rois.list(ui));
        }
        let soon = self
            .image_soon
            .take_if(|_| self.row.is_some() && !self.series.is_empty());
        if let Some((series, place)) = self.rois.take_jump().or(soon) {
            self.show_image(series, place, cx.services);
        }
        if self.rois.has_notices() {
            egui::Panel::bottom(ui.scope_id().with((salt, "roi-notices")))
                .frame(theme::bar(cx.own_window))
                .show(ui, |ui| self.rois.notices(ui));
        }
        if let Some(problem) = self.problem.clone() {
            egui::Panel::bottom(ui.scope_id().with((salt, "problem")))
                .frame(theme::bar(cx.own_window))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::ERROR, problem);
                        if theme::tool(ui, theme::Close, false, "Close message").clicked() {
                            self.problem = None;
                        }
                    });
                });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Some(error) = &self.error {
                let rect = ui.max_rect();
                theme::notice(ui, rect, "The study cannot be opened", error, theme::ERROR);
                return;
            }
            let stage = self.stage(ui, cx);
            if self.own != ui.max_rect() {
                self.own = ui.max_rect();
                if cx.pair.is_some() {
                    // The other study was drawn beside what was here before.
                    ui.ctx().request_repaint();
                }
            }
            self.tile_grid(ui, stage, cx);
            self.controls(ui, stage, cx);
        });
        if self.rois.windows(ui, &mut cx.settings.rois) {
            cx.requests.push(ViewRequest::SaveSettings);
        }
        self.fusion_question(ui);
        self.help_window(ui, cx);
        self.measuring(ui, cx);
        self.leaving_questions(ui, cx.services);
        self.marking_question(ui, cx.services);
        self.arrange_sheet(ui, cx.services);
        self.matrix(ui, cx);
        if self.error.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            cx.requests.push(ViewRequest::Close);
        }
    }

    /// Lines between the tiles. The tiles fill the rest.
    fn gaps(&self, ui: &Ui, area: egui::Rect) {
        let line = Stroke::new(3.0 * TILE_GAP as f32, SEPARATOR);
        let (rows, columns) = (self.grid.rows(), self.grid.columns());
        for i in 1..columns {
            let x = area.left() + area.width() * i as f32 / columns as f32;
            ui.painter().vline(x, area.y_range(), line);
        }
        for i in 1..rows {
            let y = area.top() + area.height() * i as f32 / rows as f32;
            ui.painter().hline(area.x_range(), y, line);
        }
    }

    /// With the shift key held, all tiles show the point under the pointer.
    fn points(
        &mut self,
        ui: &Ui,
        tiles: &[(usize, egui::Rect, egui::Response)],
    ) -> Vec<Option<Result<CursorHit, Refusal>>> {
        // The ROI tools have another use for the key.
        let free = self.rois.tool().is_none();
        let shift = free && ui.input(|i| i.modifiers.shift_only() && !i.pointer.any_down());
        let under = |t: &&(usize, egui::Rect, egui::Response)| t.2.hover_pos().is_some();
        let Some((tile, rect, response)) = tiles.iter().find(under).filter(|_| shift) else {
            return Vec::new();
        };
        let at = response.hover_pos().and_then(|pointer| {
            let content = self.tiles[*tile].content()?;
            content.point_at(pointer, *rect, ui.pixels_per_point().into())
        });
        self.show_point(*tile, at)
    }

    /// What the images say about their study.
    fn title_on_images(&self, cx: &ViewContext) -> Title {
        let hidden = cx.settings.hide_identity;
        let (name, about) = self.identity(hidden);
        let day = self.row.as_ref().map_or("", |r| r.study_date.as_str());
        let title = match look::day_title(day) {
            none if none.is_empty() => "No study date".into(),
            title => title,
        };
        Title {
            title,
            day: look::day(day),
            who: (!hidden).then_some((name, about)),
            color: look::of_study(cx.place),
            other: 0.0,
            by_image: self.row.as_ref().is_some_and(|r| r.merged_count > 0),
            series_first: self.tiles.len() > 1
                && self.enlarged.is_none()
                && cx.pair.is_none()
                && self.row.as_ref().is_none_or(|r| r.merged_count == 0),
        }
    }

    /// Which part of the view has the tiles, and in which of it nothing floats. One row of
    /// images goes below all controls, and more rows only below the thumbnails: they are fitted
    /// into what these leave free. Many small ones stay beside them.
    fn room(&self, own: egui::Rect, stage: Stage) -> [egui::Rect; 2] {
        let own = stage.beside_panels(own);
        let free = stage.free(own);
        let one_image = |t: &Tile| t.content().is_none_or(|c| c.grid().cells() == 1);
        let tiles = self.tiles.iter().enumerate();
        let mut visible = tiles.filter(|(i, _)| self.is_visible(*i));
        let alone = self.enlarged.is_some();
        let large = visible.all(|(_, t)| one_image(t)) && (alone || self.grid.columns() <= 2);
        let images = match () {
            _ if stage.hidden => free,
            _ if large && (alone || self.grid.rows() == 1) => own,
            _ if large => egui::Rect::from_x_y_ranges(own.x_range(), free.y_range()),
            _ => free,
        };
        // In a window that is too small for all of it the images count more.
        if images.width() < 80.0 || images.height() < 80.0 {
            return [own; 2];
        }
        [images, free]
    }

    fn tile_grid(&mut self, ui: &mut Ui, stage: Stage, cx: &mut ViewContext) {
        let own = ui.max_rect();
        let [images, free] = self.room(own, stage);
        self.plugins.free = Some(free);
        let line = stage.text_line(own);
        // Nothing is painted twice.
        let [top, bottom] = [images.top(), images.bottom()];
        for around in [
            own.with_max_y(top),
            own.with_min_y(bottom),
            egui::Rect::from_min_max(pos2(own.left(), top), pos2(images.left(), bottom)),
            egui::Rect::from_min_max(pos2(images.right(), top), pos2(own.right(), bottom)),
        ] {
            if around.is_positive() {
                ui.painter().rect_filled(around, 0.0, theme::IMAGE);
            }
        }
        // Tiles begin and end on whole pixels, so that images are not resampled.
        let scale = f64::from(ui.pixels_per_point());
        let px = |v: f32| (f64::from(v) * scale).round();
        let area = Area {
            x: px(images.left()),
            y: px(images.top()),
            width: px(images.right()) - px(images.left()),
            height: px(images.bottom()) - px(images.top()),
        };
        guide::seen(
            ui,
            guide::chapters::IMAGES,
            "viewer",
            images.intersect(free),
        );
        let mut dropped = None;
        let several = self.tiles.len() > 1 && self.enlarged.is_none();
        let places: Vec<(usize, Area)> = match self.enlarged {
            Some(tile) => vec![(tile, area)],
            None => {
                let cells = self.grid.split(area, TILE_GAP);
                cells.into_iter().enumerate().collect()
            }
        };
        if several {
            self.gaps(ui, images);
        }
        for i in (0..self.tiles.len()).filter(|i| !places.iter().any(|p| p.0 == *i)) {
            if let Some(content) = self.tiles[i].content_mut() {
                content.hide();
            }
        }
        // Both studies write in the same size, also where the thumbnails take some of the room.
        let partner = cx.pair.as_ref().filter(|_| cx.stage.is_some());
        let partner = partner.map(|p| p.view.own).filter(|r| r.is_positive());
        let narrower = partner.map(|other| stage.free(other).width().min(free.width()));
        // The same for the tiles of one study.
        let width = |r: &Area| {
            let x = [r.x, r.x + r.width].map(|v| (v / scale) as f32);
            free.x_range()
                .intersection(egui::Rangef::new(x[0], x[1]))
                .span()
        };
        let text_width = places.iter().map(|(_, r)| width(r)).chain(narrower);
        let text_width = text_width.fold(f32::INFINITY, f32::min);
        let mut drawn = Vec::new();
        let mut canvases = Vec::new();
        let places_count = places.len();
        for (i, r) in places {
            let pt = |v: f64| (v / scale) as f32;
            let rect =
                egui::Rect::from_min_size(pos2(pt(r.x), pt(r.y)), vec2(pt(r.width), pt(r.height)));
            if rect.width() < 1.0 || rect.height() < 1.0 {
                continue;
            }
            let id = ui.scope_id().with(("tile", self.id, i));
            let mut response = ui.interact(rect, id, Sense::click_and_drag());
            let edge = id.with("place");
            // ROIs come first, and every place of the image can be drawn on.
            let free_edge = ui.ctx().is_being_dragged(edge)
                || (!self.rois.draws_with_tool() && !self.rois.is_any_under_pointer(ui, i));
            if let Some(content) = self.tiles[i].content_mut() {
                content.slider = None;
                if free_edge && content.viewport.frame_count() > 1 {
                    content.slide(ui, edge, rect, &mut response);
                }
                if content.slider == Some(true) {
                    self.active = i;
                    self.pairing.touched = true;
                }
            }
            if let Some(content) = self.tiles[i].content_mut() {
                let free = free.intersect(rect);
                // One image beside one of the other study has the same area as that.
                let fit = match narrower.filter(|_| places_count == 1) {
                    Some(width) => free.shrink2(vec2((free.width() - width).max(0.0) / 2.0, 0.0)),
                    None => match content.shape_on_screen() {
                        Some(ratio) if places_count == 1 => {
                            stage.beside_header(free, ratio, &controls::taken(ui.ctx()))
                        }
                        _ => free,
                    },
                };
                content.leave_free(rect, free, fit, scale);
                content.text_line = line;
                content.text_width = text_width;
            }
            let content = self.tiles[i].content();
            let mut on = content.map_or_else(Vec::new, |c| c.canvases(rect, scale));
            self.rois.prepare(&mut on);
            canvases.push(on);
            if response.is_pointer_button_down_on() || response.clicked() {
                self.active = i;
                self.pairing.touched = true;
            }
            drawn.push((i, rect, response));
        }
        let under = drawn.iter().zip(canvases);
        let under = under.map(|((tile, _, response), canvases)| roi::Under {
            tile: *tile,
            response,
            canvases,
        });
        self.dragging = drawn.iter().any(|(_, _, r)| r.dragged());
        let taken = self.rois.input(ui, &under.collect::<Vec<_>>());
        for (i, rect, response) in &drawn {
            self.tiles[*i].input(
                ui,
                *rect,
                response,
                !taken,
                cx.settings.mouse,
                cx.settings.scrolling,
            );
        }
        self.take_steps(cx.settings.scrolling, cx.services);
        let no_tool = self.rois.tool().is_none();
        if no_tool
            && drawn
                .iter()
                .any(|(_, _, response)| response.double_clicked())
        {
            if self.tiles.len() > 1 {
                self.toggle_enlarged();
                // The other tiles are drawn or left out from the next frame on.
                ui.ctx().request_repaint();
            } else {
                self.apply(Command::SetZoom(Zoom::Fit));
            }
        }
        self.tick(ui.ctx(), cx.services.loader);
        self.take_shift();
        self.saving.logic();
        self.use_voi_lut(cx.settings.use_voi_lut);
        self.keep_true_size(ui, cx);
        // One frame shows all that follows from the input.
        self.follow(cx.settings, cx.services.loader);
        self.follow_partner(ui, cx);
        self.build_overs(ui.ctx(), cx.services);
        let points = self.points(ui, &drawn);
        for (i, ..) in &drawn {
            if let Some(content) = self.tiles[*i].content_mut() {
                content.learn(cx.services.loader);
                content.sort_now(cx.services.loader);
                content.aim_film(cx.services.loader);
                content.update(ui, cx.gfx);
            }
        }
        self.look_for_phases(cx);
        self.rois.active = self.active;
        self.rois.plain = stage.hidden;
        self.rois.faded = self.dragging && !taken;
        let with_rois: Vec<usize> = drawn.iter().map(|d| d.0).collect();
        let with_rois = with_rois
            .into_iter()
            .filter(|i| !self.rois.on_image(*i).is_empty());
        let with_rois: Vec<usize> = with_rois.collect();
        self.rois.begin_paint();
        let mut title = self.title_on_images(cx);
        let heights = drawn.iter().map(|(_, r, _)| free.intersect(*r).height());
        let size = text_width.min(heights.fold(f32::INFINITY, f32::min) * 1.6);
        let needs = title.needs(ui.painter(), size);
        if std::mem::replace(&mut self.title_needs, needs) != needs {
            // The other study may be drawn already.
            ui.ctx().request_repaint();
        }
        let other = cx.pair.as_ref().filter(|_| partner.is_some());
        title.other = other.map_or(0.0, |p| p.view.title_needs);
        let mut turned = 0.0;
        let responses: Vec<_> = drawn.iter().map(|d| (d.0, d.2.clone())).collect();
        for (i, rect, response) in drawn {
            let point = points.get(i).and_then(Option::as_ref);
            let mut marks = self.marks(i, point, cx.settings);
            self.partner_marks(i, &mut marks, cx);
            let has_rois = with_rois.contains(&i);
            // Of the frame before, as the ROIs are drawn over the image.
            let crowded = self.rois.crowded_before(i);
            if let Some(content) = self.tiles[i].content_mut() {
                content.marks = marks;
                content.has_rois = has_rois;
                content.crowded = crowded;
            }
            let input = TileInput {
                gfx: cx.gfx,
                settings: cx.settings,
                active: i == self.active,
                mark: match i == self.active && (several || cx.beside) {
                    false => ActiveMark::None,
                    // Keys and the controls are for one image in the whole window.
                    true if cx.beside && !cx.keys => match several {
                        true => ActiveMark::OfOther,
                        false => ActiveMark::None,
                    },
                    true => ActiveMark::Here,
                },
                title: Some(&title),
            };
            let tile = &mut self.tiles[i];
            ui.push_id(("tile", self.id, i), |ui| {
                tile.draw(ui, rect, &response, &input);
            });
            if let Some(content) = self.tiles[i].content() {
                let mut canvases = content.canvases(rect, scale);
                let floating = controls::taken(ui.ctx());
                for canvas in &mut canvases {
                    canvas.texts.extend(&floating);
                }
                self.rois.prepare(&mut canvases);
                self.rois.paint(ui, i, canvases, &cx.settings.rois);
            }
            self.choice_on_image(ui, i, &response);
            turned += self.magnifier(ui, i, rect, &response, &input);
            if let Some(content) = self.tiles[i].content_mut() {
                content.draw_above(ui.painter());
            }
            let mine = |d: &DraggedSeries| d.0 == self.id;
            if response
                .dnd_hover_payload::<DraggedSeries>()
                .is_some_and(|d| mine(&d))
            {
                ui.painter()
                    .rect_filled(rect, 0.0, theme::ACCENT.gamma_multiply(0.25));
            }
            // First, as a question about one kind of what is dropped takes any kind away.
            if let Some(d) = response.dnd_hover_payload::<DraggedOther>() {
                others::drop_hint(ui, rect, d.0 == self.study);
                if let Some(d) = response.dnd_release_payload::<DraggedOther>() {
                    if d.0 == self.study {
                        dropped = Some((i, d.1, ui.input(|i| i.pointer.interact_pos())));
                    } else {
                        cx.requests.push(ViewRequest::SeriesBeside(d.0, d.1));
                    }
                }
            }
            if let Some(d) = response.dnd_release_payload::<DraggedSeries>()
                && mine(&d)
            {
                dropped = Some((i, d.1, ui.input(|i| i.pointer.interact_pos())));
            }
        }
        self.right_button(ui, responses, cx);
        Self::turn_magnifier(ui, turned, cx);
        self.check_status(ui, cx);
        self.rois.end_paint(ui.ctx());
        if let Some((tile, series, at)) = dropped {
            self.drop_series(tile, series, at, cx.services);
        }
        self.drop_menu(ui, cx.services);
    }
}
