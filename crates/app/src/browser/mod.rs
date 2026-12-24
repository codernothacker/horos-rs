//! The study list: albums, search, table, the series of the selected study, and what can be
//! done with studies.

mod albums;
mod autoclean;
mod card;
mod changes;
mod decide;
mod delete;
mod dialog;
pub mod filter;
mod icons;
mod importing;
mod menus;
mod papers;
mod selection;
mod settings;
mod table;
#[cfg(test)]
mod tests;
mod thumbnails;
mod tools;
mod words;
mod work;

pub use card::{CARD, Mark, series_card};
pub use importing::{Importing, Report};
#[cfg(test)]
pub use papers::copy_to;
pub use papers::{Papers, start_program};
pub use settings::{Clean, Settings};
pub use thumbnails::Thumbnails;
pub use words::{count, series as series_title, size, study as study_name, time};

use crate::tasks::{Bus, Message, Services};
use crate::theme;
use delete::Deleting;
use dialog::Dialog;
use eframe::egui::{self, Ui};
use filter::FilterForm;
use selection::Selection;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use table::Reach;
use viewer_library::{
    AlbumId, SeriesId, SeriesRow, StudyId, StudyPage, StudyQuery, StudyRow, StudySort,
};
use work::{Changes, Done, Job, Overview};

/// Studies fetched at a time.
pub const PAGE: u32 = 100;
/// Pages kept while scrolling through a long list.
const KEEP_PAGES: usize = 20;
/// Messages shown at the same time.
const NOTES: usize = 4;

/// What the user asked for. The application carries it out.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    PickFolder,
    CancelImport,
    Open {
        study: StudyId,
        series: Option<SeriesId>,
    },
    /// Closes tabs and windows that show these studies. They are gone in the next frame, see
    /// [`BrowserContext::open_studies`].
    CloseStudies(Vec<StudyId>),
    /// The files or data of a study are others now. A view that shows it reads it again.
    StudyChanged(StudyId),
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
    /// The end of a job, see [`work`].
    Done(Box<Done>),
}

/// What the study list needs from the application to draw itself.
pub struct BrowserContext<'a> {
    pub services: Services<'a>,
    pub thumbnails: &'a mut Thumbnails,
    pub settings: &'a mut Settings,
    /// Which studies have reports.
    pub reports: &'a mut crate::report::States,
    pub importing: Option<&'a Importing>,
    /// Studies with a tab or window.
    pub open_studies: Vec<StudyId>,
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
    query: StudyQuery,
    /// The fields behind the filter of `query`. An unfinished date is only here.
    form: FilterForm,
    show_filters: bool,
    /// Counts changes of the query, so that late answers to old ones are recognised.
    generation: u64,
    latest: Arc<AtomicU64>,
    /// Which query the pages answer. They stay visible until the first new one arrives.
    shown: u64,
    again: Again,
    total: Option<u32>,
    pages: HashMap<u32, Vec<StudyRow>>,
    requested: Vec<u32>,
    /// Pages that were visible last.
    visible: (u32, u32),
    /// Milliseconds of the latest page query.
    query_ms: f64,
    overview: Arc<Overview>,
    overview_due: bool,
    /// It is being read. One at a time, so that an answer always belongs to the last question.
    overview_waits: bool,
    selection: Selection,
    /// The new places of selected studies are not known yet, or not whether they are there.
    locating: bool,
    go_to: Option<(u32, Reach)>,
    preview: Option<(StudyId, Result<Vec<SeriesRow>, String>)>,
    papers: Option<(StudyId, Papers)>,
    preview_due: bool,
    preview_waits: bool,
    /// Of the study whose series are shown.
    series_selected: BTreeSet<SeriesId>,
    error: Option<String>,
    scroll_to: Option<u32>,
    dialog: Option<Dialog>,
    deleting: Option<Deleting>,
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
}

impl Browser {
    pub fn new() -> Self {
        Self {
            query: StudyQuery::default(),
            form: FilterForm::default(),
            show_filters: false,
            generation: 1,
            latest: Arc::new(AtomicU64::new(1)),
            shown: 0,
            again: Again::Data,
            total: None,
            pages: HashMap::new(),
            requested: Vec::new(),
            visible: (0, 0),
            query_ms: 0.0,
            overview: Arc::default(),
            overview_due: true,
            overview_waits: false,
            selection: Selection::default(),
            locating: false,
            go_to: None,
            preview: None,
            papers: None,
            preview_due: false,
            preview_waits: false,
            series_selected: BTreeSet::new(),
            error: None,
            scroll_to: None,
            dialog: None,
            deleting: None,
            jobs: Vec::new(),
            changes: Changes::default(),
            running: 0,
            ticket: 0,
            outbox: Vec::new(),
            forget_pictures: false,
            notes: Vec::new(),
            open_actions: false,
        }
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
            self.query.filter = filter;
            self.read_again(Again::Filter);
        }
    }

    pub fn clear_filters(&mut self) {
        self.form = FilterForm::default();
        self.apply_filter();
    }

    /// The studies of an album, or all.
    pub fn show_album(&mut self, album: Option<AlbumId>) {
        if self.query.album != album {
            self.query.album = album;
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
        self.read_again(Again::Order);
    }

    pub fn sorted_by(&self, by: StudySort) -> bool {
        self.query.sort == by
    }

    /// Reads the list again after a change of the library.
    pub fn refresh(&mut self) {
        // A change of the filter that is not answered yet stays the stronger reason.
        let pending = self.shown != self.generation && self.shown != 0;
        self.read_again(if pending { self.again } else { Again::Data });
        self.overview_due = true;
    }

    fn read_again(&mut self, why: Again) {
        self.again = why;
        self.generation += 1;
        self.latest.store(self.generation, Ordering::Relaxed);
        self.requested.clear();
        self.go_to = None;
        if why != Again::Data {
            self.visible = (0, 0);
            self.scroll_to = Some(0);
        }
    }

    /// Selects this study only.
    pub fn select(&mut self, index: u32, study: StudyId) {
        self.selection.one(index, study);
        self.show_series_of_focus();
    }

    /// Scrolls as far as needed to see this place in the list.
    pub fn reveal(&mut self, index: u32) {
        self.scroll_to = Some(index);
    }

    fn show_series_of_focus(&mut self) {
        let focus = self.selection.focus().map(|f| f.1);
        if self.preview.as_ref().map(|p| p.0) != focus {
            self.preview = None;
            self.preview_due = focus.is_some();
            self.preview_waits = false;
            self.series_selected.clear();
        }
    }

    // State

    /// The answer to the current query has arrived.
    pub fn settled(&self) -> bool {
        self.shown == self.generation && self.total.is_some()
    }

    /// Nothing is being read or changed.
    pub fn idle(&self) -> bool {
        self.settled()
            && self.jobs.is_empty()
            && self.running == 0
            && self.deleting.is_none()
            && !self.locating
            && self.go_to.is_none()
            && !self.preview_due
            && !self.preview_waits
            && !self.overview_due
            && !self.overview_waits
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

    pub fn close_notes(&mut self) {
        self.notes.clear();
    }

    pub fn set_filters_visible(&mut self, visible: bool) {
        self.show_filters = visible;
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
                    }
                    self.preview = Some((study, series));
                    self.papers = Some((study, papers));
                    self.preview_waits = false;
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
        let places = self.loaded_places();
        if self.again == Again::Filter || self.selection.all_in(|id| places.contains_key(&id)) {
            self.selection.follow(|id| places.get(&id).copied());
            self.show_series_of_focus();
        } else {
            self.locate();
        }
    }

    /// The first study of the next patient below that study in the list, or of the one above.
    /// Studies of one patient need not be together.
    pub fn other_patient(&self, study: StudyId, below: bool) -> Option<StudyId> {
        let mut pages: Vec<_> = self.pages.iter().collect();
        pages.sort_by_key(|p| p.0);
        let rows: Vec<&StudyRow> = pages.into_iter().flat_map(|p| p.1).collect();
        let at = rows.iter().position(|r| r.id == study)?;
        let other = |r: &&&StudyRow| r.patient != rows[at].patient;
        let next = if below {
            rows[at..].iter().find(other)
        } else {
            rows[..at].iter().rev().find(other)
        };
        next.map(|r| r.id)
    }

    fn loaded_places(&self) -> HashMap<StudyId, u32> {
        let rows = self.pages.iter().flat_map(|(page, rows)| {
            let places = page * PAGE..;
            rows.iter().map(|r| r.id).zip(places)
        });
        rows.collect()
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
            ..self.query.clone()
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
            });
        }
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
        }
        cx.requests.append(&mut self.outbox);
        self.tool_bar(ui, cx);
        egui::Panel::bottom("list-series")
            .frame(theme::well().inner_margin(8))
            .exact_size(CARD.y + 30.0)
            .show_separator_line(true)
            .show(ui, |ui| self.series(ui, cx));
        self.status_bar(ui, cx);
        if cx.settings.albums && ui.available_width() >= albums::ROOM {
            egui::Panel::left("list-albums")
                .frame(theme::well())
                .exact_size(albums::WIDTH)
                .show_separator_line(true)
                .show(ui, |ui| self.albums(ui));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.table(ui, cx);
        });
        self.dragged(ui.ctx());
        self.dialogs(ui.ctx(), cx);
        self.go_on_deleting(ui.ctx(), cx);
        // What was clicked in this frame starts now, not with the next one.
        self.update(cx.services);
    }

    /// Not while it is being deleted.
    fn open(&self, study: StudyId, series: Option<SeriesId>, requests: &mut Vec<Request>) {
        if !self.deletes(study) {
            requests.push(Request::Open { study, series });
        }
    }
}

/// `YYYYMMDD` as `YYYY-MM-DD`; anything else as it is.
pub fn date(value: &str) -> String {
    if value.len() == 8 && value.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..])
    } else {
        value.to_owned()
    }
}
