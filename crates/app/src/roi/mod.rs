//! ROIs in the viewer: drawing, editing, measuring and saving. One [`Rois`] for each open
//! study, so that an image that is in two tiles shows the same ROIs in both.
//!
//! The parts:
//! - [`images`] knows the images, and gives them the numbers that the tools use;
//! - [`canvas`] is an image on the screen, [`input`] takes the pointer and the keys there,
//!   and [`paint`] draws on it;
//! - [`values`] writes measured values with their units;
//! - [`store`] reads and saves versions, on the thread in [`worker`];
//! - [`by_hand`] keeps the sizes and the values of pixels that somebody has set, [`calibrate`]
//!   and [`pixels`] are the panels for them, and [`derived`] makes a new series of the values;
//! - [`paper`] gives them to the pages that are printed;
//! - [`bar`] has the tools, [`panel`] the properties of the selected ROI, and [`notices`] what
//!   the user has to know or decide.

mod bar;
mod by_hand;
mod calibrate;
mod canvas;
mod commands;
#[cfg(test)]
mod commands_tests;
mod contours;
#[cfg(test)]
mod contours_tests;
pub mod copies;
#[cfg(test)]
mod copies_tests;
pub mod derived;
mod floating;
mod fused;
mod graphs;
#[cfg(test)]
mod graphs_tests;
mod growing;
#[cfg(test)]
mod hand_tests;
mod horos_file;
#[cfg(test)]
mod horos_tests;
mod icons;
mod images;
mod input;
mod layer;
mod list;
#[cfg(test)]
mod many_tests;
mod menu;
mod notices;
mod order;
mod paint;
mod panel;
mod paper;
mod pixels;
mod places;
mod plugins;
mod settings;
mod sheet;
mod store;
pub use store::{SavedRois, images_with_rois, measured};
mod slab;
pub mod solid;
pub use values::{
    area as area_text, length as length_text, number as number_text, of_measurement as value_of,
};
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod taken_over_tests;
#[cfg(test)]
pub(crate) mod tests;
mod time;
#[cfg(test)]
mod time_tests;
mod values;
mod worker;
mod xml_file;

#[cfg(test)]
pub use by_hand::Calibration;
pub use by_hand::{AsOf, Book, adjustment, back_up, revision};
pub use canvas::Canvas;
pub use commands::in_menu;
pub use fused::Fused;
pub use graphs::Kind as GraphKind;
pub use horos_file::{is_horos_file, refused_without_image};
pub use images::Place;
pub use input::Under;
pub use list::{WIDTH as LIST_WIDTH, kind};
pub use paper::{Drawing, InLibrary, InVolume, Sheet};
pub use places::left_out;
pub use settings::{Names, Settings};
pub use worker::Answer;

#[cfg(test)]
pub use paper::save_elsewhere;
#[cfg(test)]
pub use store_tests::{
    printed_kinds as all_kinds, save_on_images, save_one_on_every_image, saved_regions,
};

pub use bar::{TOOLS, usual_key};

use crate::feature::Request;
use crate::tasks::{Bus, Services, lock};
use crate::viewer::ViewId;
use eframe::egui::{self, Rect, Vec2};
use growing::Growing;
use images::{Facts, Images, Known};
use order::Order;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use store::{Choice, Found, ImageSnapshot, Loaded, RoiSnapshot, SaveFailure, Snapshot, Store};
use values::{Measured, Pixels};
use viewer_engine::LoadedFrame;
use viewer_library::{ImageId, SeriesId, SeriesRow, StudyId};
use viewer_roi::{Point, Roi};
use viewer_roi_store::Version;
use viewer_roi_tools::{Clipboard, Document, Editor, ImageKey, Limits, Refusal, RoiId, Tool};
use worker::{Job, Worker};

/// Saved when nothing was changed for so long.
const PAUSE: Duration = Duration::from_secs(2);
/// After a save that failed.
const AGAIN: Duration = Duration::from_secs(30);

/// Whether a series only has files with ROIs of this program or of Horos. They are shown on
/// the images, and are no images themselves.
pub fn is_roi_series(series: &SeriesRow) -> bool {
    matches!(
        (series.modality.as_str(), series.description.as_str()),
        (
            "SR",
            "ROI measurements" | viewer_roi::horos::SERIES_DESCRIPTION
        ) | ("SEG", "ROI segmentation")
    )
}

/// For copies that name the patient.
pub const NOTE_ON_SENDING: &str =
    "ROIs of the studies go along, with the names and comments that you typed.";

type Entry = (RoiId, Arc<Roi>);
type OnImage = (ImageKey, Vec<Entry>);

/// All ROIs at one moment.
#[derive(Clone, Default)]
struct Content(Vec<OnImage>);

impl Content {
    fn of(document: &Document) -> Self {
        let on = |key| {
            let rois = document.rois(key).map(|(id, roi)| (id, Arc::clone(roi)));
            (key, rois.collect())
        };
        Self(document.images().map(on).collect())
    }
}

impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        let same = |(a, b): (&Entry, &Entry)| a.0 == b.0 && (Arc::ptr_eq(&a.1, &b.1) || a.1 == b.1);
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|(a, b)| {
                a.0 == b.0 && a.1.len() == b.1.len() && a.1.iter().zip(&b.1).all(same)
            })
    }
}

enum Reading {
    /// For the first time, or once more after a failure.
    Runs,
    Done,
    Failed(String),
}

/// Several versions of the same ROIs. Nothing can be changed until one is chosen.
struct Conflict {
    choices: Vec<Choice>,
    /// One of them is on the screen, or all together.
    shown: Option<usize>,
    /// The first choice was never saved. It follows these versions.
    mine: Option<Vec<Version>>,
}

/// Why the ROIs have to be saved before something else can happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaving {
    Tab,
    Program,
}

/// The values beside an ROI on the screen.
#[derive(Clone, Debug)]
pub struct Label {
    pub tile: usize,
    pub id: Option<RoiId>,
    pub rect: Rect,
    /// Where it would be if it was in nobody's way. The user moves it from there.
    base: egui::Pos2,
    /// Nothing of the image can be seen below it.
    card: bool,
    /// The line from the outline of its ROI, where there is one.
    #[cfg_attr(not(test), expect(dead_code, reason = "tests look where it goes"))]
    tie: places::Tie,
    pub lines: Vec<String>,
}

pub struct Rois {
    view: ViewId,
    bus: Bus,
    /// ROIs of XML files that the user has not added yet.
    offered: Option<xml_file::Offered>,
    /// Where the last short note was.
    said_at: Option<Rect>,
    /// The tile that commands without a pointer are for.
    pub active: usize,
    document: Document,
    editor: Editor,
    /// None leaves the mouse to the viewer.
    tool: Option<Tool>,
    /// The ROI that the menu of the right button is about.
    pointed: Option<RoiId>,
    /// The state after something was done to ROIs without a tool, which the next "Undo" is about.
    loose: Option<u64>,
    images: Images,
    store: Store,
    worker: Option<Worker>,
    /// Raised when statistics that are on their way no longer count.
    epoch: u64,
    reading: Reading,
    /// The ROIs of the library have been shown once.
    loaded: bool,
    /// Read, but something is being drawn.
    waiting: Option<Box<Loaded>>,
    /// Files with ROIs that were read or written.
    files: HashSet<ImageId>,
    locked: bool,

    /// The identity of each ROI in all versions.
    uids: HashMap<RoiId, String>,
    measured: HashMap<RoiId, Measured>,
    /// Pixels that cannot be read.
    unreadable: HashMap<RoiId, Arc<Roi>>,
    texts: HashMap<RoiId, (Arc<Roi>, Vec<String>)>,
    /// Of the lengths in the texts that are kept.
    unit: crate::length::Unit,
    /// How many ROIs there were at this revision, for `color_in_turn`.
    counted: Option<(u64, usize)>,
    /// The same on thick images. These are never saved.
    slabs: slab::Texts,
    fused: fused::Texts,

    /// What the newest version has.
    saved: Content,
    /// The revision that `unsaved` is about.
    seen: Option<u64>,
    unsaved: bool,
    /// Also when nothing was changed: a conflict was settled.
    must_save: bool,
    changed: Instant,
    /// What is on its way to the library.
    saving: Option<Content>,
    saves: u64,
    save_problem: Option<String>,
    /// When it may be tried again without being asked.
    not_before: Option<Instant>,
    leaving: Option<Leaving>,
    conflict: Option<Conflict>,
    /// ROIs in the files that cannot be shown, so that the next version is without them.
    left_out: usize,
    left_out_accepted: bool,
    /// About the files, in one notice until it is closed.
    notes: Vec<String>,
    /// There is a new version that the application does not know of.
    news: bool,

    /// Of the pointer.
    grab: Option<input::Grab>,
    message: Option<input::Said>,
    labels: Vec<Label>,
    /// The images that were drawn last, by tile.
    on_screen: Vec<(usize, Canvas)>,
    /// How far the user moved the values of an ROI.
    moved_labels: HashMap<RoiId, Vec2>,
    /// Small labels instead of cards.
    pub plain: bool,
    /// The mouse works on the image, and the values give way.
    pub faded: bool,
    drawings: paint::Drawings,
    /// Those under the magnifying glass.
    lens: paint::Drawings,
    layers: layer::Textures,
    /// Of images with very many ROIs, by tile and place in it: those of the last frame that were
    /// not drawn yet, and those of this one.
    sheets: HashMap<(usize, usize), sheet::Kept>,
    sheets_now: HashMap<(usize, usize), sheet::Kept>,
    /// Of the labels.
    places: places::Places,
    /// Images with too many ROIs for the values of all, by tile, with their number.
    crowded: Vec<(usize, Place, usize)>,
    crowded_before: Vec<(usize, Place, usize)>,
    /// Of region growing.
    previews: HashMap<ImageKey, paint::Drawings>,
    form: panel::Form,
    /// Chosen in the menu, back or forth.
    undo_asked: Option<bool>,

    // Of the commands and the list.
    /// The images by series. `None` until the library has answered.
    order: Option<Arc<Order>>,
    /// Raised with every answer about the order.
    ordered: u64,
    clipboard: Option<Clipboard>,
    range: Option<commands::Range>,
    growing: Option<Growing>,
    volume: Option<commands::Volume>,
    table: Option<commands::Table>,
    /// Histogram and plot.
    graphs: [Option<graphs::Graph>; 2],
    /// How large their pictures are.
    graph_size: Vec2,
    /// Where the pointer is in the plot.
    marked: Option<(ImageKey, Point)>,
    /// To be saved for Horos while a name for the file is chosen.
    for_horos: Option<horos_file::Order>,
    /// Layers and files that are being made, read or written.
    jobs: usize,
    rows: list::Rows,
    jump: Option<(SeriesId, Place)>,
    /// Of RT Structure Sets. They are no ROIs of the document.
    contours: contours::State,

    // What is set by hand about the images.
    book: Arc<Book>,
    /// The state of the book that is on the screen.
    book_seen: u64,
    /// Their pixels or headers are others now.
    to_reload: Vec<viewer_types::FrameRef>,
    calibrate: Option<calibrate::Panel>,
    size_steps: Vec<calibrate::Step<Option<Arc<by_hand::Calibration>>>>,
    set_pixels: Option<pixels::Panel>,
    value_steps: Vec<calibrate::Step<by_hand::Values>>,
    pending: Option<pixels::Waiting>,
    least: HashMap<SeriesId, pixels::Least>,
    /// `None` while they are looked for.
    phases: HashMap<SeriesId, Option<time::Known>>,
    /// The places that changes of values are about, with their size in bytes.
    regions: Vec<(std::sync::Weak<viewer_engine::Region>, u64)>,
    /// How many bytes these may have.
    value_bytes: u64,
    saving_series: derived::Saving,
}

impl Rois {
    pub fn open(view: ViewId, study: StudyId, services: Services) -> Self {
        let library = services.library.clone();
        let book = Book::open(library.root());
        let store = Store { library, study };
        let worker = Worker::start(view, store.clone(), &services.tasks.bus);
        let reading = match &worker {
            Ok(worker) => {
                worker.ask(Job::Load);
                worker.ask(Job::Order);
                Reading::Runs
            }
            Err(_) => Reading::Failed("the system gave no thread".into()),
        };
        Self {
            view,
            bus: services.tasks.bus.clone(),
            active: 0,
            document: Document::new(Limits::default()),
            editor: Editor::default(),
            tool: None,
            pointed: None,
            loose: None,
            images: Images::default(),
            store,
            worker: worker.ok(),
            epoch: 0,
            reading,
            loaded: false,
            waiting: None,
            files: HashSet::new(),
            locked: false,
            uids: HashMap::new(),
            measured: HashMap::new(),
            unreadable: HashMap::new(),
            texts: HashMap::new(),
            unit: crate::length::unit(),
            counted: None,
            slabs: slab::Texts::default(),
            fused: fused::Texts::default(),
            saved: Content::default(),
            seen: None,
            unsaved: false,
            must_save: false,
            changed: Instant::now(),
            saving: None,
            saves: 0,
            save_problem: None,
            not_before: None,
            leaving: None,
            conflict: None,
            left_out: 0,
            left_out_accepted: false,
            notes: Vec::new(),
            news: false,
            grab: None,
            message: None,
            labels: Vec::new(),
            on_screen: Vec::new(),
            moved_labels: HashMap::new(),
            plain: false,
            faded: false,
            drawings: paint::Drawings::default(),
            lens: paint::Drawings::default(),
            layers: layer::Textures::default(),
            sheets: HashMap::new(),
            sheets_now: HashMap::new(),
            places: places::Places::default(),
            crowded: Vec::new(),
            crowded_before: Vec::new(),
            previews: HashMap::new(),
            form: panel::Form::default(),
            undo_asked: None,
            order: None,
            ordered: 0,
            clipboard: None,
            range: None,
            growing: None,
            volume: None,
            table: None,
            graphs: [None, None],
            graph_size: graphs::USUAL,
            marked: None,
            said_at: None,
            offered: None,
            for_horos: None,
            jobs: 0,
            rows: list::Rows::default(),
            jump: None,
            contours: contours::State::default(),
            book_seen: book.revision(),
            book,
            to_reload: Vec::new(),
            calibrate: None,
            size_steps: Vec::new(),
            set_pixels: None,
            value_steps: Vec::new(),
            pending: None,
            least: HashMap::new(),
            phases: HashMap::new(),
            regions: Vec::new(),
            value_bytes: pixels::MOST_BYTES,
            saving_series: derived::Saving::default(),
        }
    }

    // State

    pub fn tool(&self) -> Option<Tool> {
        self.tool
    }

    /// Nothing is on its way that would change what is on the screen, but for
    /// [`Self::counts_pixels`].
    pub fn answered(&self) -> bool {
        !matches!(self.reading, Reading::Runs)
            && self.waiting.is_none()
            && self.pending.is_none()
            && self.phases.values().all(Option::is_some)
            && !self.graphs_wait()
            && self.jobs == 0
            && !self.contours.runs()
            && self.to_reload.is_empty()
            && !self.calibrate.as_ref().is_some_and(|p| p.press)
            && !self
                .set_pixels
                .as_ref()
                .is_some_and(|p| p.press || p.waits())
            && self.ordered > 0
            && !self.places.is_open()
            && self.crowded == self.crowded_before
    }

    /// Beside an ROI it is said that its values are still to come.
    pub fn counts_pixels(&self) -> bool {
        self.labels.iter().any(Label::is_waiting)
    }

    /// The images that have ROIs now, saved or not. `None` until they have been read.
    pub fn drawn_on(&self) -> Option<HashSet<(ImageId, u32)>> {
        let place = |key| self.images.place(key);
        let some = |key: &ImageKey| self.document.rois(*key).next().is_some();
        let places = self.document.images().filter(some).filter_map(place);
        let places = places.map(|p| (p.image, p.source.frame));
        self.loaded.then(|| places.collect())
    }

    /// Something is not in the library yet.
    pub fn is_unsaved(&self) -> bool {
        let mine = self.conflict.as_ref().is_some_and(|c| c.mine.is_some());
        self.unsaved || self.must_save || self.saving.is_some() || self.form.is_open() || mine
    }

    /// The end of the program waits.
    pub fn is_leaving(&self) -> bool {
        self.leaving.is_some()
    }

    /// Only the user can go on.
    pub fn asks(&self) -> bool {
        let blocked = self.save_problem.is_some() || self.conflict.is_some() || self.misses();
        self.leaving.is_some() && self.saving.is_none() && blocked
    }

    /// The new version would lose something that nobody has agreed to.
    fn misses(&self) -> bool {
        self.left_out > 0 && !self.left_out_accepted && (self.unsaved || self.must_save)
    }

    /// Where a point of the first image of a tile is on the screen, for tests and
    /// the flow.
    pub fn to_screen(&self, tile: usize, at: Point) -> Option<egui::Pos2> {
        let on = self.on_screen.iter().find(|c| c.0 == tile)?;
        Some(on.1.to_screen(at))
    }

    /// The ROIs of the first image of a tile, the lowest first, for tests and `--flow`.
    pub fn on_image(&self, tile: usize) -> Vec<Arc<Roi>> {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let rois = on.into_iter().flat_map(|c| self.document.rois(c.1.key));
        rois.map(|(_, roi)| Arc::clone(roi)).collect()
    }

    /// The values on the screen.
    pub fn labels(&self) -> &[Label] {
        &self.labels
    }

    /// Of the first image of a tile.
    pub fn image_rect(&self, tile: usize) -> Option<Rect> {
        Some(self.on_screen.iter().find(|c| c.0 == tile)?.1.rect)
    }

    /// Whether its first image can be drawn on.
    pub fn is_described(&self, tile: usize) -> bool {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        self.can_edit() && on.is_some_and(|c| self.images.facts(c.1.key).is_some())
    }

    /// Why the ROIs cannot be changed now.
    fn refusal(&self) -> Option<String> {
        if self.locked {
            return Some("The study is locked. Its ROIs can be seen, not changed.".into());
        }
        if self.leaving == Some(Leaving::Program) {
            return Some("The program is closing.".into());
        }
        if self.conflict.is_some() {
            return Some("Choose a version of the ROIs first.".into());
        }
        match &self.reading {
            Reading::Runs => Some("The ROIs are being read.".into()),
            Reading::Failed(why) => Some(format!("The ROIs could not be read: {why}")),
            Reading::Done => None,
        }
    }

    fn can_edit(&self) -> bool {
        self.refusal().is_none()
    }

    // Commands

    pub fn set_tool(&mut self, tool: Option<Tool>) {
        self.finish_form();
        self.tool = tool;
        self.editor.set_tool(tool.unwrap_or_default());
        self.grab = None;
        if tool.is_none() {
            // Without a tool, nothing can be done with what is selected.
            self.editor.select([]);
        }
    }

    pub fn undo(&mut self, back: bool) {
        if !self.can_edit() {
            return;
        }
        self.finish_form();
        if back {
            self.editor.undo(&mut self.document);
        } else {
            self.editor.redo(&mut self.document);
        }
    }

    pub fn set_locked(&mut self, locked: bool) {
        if locked && !self.locked {
            // Gives up what is being drawn. What was drawn before stays on the screen.
            self.finish_form();
            self.editor.set_tool(self.editor.tool());
            self.grab = None;
            if self.is_unsaved() {
                self.save_problem = Some(SaveFailure::Locked.to_string());
            }
        }
        if !locked && self.locked {
            self.save_problem = None;
            self.not_before = None;
        }
        self.locked = locked;
    }

    /// The study was read again, so files and pixels may be others.
    pub fn look_again(&mut self) {
        self.images.forget_facts();
        self.forget_values();
        self.ask(Job::Look);
        self.ask(Job::Order);
    }

    /// After an answer to a job of before, nobody asks for it any more.
    fn forget_values(&mut self) {
        self.epoch += 1;
        self.measured.clear();
        self.unreadable.clear();
        self.texts.clear();
        self.slabs.clear();
        self.fused.clear();
        self.rows = list::Rows::default();
        self.forget_volume();
        if let Some(worker) = &self.worker {
            lock(&worker.shared.wanted).clear();
        }
    }

    fn read_again(&mut self) {
        self.reading = Reading::Runs;
        self.ask(Job::Load);
    }

    fn ask(&mut self, job: Job) {
        if let Some(worker) = &self.worker {
            let counts = matches!(job, Job::Open(..) | Job::Layer(..) | Job::HorosFile(..));
            self.jobs += usize::from(counts);
            worker.ask(job);
        }
    }

    // Results

    pub fn receive(&mut self, answer: Answer) {
        match answer {
            Answer::Loaded(Ok(loaded)) => self.take_over_when_idle(loaded),
            // Those on the screen stay, as nothing is known of others.
            Answer::Loaded(Err(_)) if self.loaded => {}
            Answer::Loaded(Err(why)) => self.reading = Reading::Failed(why),
            Answer::Files(Ok(files)) => {
                if !files.is_subset(&self.files) {
                    self.ask(Job::Load);
                }
            }
            // The next look may tell.
            Answer::Files(Err(_)) => {}
            Answer::Facts(epoch, key, facts) if epoch == self.images.epoch => {
                let known = match facts {
                    Ok(facts) => Known::Yes(facts),
                    Err(why) => Known::No(why),
                };
                self.images.learn(key, known);
            }
            Answer::Stats(epoch, id, roi, measured) if epoch == self.epoch => match measured {
                Some(measured) => {
                    self.measured.insert(id, measured);
                }
                None => {
                    self.unreadable.insert(id, roi);
                }
            },
            Answer::Facts(..) | Answer::Stats(..) => {}
            Answer::Saved(result) => self.save_ended(result),
            Answer::Order(order) => {
                self.ordered += 1;
                if let Ok(order) = order {
                    self.order = Some(order);
                    self.phases.clear();
                    self.find_contours();
                }
            }
            Answer::Contours(number, found) => self.contours_found(number, found),
            Answer::Least(series, value) => self.least_found(series, value),
            Answer::Phases(number, series, found) => self.phases_found(number, series, found),
            Answer::Picked(place, paths) => self.open_files_on(place, paths),
            Answer::Opened(opened) => {
                self.job_ended();
                self.files_opened(opened);
            }
            Answer::Graph(kind, found) => self.graph_made(kind, found),
            Answer::Layer(key, made) => {
                self.job_ended();
                self.layer_made(key, made);
            }
            Answer::HorosPath(path) => self.write_for_horos(path),
            Answer::HorosFile(result) => {
                self.job_ended();
                self.written_for_horos(result);
            }
            Answer::Grown(number, found) => self.grown(number, found),
            Answer::Volume(revision, result) => self.volume_ended(revision, result),
            Answer::TablePath(path) => self.write_table(path),
            Answer::Table(result) => self.table_ended(result),
        }
    }

    fn job_ended(&mut self) {
        self.jobs = self.jobs.saturating_sub(1);
    }

    /// Never while something is being drawn: it would vanish under the pointer.
    fn take_over_when_idle(&mut self, loaded: Box<Loaded>) {
        if self.saving.is_some() {
            // The version that is on its way may be missing in it.
            self.ask(Job::Look);
        } else if self.editor.is_active() || self.form.is_open() || self.grab.is_some() {
            self.waiting = Some(loaded);
        } else {
            self.take_over(*loaded);
        }
    }

    fn take_over(&mut self, mut loaded: Loaded) {
        self.reading = Reading::Done;
        self.files = std::mem::take(&mut loaded.files);
        let Some(worker) = &self.worker else {
            return;
        };
        let old = {
            let mut versions = lock(&worker.shared.versions);
            let ids = |v: &[Version]| -> HashSet<String> {
                v.iter().map(|v| v.sop_instance_uid.clone()).collect()
            };
            if self.loaded && ids(&versions.before) == ids(&loaded.before) {
                return;
            }
            std::mem::replace(&mut versions.before, loaded.before.clone())
        };
        loaded.take_facts(&mut self.images);
        let first = !std::mem::replace(&mut self.loaded, true);
        self.notes = std::mem::take(&mut loaded.notes);
        self.notes
            .extend(self.book.trouble.clone().filter(|_| first));
        self.left_out = loaded.left_out;
        self.left_out_accepted = false;
        let mut choices = std::mem::take(&mut loaded.choices);
        for choice in &mut choices {
            choice.rois.extend(loaded.rois.iter().cloned());
        }
        // What was drawn here since the last save, if somebody else saved meanwhile.
        let mut mine = None;
        if let Some(conflict) = self.conflict.take() {
            if let Some(versions) = conflict.mine {
                mine = conflict.choices.into_iter().next().map(|c| (c, versions));
            }
        } else if !first && self.has_changes() {
            let title = "As it was on the screen, not saved".into();
            let rois = self.found();
            mine = Some((Choice { title, rois }, old));
        }
        if let Some((choice, versions)) = mine {
            if choices.is_empty() {
                let rois = std::mem::take(&mut loaded.rois);
                let number = store::count(rois.len(), "ROI", "ROIs");
                let title = format!("As somebody else saved it, {number}");
                choices.push(Choice { title, rois });
            }
            choices.insert(0, choice);
            self.settle(choices, Some(versions));
        } else if choices.is_empty() {
            self.fill(loaded.rois);
        } else {
            self.settle(choices, None);
        }
    }

    fn settle(&mut self, choices: Vec<Choice>, mine: Option<Vec<Version>>) {
        self.conflict = Some(Conflict {
            choices,
            shown: Some(0),
            mine,
        });
        self.must_save = false;
        self.show_choice(Some(0));
    }

    /// Another set of ROIs, as it is in the library. There is no way back to the one before.
    fn fill(&mut self, rois: Vec<Found>) {
        self.document = Document::new(Limits::default());
        self.editor.select([]);
        self.grab = None;
        self.form.close();
        self.forget_values();
        self.uids.clear();
        self.moved_labels.clear();
        self.drawings.clear();
        self.layers.clear();
        self.sheets.clear();
        self.sheets_now.clear();
        let mut taken = HashSet::new();
        for found in rois {
            let key = self.images.key(&found.place);
            // The same one twice, when several versions are shown together.
            let uid = found.uid.filter(|uid| taken.insert(uid.clone()));
            for id in self.document.load(key, [found.roi]) {
                self.uids.extend(uid.clone().map(|uid| (id, uid)));
            }
        }
        self.saved = Content::of(&self.document);
        self.seen = Some(self.document.revision());
        self.unsaved = false;
    }

    fn found(&self) -> Vec<Found> {
        let on = |key| {
            let place = self.images.place(key).cloned();
            let rois = self.document.rois(key);
            rois.filter_map(move |(id, roi)| {
                Some(Found {
                    place: place.clone()?,
                    roi: Roi::clone(roi),
                    uid: self.uids.get(&id).cloned(),
                })
            })
        };
        self.document.images().flat_map(on).collect()
    }

    /// One of the versions in conflict, or the ROIs of all.
    fn show_choice(&mut self, which: Option<usize>) {
        let Some(conflict) = &mut self.conflict else {
            return;
        };
        conflict.shown = which;
        let rois = match which {
            Some(i) => conflict.choices.get(i).map(|c| c.rois.clone()),
            None => {
                let mut all: Vec<Found> = Vec::new();
                // Few have the same number, so few are compared.
                let mut by: HashMap<u64, Vec<usize>> = HashMap::new();
                for found in conflict.choices.iter().flat_map(|c| &c.rois) {
                    let same = |f: &Found| f.place == found.place && f.roi == found.roi;
                    let alike = by.entry(paper::mark(&found.roi)).or_default();
                    if !alike.iter().any(|i| same(&all[*i])) {
                        alike.push(all.len());
                        all.push(found.clone());
                    }
                }
                Some(all)
            }
        };
        self.fill(rois.unwrap_or_default());
    }

    /// The version on the screen counts from now on, and follows all of them.
    fn choose(&mut self) {
        if self.conflict.take().is_some() {
            self.must_save = true;
            self.changed = Instant::now();
        }
    }

    // Saving

    fn has_changes(&self) -> bool {
        self.must_save || Content::of(&self.document) != self.saved
    }

    /// Notes a change of the document since the last time.
    fn look_for_changes(&mut self) {
        let revision = self.document.revision();
        if self.seen == Some(revision) {
            return;
        }
        self.seen = Some(revision);
        self.changed = Instant::now();
        self.unsaved = Content::of(&self.document) != self.saved;
        let document = &self.document;
        self.measured.retain(|id, m| same_roi(document, *id, &m.of));
        self.unreadable.retain(|id, of| same_roi(document, *id, of));
        self.texts.retain(|id, t| same_roi(document, *id, &t.0));
        if let Some(worker) = &self.worker {
            let mut wanted = lock(&worker.shared.wanted);
            wanted.retain(|id, of| same_roi(document, *id, &of.0));
        }
    }

    fn snapshot(&self, known: bool) -> Snapshot {
        let on = |key| {
            let rois = self.document.rois(key).map(|(id, roi)| {
                let stats = self.stats_of(id, roi).and_then(|r| r.as_ref().ok());
                RoiSnapshot {
                    id,
                    roi: Arc::clone(roi),
                    uid: self.uids.get(&id).cloned(),
                    stats: stats.copied(),
                }
            });
            Some(ImageSnapshot {
                key,
                place: self.images.place(key)?.clone(),
                facts: self.images.facts(key).cloned(),
                rois: rois.collect(),
            })
        };
        Snapshot {
            images: self.document.images().filter_map(on).collect(),
            any: self.images.place(ImageKey(0)).cloned(),
            before: Vec::new(),
            known: known.then(|| self.files.clone()),
        }
    }

    fn stats_of(
        &self,
        id: RoiId,
        roi: &Arc<Roi>,
    ) -> Option<&Result<viewer_roi::Stats, viewer_roi::StatsError>> {
        let measured = self.measured.get(&id)?;
        Arc::ptr_eq(&measured.of, roi).then_some(&measured.result)
    }

    fn begin_save(&mut self) {
        let nothing = !(self.unsaved || self.must_save);
        let blocked = self.conflict.is_some() || self.waiting.is_some() || self.misses();
        if self.saving.is_some() || nothing || blocked {
            return;
        }
        if self.locked {
            self.save_problem = Some(SaveFailure::Locked.to_string());
            return;
        }
        self.save_problem = None;
        self.saving = Some(Content::of(&self.document));
        self.saves += 1;
        self.ask(Job::Save(self.saves, self.snapshot(true)));
    }

    fn save_ended(&mut self, result: Result<Box<store::Saved>, SaveFailure>) {
        let Some(content) = self.saving.take() else {
            return;
        };
        match result {
            Ok(saved) => {
                self.saved = content;
                self.must_save = false;
                self.save_problem = None;
                self.not_before = None;
                self.left_out = 0;
                self.news = true;
                self.files.extend(saved.files);
                self.uids.extend(saved.uids);
                self.unsaved = Content::of(&self.document) != self.saved;
                if saved.clipped > 0 {
                    let what = store::count(saved.clipped, "ROI lies", "ROIs lie");
                    let text = "partly outside the image. Here nothing of it is lost, but other \
                                programs show the part inside.";
                    let text = format!("{what} {text}");
                    if !self.notes.contains(&text) {
                        self.notes.push(text);
                    }
                }
            }
            // The answer is a question to the user, or their version if nothing was changed.
            Err(SaveFailure::Outdated) => self.ask(Job::Load),
            Err(why) => {
                self.save_problem = Some(why.to_string());
                self.not_before = Some(Instant::now() + AGAIN);
            }
        }
    }

    /// Before each frame, also while the study is behind another tab. Returns what can be
    /// left now.
    pub fn logic(&mut self, ctx: &egui::Context, services: Services) -> Option<Leaving> {
        if self.waiting.is_some()
            && let Some(loaded) = self.waiting.take()
        {
            self.take_over_when_idle(loaded);
        }
        if std::mem::take(&mut self.news) {
            services.ask(Request::LibraryChanged);
        }
        self.look_at_book(services);
        self.look_for_changes();
        self.continue_commands();
        if let Some(leaving) = self.leaving {
            if !self.is_unsaved() {
                self.leaving = None;
                return Some(leaving);
            }
            if self.save_problem.is_none() {
                self.begin_save();
            }
            return None;
        }
        let quiet = !self.editor.is_active() && !self.form.is_open();
        if (self.unsaved || self.must_save) && self.saving.is_none() && quiet && !self.locked {
            let due = self.changed + PAUSE;
            let due = self.not_before.map_or(due, |n| due.max(n));
            let left = due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.begin_save();
            } else {
                ctx.request_repaint_after_for(left, egui::ViewportId::ROOT);
            }
        }
        None
    }

    /// Pixel sizes or values were set by hand, here or in another view.
    fn look_at_book(&mut self, services: Services) {
        let revision = self.book.revision();
        if std::mem::replace(&mut self.book_seen, revision) != revision {
            self.images.forget_facts();
            self.forget_values();
            self.end_growing();
        }
        if !self.to_reload.is_empty() {
            services.loader.reload(&self.to_reload);
            self.to_reload.clear();
        }
    }

    /// Whether the tab or the program can be closed at once. Otherwise the ROIs are being
    /// saved, and [`Self::logic`] or a question to the user follows.
    pub fn leave(&mut self, leaving: Leaving) -> bool {
        self.editor.set_tool(self.editor.tool());
        self.grab = None;
        self.finish_form();
        self.look_for_changes();
        if !self.is_unsaved() {
            return true;
        }
        self.leaving = Some(leaving);
        self.save_problem = None;
        self.begin_save();
        false
    }

    /// Closes without the last changes, as the user wants.
    fn give_up(&mut self) {
        self.saved = Content::of(&self.document);
        self.seen = Some(self.document.revision());
        self.unsaved = false;
        self.must_save = false;
        self.conflict = None;
        self.save_problem = None;
    }

    /// Waits until the last state is saved. For the end of the program, when nobody can be
    /// asked any more: whatever is in doubt becomes a version of its own.
    fn save_and_wait(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        let shared = Arc::clone(&worker.shared);
        // Waits for a save that runs.
        let mut versions = lock(&shared.versions);
        shared.ended.store(true, Ordering::Release);
        if self.locked {
            return;
        }
        let in_time = versions.last.take().filter(|l| l.0 == self.saves);
        if let (Some(content), Some((_, saved))) = (self.saving.take(), in_time) {
            self.saved = content;
            self.must_save = false;
            self.uids.extend(saved.uids);
        }
        if let Some(conflict) = &self.conflict {
            let Some(before) = conflict.mine.clone() else {
                return;
            };
            // Both stay, and the question comes again.
            self.show_choice(Some(0));
            versions.before = before;
        } else if !self.has_changes() {
            return;
        }
        let _ = worker::save(&self.store, self.snapshot(false), &mut versions);
    }

    // What is asked for because of what is on the screen

    /// Gives the canvases their keys, and asks for what is not known of them.
    pub fn prepare(&mut self, canvases: &mut [Canvas]) {
        for canvas in canvases {
            canvas.key = self.images.key(&canvas.place);
            let has_rois = self.document.rois(canvas.key).next().is_some();
            if self.images.known(canvas.key).is_none() && (self.tool.is_some() || has_rois) {
                self.images.learn(canvas.key, Known::Asked);
                self.ask(Job::Facts(
                    self.images.epoch,
                    canvas.key,
                    canvas.place.clone(),
                ));
            }
        }
    }

    /// Whether everything is known that can be known of the pixels under this outline. Asks
    /// for it otherwise.
    fn count_pixels(
        &mut self,
        id: RoiId,
        roi: &Arc<Roi>,
        place: &Place,
        frame: Option<&Arc<LoadedFrame>>,
        histogram: bool,
    ) -> bool {
        let same = |of: &Arc<Roi>| Arc::ptr_eq(of, roi);
        let enough = |m: &Measured| same(&m.of) && (!histogram || m.histogram.is_some());
        if !values::shows_pixels(&roi.shape)
            || self.measured.get(&id).is_some_and(enough)
            || self.unreadable.get(&id).is_some_and(same)
        {
            return true;
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        let mut wanted = lock(&worker.shared.wanted);
        let asked = |w: &(Arc<Roi>, bool)| same(&w.0) && (w.1 || !histogram);
        if !wanted.get(&id).is_some_and(asked) {
            wanted.insert(id, (Arc::clone(roi), histogram));
            drop(wanted);
            self.ask(Job::Stats {
                epoch: self.epoch,
                id,
                roi: Arc::clone(roi),
                place: place.clone(),
                // The one on the screen may still have the values of before a change.
                frame: frame.filter(|_| self.book_seen == 0).map(Arc::clone),
                histogram,
            });
        }
        false
    }

    /// The text beside an ROI of the document. Never that of another outline.
    fn text_of(&mut self, id: RoiId, roi: &Arc<Roi>, facts: &Facts, on: &Canvas) -> Vec<String> {
        if let Some(lines) = self.slabs.lines(id, roi, facts, &on.frame) {
            return lines;
        }
        let mut lines = self.own_text_of(id, roi, facts, on);
        if let Some(over) = &on.fused {
            lines.extend(self.fused.lines(id, roi, over));
        }
        lines
    }

    /// Of the image alone, without what lies over it.
    fn own_text_of(
        &mut self,
        id: RoiId,
        roi: &Arc<Roi>,
        facts: &Facts,
        on: &Canvas,
    ) -> Vec<String> {
        if let Some((of, lines)) = self.texts.get(&id)
            && Arc::ptr_eq(of, roi)
        {
            return lines.clone();
        }
        let complete = self.count_pixels(id, roi, &on.place, Some(&on.frame), false);
        let pixels = match self.stats_of(id, roi) {
            Some(result) => Pixels::Known(result),
            None if complete => Pixels::Unreadable,
            None => Pixels::Coming,
        };
        let lines = values::lines(roi, facts, pixels);
        if complete {
            self.texts.insert(id, (Arc::clone(roi), lines.clone()));
        }
        lines
    }

    fn say(&mut self, text: impl Into<String>, at: egui::Pos2, now: f64) {
        self.message = Some(input::Said {
            text: text.into(),
            at,
            until: now + 3.0,
        });
    }

    fn refuse(&mut self, why: Refusal, at: egui::Pos2, now: f64) {
        self.say(why.to_string(), at, now);
    }
}

fn same_roi(document: &Document, id: RoiId, roi: &Arc<Roi>) -> bool {
    document.get(id).is_some_and(|now| Arc::ptr_eq(now, roi))
}

impl Label {
    pub fn is_waiting(&self) -> bool {
        self.lines.iter().any(|l| l.ends_with('\u{2026}'))
    }
}

impl Drop for Rois {
    /// However the study is closed: what was drawn is saved. Most often there is nothing left
    /// to do here.
    fn drop(&mut self) {
        let save = std::panic::AssertUnwindSafe(|| {
            self.finish_form();
            self.save_and_wait();
        });
        let _ = std::panic::catch_unwind(save);
    }
}
