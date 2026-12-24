//! The study list: search, table, and the series of the selected study.

mod card;
mod icons;
mod importing;
mod settings;
mod table;
#[cfg(test)]
mod tests;
mod thumbnails;

pub use card::{CARD, series_card};
pub use importing::{Importing, Report};
pub use settings::Settings;
pub use thumbnails::Thumbnails;

use crate::tasks::{Bus, Message, Services};
use crate::theme;
use eframe::egui::{self, Align, Key, Layout, Ui};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use viewer_library::{SeriesId, SeriesRow, StudyId, StudyPage, StudyQuery, StudyRow, StudySort};

/// Studies fetched at a time.
pub const PAGE: u32 = 100;
/// Pages kept while scrolling through a long list.
const KEEP_PAGES: usize = 20;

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
    #[allow(dead_code)] // For deleting studies.
    CloseStudies(Vec<StudyId>),
    /// The files or data of a study are others now. A view that shows it reads it again.
    #[allow(dead_code)] // For conflicts and deleted series.
    StudyChanged(StudyId),
    #[allow(dead_code)] // For columns and the like.
    SaveSettings,
}

/// Results of work on other threads.
pub enum Answer {
    /// One page of the study list.
    Page {
        generation: u64,
        page: u32,
        result: Result<StudyPage, String>,
    },
    Modalities(Vec<String>),
    /// Series of the study selected in the list.
    Preview(StudyId, Result<Vec<SeriesRow>, String>),
}

/// What the study list needs from the application to draw itself.
pub struct BrowserContext<'a> {
    pub services: Services<'a>,
    pub thumbnails: &'a mut Thumbnails,
    #[allow(dead_code)] // There are none yet.
    pub settings: &'a mut Settings,
    pub importing: Option<&'a Importing>,
    /// Studies with a tab or window.
    #[allow(dead_code)] // For deleting studies.
    pub open_studies: Vec<StudyId>,
    /// The list has the keys of the main window.
    pub keys: bool,
    /// For the application.
    pub requests: Vec<Request>,
}

pub struct Browser {
    query: StudyQuery,
    /// Counts changes of the query, so that late answers to old ones are recognised.
    generation: u64,
    latest: Arc<AtomicU64>,
    /// Which query the pages answer. They stay visible until the first new one arrives.
    shown: u64,
    total: Option<u32>,
    pages: HashMap<u32, Vec<StudyRow>>,
    requested: Vec<u32>,
    modalities: Vec<String>,
    selected: Option<(u32, StudyId)>,
    preview: Option<(StudyId, Result<Vec<SeriesRow>, String>)>,
    error: Option<String>,
    scroll_to: Option<u32>,
}

impl Browser {
    pub fn new() -> Self {
        Self {
            query: StudyQuery::default(),
            generation: 1,
            latest: Arc::new(AtomicU64::new(1)),
            shown: 0,
            total: None,
            pages: HashMap::new(),
            requested: Vec::new(),
            modalities: Vec::new(),
            selected: None,
            preview: None,
            error: None,
            scroll_to: None,
        }
    }

    // Commands, used by the widgets, the tests and `--flow`.

    pub fn search(&mut self, text: &str) {
        self.query.filter.text = text.to_owned();
        self.refresh();
    }

    pub fn filter_modality(&mut self, modality: Option<String>) {
        self.query.filter.modalities = modality.into_iter().collect();
        self.refresh();
    }

    /// The same column again turns the order around.
    pub fn sort(&mut self, by: StudySort) {
        self.query.descending = if self.query.sort == by {
            !self.query.descending
        } else {
            matches!(
                by,
                StudySort::StudyDate | StudySort::DateAdded | StudySort::ImageCount
            )
        };
        self.query.sort = by;
        self.refresh();
    }

    pub fn sorted_by(&self, by: StudySort) -> bool {
        self.query.sort == by
    }

    /// Reads the list again, after an import or a change of the query.
    pub fn refresh(&mut self) {
        self.generation += 1;
        self.latest.store(self.generation, Ordering::Relaxed);
        self.requested.clear();
    }

    pub fn select(&mut self, index: u32, study: StudyId) {
        if self.selected.replace((index, study)) != Some((index, study)) {
            self.preview = None;
        }
    }

    /// Scrolls as far as needed to see this place in the list.
    pub fn reveal(&mut self, index: u32) {
        self.scroll_to = Some(index);
    }

    // State

    /// The answer to the current query has arrived.
    pub fn settled(&self) -> bool {
        self.shown == self.generation && self.total.is_some()
    }

    pub fn total(&self) -> Option<u32> {
        self.total
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn row(&self, index: u32) -> Option<&StudyRow> {
        self.pages
            .get(&(index / PAGE))?
            .get((index % PAGE) as usize)
    }

    pub fn preview(&self) -> Option<&[SeriesRow]> {
        self.preview.as_ref()?.1.as_deref().ok()
    }

    // Results

    pub fn receive(&mut self, answer: Answer) {
        match answer {
            Answer::Page {
                generation,
                page,
                result,
            } => self.page_arrived(generation, page, result),
            Answer::Modalities(modalities) => self.modalities = modalities,
            Answer::Preview(study, series) => {
                if self.selected.is_some_and(|(_, s)| s == study) {
                    self.preview = Some((study, series));
                }
            }
        }
    }

    fn page_arrived(&mut self, generation: u64, page: u32, result: Result<StudyPage, String>) {
        if generation != self.generation {
            return;
        }
        match result {
            Ok(answer) => {
                if self.shown != generation {
                    self.pages.clear();
                    self.shown = generation;
                    self.follow_selection(page, &answer);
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
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Keeps the selected study selected when it has moved in the list.
    fn follow_selection(&mut self, page: u32, answer: &StudyPage) {
        let Some((_, study)) = self.selected else {
            return;
        };
        let found = answer.rows.iter().position(|r| r.id == study);
        self.selected = found.map(|i| (page * PAGE + i as u32, study));
        // It may have gained series.
        self.preview = None;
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
            let result = library.studies(&query).map_err(|e| e.to_string());
            bus.send(Message::Browser(Answer::Page {
                generation,
                page,
                result,
            }));
            if page == 0
                && let Ok(modalities) = library.modalities()
            {
                bus.send(Message::Browser(Answer::Modalities(modalities)));
            }
        });
    }

    /// Asks for what is missing. Call once per frame, also while the list is hidden.
    pub fn update(&mut self, services: Services) {
        if self.shown != self.generation {
            self.want_page(0, services);
        }
        if let Some((_, study)) = self.selected
            && self.preview.as_ref().is_none_or(|(s, _)| *s != study)
        {
            self.preview = Some((study, Ok(Vec::new())));
            let library = services.library.clone();
            services.tasks.query(move |bus: &Bus| {
                let series = library.series(study).map_err(|e| e.to_string());
                bus.send(Message::Browser(Answer::Preview(study, series)));
            });
        }
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        egui::Panel::top("list-tools")
            .frame(theme::bar(false))
            .show_separator_line(true)
            .show(ui, |ui| self.tools(ui, cx));
        egui::Panel::bottom("list-series")
            .frame(theme::well().inner_margin(8))
            .exact_size(CARD.y + 30.0)
            .show_separator_line(true)
            .show(ui, |ui| self.series(ui, cx));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.table(ui, cx);
        });
    }

    fn tools(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let busy = cx.importing.is_some();
        ui.horizontal(|ui| {
            let import = ui
                .add_enabled_ui(!busy, |ui| theme::action(ui, icons::Folder, "Import folder"))
                .inner
                .on_hover_text("Copy the images of a folder into the library. Dropping files or folders on this window does the same.");
            if import.clicked() {
                cx.requests.push(Request::PickFolder);
            }
            ui.add_space(6.0);
            let mut text = self.query.filter.text.clone();
            let field = egui::TextEdit::singleline(&mut text)
                .hint_text("Name, ID or description")
                .desired_width(230.0)
                .align(egui::Align2::LEFT_CENTER)
                .min_size(egui::vec2(0.0, theme::CONTROL));
            let field = ui.add(field);
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
                field.request_focus();
            }
            if field.changed() {
                self.search(&text);
            }
            if !text.is_empty() && theme::tool(ui, theme::Close, false, "Clear search").clicked() {
                self.search("");
            }
            let current = self.query.filter.modalities.first().cloned();
            let label = current.clone().unwrap_or_else(|| "All modalities".into());
            let list = egui::ComboBox::from_id_salt("modality")
                .selected_text(label)
                .width(116.0)
                .show_ui(ui, |ui| {
                    let mut choice = current.clone();
                    ui.selectable_value(&mut choice, None, "All modalities");
                    for m in &self.modalities {
                        ui.selectable_value(&mut choice, Some(m.clone()), m);
                    }
                    if choice != current {
                        self.filter_modality(choice);
                    }
                });
            list.response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Modality")
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let count = match self.total {
                    Some(1) => "1 study".to_owned(),
                    Some(n) => format!("{n} studies"),
                    None => String::new(),
                };
                ui.colored_label(theme::DIM, count);
            });
        });
    }

    fn series(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let (study, series) = match &self.preview {
            Some((study, Ok(series))) => (*study, series),
            Some((_, Err(e))) => {
                theme::notice(
                    ui,
                    ui.max_rect(),
                    "The series cannot be read",
                    e,
                    theme::ERROR,
                );
                return;
            }
            None => {
                let text = "Select a study to see its series";
                theme::notice(ui, ui.max_rect(), text, "", theme::DIM);
                return;
            }
        };
        egui::ScrollArea::horizontal()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for s in series {
                        let response = series_card(ui, s, false, cx.thumbnails);
                        if response.double_clicked() && s.frame_count > 0 {
                            cx.requests.push(Request::Open {
                                study,
                                series: Some(s.id),
                            });
                        }
                    }
                });
            });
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
