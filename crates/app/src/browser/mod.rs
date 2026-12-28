//! The study list: albums, search, table, the series of the selected study, and what can be
//! done with studies.

mod album_file;
mod albums;
mod autoclean;
mod card;
mod changes;
#[cfg(test)]
mod data_tests;
mod dates;
mod decide;
mod delete;
pub mod dialog;
pub mod filter;
mod fit;
pub mod formats;
mod history;
mod icons;
mod importing;
mod in_place;
pub mod incoming;
mod jump;
mod list_file;
mod lower;
mod menus;
mod merge;
mod names;
mod opening;
mod outline;
mod pack;
mod page;
mod papers;
mod patients;
#[cfg(test)]
mod patients_tests;
mod persons;
mod raw;
mod selection;
mod settings;
mod side;
pub mod split;
mod table;
#[cfg(test)]
pub(crate) mod tests;
mod thumbnails;
mod tool_icons;
mod tools;
mod url;
pub mod words;
mod work;

pub use card::{Card, series_thumbnail};
#[cfg(test)]
pub use dates::WRITTEN;
// The words of Windows are only read there.
#[cfg(any(windows, test))]
pub use dates::full_year;
pub use dates::{
    clear as clear_date, example as date_example, in_field as date_in_field, label as date_label,
    read as read_date,
};
pub use fit::RowSize;
pub use importing::{Importing, Report, Wish};
pub use papers::Papers;
#[cfg(test)]
pub use papers::copy_to;
pub use patients::View;
pub use settings::{COMMENT_FIELDS, Clean, Comments, Settings, Shown};
pub use side::{Activity, Source};
pub use table::{Column, more_columns};
pub use thumbnails::Thumbnails;
pub use tools::TOOLBAR;
pub use words::{
    count, series as series_title, size, status as study_status, study as study_name, time,
};

use crate::hero::Heroes;
use crate::pacs::on_demand::Distant;
use crate::tasks::{Bus, Message, Services};
use crate::viewer::marked::Marked;
use crate::viewer::{self, Gfx};
use crate::{look, theme};
use delete::Deleting;
use dialog::Dialog;
use eframe::egui::{self, Rect, Shape, Ui};
use filter::FilterForm;
use lower::Large;
use outline::Outline;
use selection::Selection;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use table::{Reach, Reveal};
use viewer_library::{
    AlbumId, FrameEntry, PatientDifference, SeriesId, SeriesRow, StudyFilter, StudyId, StudyPage,
    StudyQuery, StudyRow, StudySort,
};
use work::{Changes, Done, Job, Overview};

/// Studies fetched at a time.
pub const PAGE: u32 = 100;
/// Pages kept while scrolling through a long list.
const KEEP_PAGES: usize = 20;
/// Among so many is the one that is offered for comparing.
const EARLIER: usize = 20;
/// Messages shown at the same time.
const NOTES: usize = 4;

/// What the user asked for. The application carries it out.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    PickFolder,
    PickFiles,
    /// The interactive tour.
    Tour,
    /// Brings all windows and tabs with studies to the front.
    ShowViewers,
    /// A folder of [`incoming`].
    Import(PathBuf),
    CancelImport,
    /// Opens another database, or shows the list of them.
    Databases(Option<PathBuf>),
    Settings,
    /// Shows the menu bar, or hides it.
    ShowMenu,
    Open {
        study: StudyId,
        series: Option<SeriesId>,
    },
    /// The key images, or those with ROIs, of these studies or of one series.
    OpenMarked(Marked, Vec<StudyId>, Option<SeriesId>),
    /// The first one, and beside it the earlier one of the same patient.
    Compare(StudyId, StudyId),
    /// Closes tabs and windows that show these studies. They are gone in the next frame, see
    /// [`BrowserContext::open_studies`].
    CloseStudies(Vec<StudyId>),
    /// The files or data of a study are others now. A view that shows it reads it again.
    StudyChanged(StudyId),
    StudiesChanged(Vec<StudyId>),
    SaveSettings,
}

/// Results of work on other threads.
pub enum Answer {
    /// One page of the study list.
    Page {
        generation: u64,
        page: u32,
        result: Result<StudyPage, String>,
        /// Milliseconds that the library took.
        took: f64,
    },
    /// Albums, modalities, and files that need a decision. None when nothing has changed.
    Overview(Result<Option<Arc<Overview>>, String>),
    /// Series of the study selected in the list, and what else belongs to it.
    Preview(StudyId, Result<Vec<SeriesRow>, String>, Papers),
    /// The selected study and all others of its patient.
    History(Vec<StudyRow>),
    /// The study, and an earlier one that can be compared with it.
    Earlier(StudyId, Option<StudyId>),
    /// What the visible rows of the patients need.
    Faces(Vec<(StudyId, patients::Face)>),
    /// Series of a study that is open in the list.
    Series(StudyId, Result<Vec<SeriesRow>, String>),
    /// The images of the series that is shown in large.
    Images(SeriesId, Result<Vec<FrameEntry>, String>),
    /// Images of all studies in the list.
    Count {
        generation: u64,
        images: Option<u64>,
    },
    /// The end of a job, see [`work`].
    Done(Box<Done>),
}

/// What the study list needs from the application to draw itself.
pub struct BrowserContext<'a> {
    pub services: Services<'a>,
    pub thumbnails: &'a mut Thumbnails,
    pub heroes: &'a mut Heroes,
    /// Nothing else needs the computer: no import, and no window with images.
    pub quiet: bool,
    pub settings: &'a mut Settings,
    /// For the large picture, which looks as in the viewer.
    pub viewer: &'a viewer::Settings,
    pub gfx: Option<&'a Arc<Gfx>>,
    pub library_name: String,
    /// The other ones that the user has.
    pub databases: Vec<crate::databases::Known>,
    /// Where studies can come from and go to.
    pub sources: Vec<Source>,
    pub activity: Vec<Activity>,
    /// Studies of the selected patient on other nodes, and what is to be said about them.
    pub distant: (Vec<Distant>, Option<(String, bool)>),
    /// Which studies have reports.
    pub reports: &'a mut crate::report::States,
    pub importing: Option<&'a Importing>,
    /// Studies with a tab or window.
    pub open_studies: Vec<StudyId>,
    /// Something was merged or taken apart, and it is not known yet which studies the open ones
    /// belong to now.
    pub merges_asked: bool,
    /// The list has the keys of the main window.
    pub keys: bool,
    /// For the application.
    pub requests: Vec<Request>,
}

/// Why the list is read again, which decides what stays selected.
#[derive(Clone, Copy, PartialEq)]
enum Again {
    /// The library has changed.
    Data,
    Order,
    Filter,
}

/// Shown until the user closes it.
struct Note {
    text: String,
    error: bool,
}

pub struct Browser {
    /// See [`Settings::sounds_alike`].
    sounds: bool,
    query: StudyQuery,
    /// The fields behind the filter of `query`. An unfinished date is only here.
    form: FilterForm,
    show_filters: bool,
    focus_search: bool,
    /// Counts changes of the query, so that late answers to old ones are recognised.
    /// How often the library was said to have changed.
    library_changes: u64,
    generation: u64,
    latest: Arc<AtomicU64>,
    /// Which query the pages answer. They stay visible until the first new one arrives.
    shown: u64,
    again: Again,
    total: Option<u32>,
    pages: HashMap<u32, Vec<StudyRow>>,
    requested: Vec<u32>,
    /// Images in all studies of the list, and which query was counted.
    images: Option<u64>,
    counted: u64,
    outline: Outline,
    /// Studies that were visible last.
    visible: (u32, u32),
    /// Milliseconds of the latest page query.
    query_ms: f64,
    overview: Arc<Overview>,
    overview_due: bool,
    /// It is being read. One at a time, so that an answer always belongs to the last question.
    overview_waits: bool,
    selection: Selection,
    /// The columns as they were drawn.
    columns: Vec<settings::Shown>,
    /// The new places of selected studies are not known yet, or not whether they are there.
    locating: bool,
    /// What is selected is to be opened as soon as that is known.
    opens: bool,
    go_to: Option<(u32, Reach)>,
    preview: Option<(StudyId, Result<Vec<SeriesRow>, String>)>,
    papers: Option<(StudyId, Papers)>,
    preview_due: bool,
    preview_waits: bool,
    /// Of the study whose series are shown.
    series_selected: BTreeSet<SeriesId>,
    /// The line of a series is selected, and not that of its study.
    on_series: Option<SeriesId>,
    /// The series that was clicked last, for the large picture.
    looked: Option<SeriesId>,
    large: Option<Large>,
    /// The image it shows, for when it is read again.
    large_place: Option<(SeriesId, usize)>,
    large_starts: bool,
    playing: bool,
    /// The large picture has to stop with the next frame.
    large_stops: bool,
    /// See [`Settings::hide_names`].
    names_hidden: bool,
    /// The large picture was drawn in this frame, and in the one before.
    seen: (bool, bool),
    /// All studies of the patient that is selected.
    history: Vec<StudyRow>,
    /// To be selected as soon as its place is known.
    finding: Option<StudyId>,
    asked_place: bool,
    error: Option<String>,
    scroll_to: Option<Reveal>,
    /// How far the rows were scrolled down when they were last drawn, in points.
    offset: f32,
    dialog: Option<Dialog>,
    deleting: Option<Deleting>,
    /// Files are being compressed or decompressed.
    packing: Option<pack::Packing>,
    incoming: Option<incoming::Incoming>,
    /// For the open dialog.
    raw_picture: Option<Result<viewer_dicom_core::RawPreview, String>>,
    formats_picture: Option<Option<Result<viewer_dicom_core::RawPreview, String>>>,
    /// Files that are no DICOM files, until the open question is answered.
    formats_wait: Vec<PathBuf>,
    jobs: Vec<Job>,
    changes: Changes,
    running: usize,
    /// For recognising late answers to a dialog.
    ticket: u64,
    /// For the application, from work that ended without a frame.
    outbox: Vec<Request>,
    /// Small pictures may show files that are no longer in use.
    forget_pictures: bool,
    notes: Vec<Note>,
    open_actions: bool,
    view: View,
    faces: patients::Faces,
    /// Albums, sources and activity are in the place of the patients.
    drawer: bool,
    earlier: Option<(StudyId, StudyId)>,
    /// Of the large picture that is drawn.
    hero_caption: Option<String>,
    /// The page of a patient was drawn since the last frame.
    page_seen: bool,
    /// What lies on the ground of the table in this frame.
    covered: Vec<Rect>,
    /// Scrolls to the selected study as soon as its place is known.
    to_selection: bool,
    rows: RowSize,
    fit: fit::Fit,
    jump: jump::Jump,
    in_place: in_place::InPlace,
    /// That of all studies, and of the albums that have one of their own.
    order: (StudySort, bool),
    album_orders: Vec<settings::AlbumOrder>,
}

impl Browser {
    pub fn new() -> Self {
        Self {
            query: StudyQuery::default(),
            form: FilterForm::default(),
            show_filters: false,
            focus_search: false,
            generation: 1,
            library_changes: 0,
            latest: Arc::new(AtomicU64::new(1)),
            shown: 0,
            again: Again::Data,
            total: None,
            pages: HashMap::new(),
            requested: Vec::new(),
            images: None,
            counted: 0,
            outline: Outline::default(),
            visible: (0, 0),
            query_ms: 0.0,
            overview: Arc::default(),
            overview_due: true,
            overview_waits: false,
            selection: Selection::default(),
            columns: Vec::new(),
            locating: false,
            opens: false,
            go_to: None,
            preview: None,
            papers: None,
            preview_due: false,
            preview_waits: false,
            series_selected: BTreeSet::new(),
            on_series: None,
            looked: None,
            large: None,
            large_place: None,
            large_starts: false,
            playing: false,
            large_stops: false,
            names_hidden: false,
            seen: (false, false),
            history: Vec::new(),
            finding: None,
            asked_place: false,
            error: None,
            scroll_to: None,
            offset: 0.0,
            dialog: None,
            deleting: None,
            packing: None,
            incoming: None,
            raw_picture: None,
            formats_picture: None,
            formats_wait: Vec::new(),
            jobs: Vec::new(),
            changes: Changes::default(),
            running: 0,
            ticket: 0,
            outbox: Vec::new(),
            forget_pictures: false,
            notes: Vec::new(),
            open_actions: false,
            view: View::Table,
            faces: Default::default(),
            drawer: false,
            earlier: None,
            hero_caption: None,
            page_seen: false,
            covered: Vec::new(),
            to_selection: false,
            sounds: false,
            rows: RowSize::default(),
            fit: Default::default(),
            jump: Default::default(),
            in_place: Default::default(),
            order: (StudyQuery::default().sort, StudyQuery::default().descending),
            album_orders: Vec::new(),
        }
    }

    /// The order from the last time. Before the first query.
    pub fn use_settings(&mut self, settings: &Settings) {
        self.order = (settings.sort, settings.descending);
        self.album_orders = settings.album_orders.clone();
        (self.query.sort, self.query.descending) = self.order_of(self.query.album);
        self.view = settings.view;
        self.sounds = settings.sounds_alike;
        self.read_again(Again::Order);
    }

    /// Names that sound alike are found too from now on, or no longer.
    fn use_sounds(&mut self, sounds: bool) {
        if std::mem::replace(&mut self.sounds, sounds) != sounds && self.asks_for_name() {
            self.read_again(Again::Filter);
        }
    }

    fn asks_for_name(&self) -> bool {
        let f = &self.query.filter;
        !(f.text.trim().is_empty() && f.patient_name.trim().is_empty())
    }

    /// What the list is filtered by, with names that sound alike when the user wants them.
    pub(super) fn active_filter(&self) -> StudyFilter {
        let mut filter = self.query.filter.clone();
        filter.sounds_alike |= self.sounds && self.asks_for_name();
        // An album that is made of it says so as well.
        filter.all_texts = !filter.text.trim().is_empty();
        filter
    }

    // Commands, used by the widgets, the tests and `--flow`.

    pub fn search(&mut self, text: &str) {
        self.form.plain.text = text.to_owned();
        self.apply_filter();
    }

    #[cfg(test)]
    pub fn filter_modality(&mut self, modality: Option<String>) {
        self.form.plain.modalities = modality.into_iter().collect();
        self.apply_filter();
    }

    /// Takes over the fields. While one of them is wrong, the list stays as it is.
    fn apply_filter(&mut self) {
        if let Ok(filter) = self.form.read()
            && filter != self.query.filter
        {
            (self.query.filter, self.query.only) = (filter, None);
            self.read_again(Again::Filter);
        }
    }

    pub fn clear_filters(&mut self) {
        self.form = FilterForm::default();
        self.apply_filter();
        self.show_all_again();
    }

    /// These studies and no others, until the user takes that away or looks for something else.
    pub fn show_only(&mut self, studies: Vec<StudyId>) {
        self.show_album(None);
        self.clear_filters();
        self.query.only = Some(studies);
        self.read_again(Again::Filter);
    }

    #[cfg(test)]
    pub fn only(&self) -> Option<&[StudyId]> {
        self.query.only.as_deref()
    }

    pub(super) fn show_all_again(&mut self) {
        if self.query.only.take().is_some() {
            self.read_again(Again::Filter);
        }
    }

    /// The studies of an album, or all.
    pub fn show_album(&mut self, album: Option<AlbumId>) {
        if self.query.album != album || self.query.only.is_some() {
            (self.query.album, self.query.only) = (album, None);
            (self.query.sort, self.query.descending) = self.order_of(album);
            self.read_again(Again::Filter);
        }
    }

    /// The same column again turns the order around.
    pub fn sort(&mut self, by: StudySort) {
        self.query.descending = if self.query.sort == by {
            !self.query.descending
        } else {
            matches!(
                by,
                StudySort::StudyDate
                    | StudySort::DateAdded
                    | StudySort::DateOpened
                    | StudySort::ImageCount
            )
        };
        self.query.sort = by;
        self.keep_order();
        self.read_again(Again::Order);
    }

    /// The one that was used there last.
    fn order_of(&self, album: Option<AlbumId>) -> (StudySort, bool) {
        let mut own = self.album_orders.iter();
        let own = own.find(|o| Some(o.album) == album);
        own.map_or(self.order, |o| (o.sort, o.descending))
    }

    fn keep_order(&mut self) {
        let (sort, descending) = (self.query.sort, self.query.descending);
        let Some(album) = self.query.album else {
            self.order = (sort, descending);
            return;
        };
        self.album_orders.retain(|o| o.album != album);
        // Those of deleted albums go first.
        let albums = &self.overview.albums;
        self.album_orders
            .retain(|o| albums.iter().any(|a| a.id == o.album));
        self.album_orders.push(settings::AlbumOrder {
            album,
            sort,
            descending,
        });
    }

    fn save_order(&self, settings: &mut Settings) {
        (settings.sort, settings.descending) = self.order;
        settings.album_orders.clone_from(&self.album_orders);
    }

    pub fn sorted_by(&self, by: StudySort) -> bool {
        self.query.sort == by
    }

    /// Another number after every change of the library, for others that show its studies.
    pub fn library_changes(&self) -> u64 {
        self.library_changes
    }

    /// Reads the list again after a change of the library.
    pub fn refresh(&mut self) {
        self.library_changes += 1;
        // A change of the filter that is not answered yet stays the stronger reason.
        let pending = self.shown != self.generation && self.shown != 0;
        self.read_again(if pending { self.again } else { Again::Data });
        self.overview_due = true;
        self.faces.read_again();
    }

    fn read_again(&mut self, why: Again) {
        self.again = why;
        self.generation += 1;
        self.latest.store(self.generation, Ordering::Relaxed);
        self.requested.clear();
        self.go_to = None;
        if why != Again::Data {
            self.visible = (0, 0);
            self.scroll_to = Some(Reveal::Study(0));
        }
    }

    /// Selects this study only.
    pub fn select(&mut self, index: u32, study: StudyId) {
        self.leave_series();
        self.selection.one(index, study);
        self.show_series_of_focus();
    }

    /// Scrolls as far as needed to see this place in the list.
    pub fn reveal(&mut self, index: u32) {
        self.scroll_to = Some(Reveal::Study(index));
    }

    /// The line of a study is selected again.
    fn leave_series(&mut self) {
        if self.on_series.take().is_some() {
            self.series_selected.clear();
            self.looked = None;
        }
    }

    fn show_series_of_focus(&mut self) {
        let focus = self.selection.focus().map(|f| f.1);
        if self.preview.as_ref().map(|p| p.0) != focus {
            self.preview = None;
            self.preview_due = focus.is_some();
            self.preview_waits = false;
            self.series_selected.clear();
            self.looked = None;
            self.on_series = None;
        }
    }

    // State

    /// The answer to the current query has arrived.
    pub fn settled(&self) -> bool {
        self.shown == self.generation && self.total.is_some()
    }

    /// Whether an earlier study was found that this one can be compared with.
    #[cfg(test)]
    pub fn has_earlier(&self, study: StudyId) -> bool {
        let earlier = self.earlier.filter(|e| e.0 == study);
        earlier.is_some_and(|e| self.history.iter().any(|r| r.id == e.1))
    }

    /// What the list waits for, for a test that has waited too long.
    #[cfg(test)]
    pub fn waits_for(&self) -> String {
        format!(
            "list {} of {}, total {:?}, pages asked for {:?}, seen {:?}",
            self.shown, self.generation, self.total, self.requested, self.visible
        )
    }

    /// Nothing is being read or changed.
    /// Work that changes the library, or brings files into it, has not ended.
    pub fn is_changing(&self) -> bool {
        !self.jobs.is_empty()
            || self.deleting.is_some()
            || self.packing.is_some()
            || self.incoming.is_some()
            || !self.changes.is_empty()
    }

    /// Another database is opened: what can be stopped halfway stops.
    pub fn stop_for_good(&mut self) {
        self.dialog = None;
        self.formats_wait.clear();
        // These wait for windows that are closed, which only a drawn list notices.
        self.packing.take_if(|p| !p.has_begun());
        self.deleting.take_if(|d| !d.has_begun());
        if let Some(packing) = &self.packing {
            packing.stop();
        }
        if let Some(incoming) = &self.incoming {
            incoming.stop();
        }
    }

    pub fn idle(&self) -> bool {
        self.settled()
            && self.jobs.is_empty()
            && self.running == 0
            && self.deleting.is_none()
            && self.packing.is_none()
            && self.incoming.is_none()
            && !self.locating
            && !self.opens
            && !self.jump.waits()
            && self.go_to.is_none()
            && !self.preview_due
            && !self.preview_waits
            && !self.overview_due
            && !self.overview_waits
            && self.outline.is_settled()
            && self.finding.is_none()
            && self.counted == self.generation
            && self.images.is_some()
            && self.large_is_read()
            && self.faces_settled()
    }

    /// What is typed into the field for the search.
    pub fn searched(&self) -> &str {
        &self.form.plain.text
    }

    pub fn total(&self) -> Option<u32> {
        self.total
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The latest thing that went wrong and is still shown.
    pub fn trouble(&self) -> Option<&str> {
        let mut errors = self.notes.iter().rev().filter(|n| n.error);
        errors.next().map(|n| n.text.as_str())
    }

    /// The last message, for `--flow`.
    pub fn said(&self) -> Option<&str> {
        self.notes.last().map(|n| n.text.as_str())
    }

    pub fn album_named(&self, name: &str) -> Option<AlbumId> {
        let albums = &self.overview.albums;
        albums.iter().find(|a| a.name == name).map(|a| a.id)
    }

    pub fn close_notes(&mut self) {
        self.notes.clear();
    }

    pub fn set_filters_visible(&mut self, visible: bool) {
        self.show_filters = visible;
    }

    /// What is searched for, and how far the list is scrolled down, for `--flow`.
    pub fn position(&self) -> (&str, f32) {
        (&self.form.plain.text, self.offset)
    }

    pub fn query_ms(&self) -> f64 {
        self.query_ms
    }

    pub fn row(&self, index: u32) -> Option<&StudyRow> {
        self.pages
            .get(&(index / PAGE))?
            .get((index % PAGE) as usize)
    }

    pub fn preview(&self) -> Option<&[SeriesRow]> {
        self.preview.as_ref()?.1.as_deref().ok()
    }

    /// Empty while it is not certain that all of them are still in the list.
    pub fn selected(&self) -> Vec<StudyId> {
        if self.locating {
            Vec::new()
        } else {
            self.selection.ids()
        }
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        let text = text.into();
        self.notes.retain(|n| n.text != text);
        if self.notes.len() == NOTES {
            self.notes.remove(0);
        }
        self.notes.push(Note { text, error });
    }

    // Results

    pub fn receive(&mut self, answer: Answer) {
        match answer {
            Answer::Page {
                generation,
                page,
                result,
                took,
            } => {
                if generation == self.generation {
                    self.query_ms = took;
                    self.page_arrived(page, result);
                }
            }
            Answer::Overview(answer) => {
                self.overview_waits = false;
                match answer {
                    Ok(Some(overview)) => self.overview = overview,
                    Ok(None) => {}
                    Err(e) => self.say(format!("The albums cannot be read: {e}"), true),
                }
            }
            Answer::Preview(study, series, papers) => {
                if self.selection.focus().is_some_and(|(_, s)| s == study) {
                    if let Ok(series) = &series {
                        self.series_selected
                            .retain(|id| series.iter().any(|s| s.id == *id));
                        if self
                            .on_series
                            .is_some_and(|id| !self.series_selected.contains(&id))
                        {
                            self.on_series = self.series_selected.last().copied();
                        }
                    }
                    self.preview = Some((study, series));
                    self.papers = Some((study, papers));
                    self.preview_waits = false;
                }
            }
            Answer::History(rows) => self.history = rows,
            Answer::Earlier(study, other) => self.earlier = other.map(|o| (study, o)),
            Answer::Faces(faces) => self.faces.arrived(faces),
            Answer::Series(study, result) => {
                if let Err(e) = &result {
                    self.say(format!("The series cannot be read: {e}"), true);
                }
                self.outline.arrived(study, result.unwrap_or_default());
            }
            Answer::Images(series, entries) => self.images_arrived(series, entries),
            Answer::Count { generation, images } => {
                if generation == self.counted {
                    self.images = Some(images.unwrap_or(0));
                }
            }
            Answer::Done(done) => {
                self.running = self.running.saturating_sub(1);
                self.done(*done);
            }
        }
    }

    fn page_arrived(&mut self, page: u32, result: Result<StudyPage, String>) {
        match result {
            Ok(answer) => {
                let first = self.shown != self.generation;
                if first {
                    self.pages.clear();
                    self.shown = self.generation;
                }
                self.total = Some(answer.total);
                self.error = None;
                if self.pages.len() >= KEEP_PAGES
                    && let Some(far) = self.pages.keys().copied().max_by_key(|p| p.abs_diff(page))
                {
                    self.pages.remove(&far);
                    self.requested.retain(|p| *p != far);
                }
                self.pages.insert(page, answer.rows);
                if first {
                    self.follow_selection();
                }
            }
            // The album was deleted.
            Err(_) if self.query.album.is_some() => self.show_album(None),
            Err(e) => self.error = Some(e),
        }
    }

    /// Finds the selected studies in the new list.
    fn follow_selection(&mut self) {
        self.locating = false;
        self.preview_due = self.selection.focus().is_some();
        self.outline.read_again();
        let places = match self.again {
            Again::Data => self.loaded_places(),
            Again::Order | Again::Filter => self.places_with_history(),
        };
        let known = |id| places.contains_key(&id);
        let all = self.selection.all_in(known) && self.outline.all_in(known);
        let all = all || self.again == Again::Filter;
        self.outline.follow(!all, |id| places.get(&id).copied());
        if all {
            self.selection.follow(|id| places.get(&id).copied());
            self.show_series_of_focus();
        } else {
            self.locate();
        }
    }

    // Queries

    fn want_page(&mut self, page: u32, services: Services) {
        if self.requested.contains(&page) {
            return;
        }
        self.requested.push(page);
        let query = StudyQuery {
            offset: page * PAGE,
            limit: Some(PAGE),
            ..self.asked()
        };
        let (library, generation) = (services.library.clone(), self.generation);
        let latest = Arc::clone(&self.latest);
        services.tasks.query(move |bus: &Bus| {
            if latest.load(Ordering::Relaxed) != generation {
                return;
            }
            let started = Instant::now();
            let result = library.studies(&query).map_err(|e| e.to_string());
            bus.send(Message::Browser(Answer::Page {
                generation,
                page,
                result,
                took: started.elapsed().as_secs_f64() * 1e3,
            }));
        });
    }

    fn want_overview(&self, services: Services) {
        let (library, old) = (services.library.clone(), Arc::clone(&self.overview));
        services.tasks.query(move |bus: &Bus| {
            let new = Overview::read(&library).map_err(|e| e.to_string());
            let new = new.map(|new| (new != *old).then(|| Arc::new(new)));
            bus.send(Message::Browser(Answer::Overview(new)));
        });
    }

    /// On a thread of its own, because it looks at every study of the list.
    fn count_images(&mut self, services: Services) {
        if !self.settled() || self.counted == self.generation {
            return;
        }
        self.counted = self.generation;
        let (library, query) = (services.library.clone(), self.whole_query());
        let (generation, latest) = (self.generation, Arc::clone(&self.latest));
        let started = services.tasks.detached("count-images", move |bus| {
            // The user goes on typing.
            let images = (latest.load(Ordering::Relaxed) == generation)
                .then(|| library.count_frames(&query).ok());
            bus.send(Message::Browser(Answer::Count {
                generation,
                images: images.flatten(),
            }));
        });
        if started.is_err() {
            self.images = Some(0);
        }
    }

    /// Whether the page of a patient was drawn since this was asked last.
    pub fn page_was_seen(&mut self) -> bool {
        std::mem::take(&mut self.page_seen)
    }

    /// Asks for what is missing. Call once per frame, also while the list is hidden.
    pub fn update(&mut self, services: Services) {
        if self.shown != self.generation {
            let (first, last) = self.visible;
            for page in [first / PAGE, last / PAGE] {
                self.want_page(page, services);
            }
        }
        if std::mem::take(&mut self.preview_due)
            && let Some((_, study)) = self.selection.focus()
        {
            self.preview_waits = true;
            let library = services.library.clone();
            services.tasks.query(move |bus: &Bus| {
                let series = library.series(study).map_err(|e| e.to_string());
                let papers = Papers::read(&library, study).unwrap_or_default();
                bus.send(Message::Browser(Answer::Preview(study, series, papers)));
                // Without it there is no list beside the table, and nothing else is missing.
                let history = library.studies_of_patient(study).unwrap_or_default();
                bus.send(Message::Browser(Answer::History(history)));
                let earlier = library.study(study).ok().flatten().and_then(|this| {
                    let same = |r: &StudyRow| !PatientDifference::between(&this, r).any();
                    let rows = library.earlier_studies(study, EARLIER).ok()?;
                    rows.into_iter().find(same).map(|r| r.id)
                });
                bus.send(Message::Browser(Answer::Earlier(study, earlier)));
            });
        }
        for study in self.outline.wanted() {
            let library = services.library.clone();
            services.tasks.query(move |bus: &Bus| {
                let series = library.series(study).map_err(|e| e.to_string());
                bus.send(Message::Browser(Answer::Series(study, series)));
            });
        }
        self.count_images(services);
        self.choose_somebody();
        if self.to_selection && self.settled() && !self.locating {
            self.to_selection = false;
            if let Some((index, _)) = self.selection.focus() {
                self.reveal(index);
            }
        }
        self.follow_faces(services);
        self.go_on_finding();
        self.go_on_jumping();
        self.follow_edit();
        self.go_on_opening();
        self.follow_large(services);
        if self.overview_due && !self.overview_waits {
            (self.overview_due, self.overview_waits) = (false, true);
            self.want_overview(services);
        }
        self.start_jobs(services);
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        if std::mem::take(&mut self.forget_pictures) {
            cx.thumbnails.forget();
            cx.heroes.forget();
        }
        cx.requests.append(&mut self.outbox);
        // The settings are read after the program has started.
        if self.view != cx.settings.view {
            self.show_view(cx.settings.view);
        }
        self.use_sounds(cx.settings.sounds_alike);
        self.rows = cx.settings.rows;
        self.names_hidden = cx.settings.hide_names;
        match self.view {
            View::Patients => {
                self.filter_bar(ui, cx.settings);
                self.notes_ui(ui);
                self.patients_ui(ui, cx);
            }
            View::Table => {
                let whole = ui.available_rect_before_wrap();
                let ground = ui.painter().add(Shape::Noop);
                let slow = look::is_software(ui.ctx());
                if !slow {
                    patients::ground(ui, whole);
                }
                self.covered.clear();
                self.tool_bar(ui, cx);
                self.notes_ui(ui);
                self.parts(ui, cx);
                if slow {
                    // A processor needs as long for what nobody sees below the parts.
                    let free = theme::around(whole, &self.covered).into_iter();
                    let free = free.map(|r| Shape::rect_filled(r, 0.0, look::GROUND));
                    ui.painter().set(ground, Shape::Vec(free.collect()));
                }
            }
        }
        self.dragged(ui.ctx());
        self.dialogs(ui.ctx(), cx);
        self.go_on_deleting(ui.ctx(), cx);
        self.go_on_packing(ui.ctx(), cx);
        if self.incoming.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        // What was clicked in this frame starts now, not with the next one.
        self.update(cx.services);
        cx.requests.append(&mut self.outbox);
    }

    /// As in Horos: albums, sources and activity at the left, the list and beside it the
    /// studies of the patient, below them small pictures and a large one, and a bar.
    fn parts(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        use split::{GAP, PAD};
        let whole = ui
            .available_rect_before_wrap()
            .shrink2(egui::vec2(GAP, 0.0));
        let height = theme::CONTROL + 8.0;
        let (main, bar) = whole.split_top_bottom_at_y(whole.bottom() - height);
        let mut panes = cx.settings.panes;
        let mut right = main;
        let mut moved = Vec::new();
        if cx.settings.albums && main.width() >= albums::ROOM {
            let side = panes.side.clamp(120.0, 400.0f32.min(main.width() - 480.0));
            let (left, rest) = main.split_left_right_at_x(main.left() + side);
            right = rest.with_min_x(rest.left() + GAP);
            self.covered.push(split::inside(left));
            split::card(ui, left, "side", |ui| self.side(ui, cx));
            let x = left.right() + GAP / 2.0;
            let line = Rect::from_x_y_ranges(x - 0.5..=x + 0.5, main.y_range());
            let (by, d) = split::divider(ui, line, "Divider of albums and studies");
            if by != 0.0 {
                panes.side = side + by;
            }
            moved.push(d);
        }

        let least = lower::CELL.y + 2.0 * PAD;
        let list = split::HEADER + 6.0 * split::ROW + 2.0 * PAD;
        let most = (right.height() - GAP - list).max(least);
        let low = panes.lower.clamp(least, most);
        let (upper, lower) = right.split_top_bottom_at_y(right.bottom() - low);
        let upper = upper.with_max_y(upper.bottom() - GAP);
        let mut list = upper;
        if cx.settings.panes.show_history && upper.width() >= 640.0 {
            let width = panes.history.clamp(120.0, upper.width() / 2.0);
            let (left, history) = upper.split_left_right_at_x(upper.right() - width);
            list = left.with_max_x(left.right() - GAP);
            self.covered.push(split::inside(history));
            split::card(ui, history, "history", |ui| self.history_ui(ui, cx));
            let x = list.right() + GAP / 2.0;
            let line = Rect::from_x_y_ranges(x - 0.5..=x + 0.5, upper.y_range());
            let (by, d) = split::divider(ui, line, "Divider of studies and history");
            if by != 0.0 {
                panes.history = width - by;
            }
            moved.push(d);
        }
        self.covered.push(split::inside(list));
        split::card(ui, list, "list", |ui| self.table(ui, cx));

        // The slider lies in the bar below the large picture, when there is room.
        let edge = lower::matrix_edge(lower, panes.matrix);
        let strip = edge - bar.left() < 560.0;
        split::free(ui, lower, "lower", |ui| {
            let matrix = &mut cx.settings.panes.matrix;
            *matrix = panes.matrix;
            self.lower(ui, lower, strip, cx);
        });
        panes.matrix = cx.settings.panes.matrix;
        let y = upper.bottom() + GAP / 2.0;
        let line = Rect::from_x_y_ranges(right.x_range(), y - 0.5..=y + 0.5);
        let (by, d) = split::divider(ui, line, "Divider of studies and pictures");
        if by != 0.0 {
            panes.lower = low - by;
        }
        moved.push(d);
        self.bottom_bar(ui, bar, (!strip).then_some(edge), cx);

        let usual = split::Panes::default();
        if moved.iter().any(egui::Response::double_clicked) {
            (panes.side, panes.history, panes.lower) = (usual.side, usual.history, usual.lower);
        }
        if moved.iter().any(|d| d.drag_stopped() || d.double_clicked()) {
            cx.requests.push(Request::SaveSettings);
        }
        // Those of the parts were changed by themselves.
        let now = &mut cx.settings.panes;
        (now.side, now.history, now.lower) = (panes.side, panes.history, panes.lower);
    }

    /// Not while it is being deleted.
    fn open(&self, study: StudyId, series: Option<SeriesId>, requests: &mut Vec<Request>) {
        if !self.deletes(study) {
            requests.push(Request::Open { study, series });
        }
    }
}

/// `YYYYMMDD` as in the list; anything else as it is.
pub fn date(value: &str) -> String {
    dates::day(value)
}
