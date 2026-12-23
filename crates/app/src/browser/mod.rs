//! The study list: search, table, and the series of the selected study.

mod importing;
mod table;

pub use importing::{Importing, Report};

use crate::tasks::{Bus, Message, Tasks, Thumbnails};
use crate::theme::{self, Icon};
use eframe::egui::{self, Align, Key, Layout, Ui};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use viewer_library::{
    Library, SeriesId, SeriesRow, StudyId, StudyPage, StudyQuery, StudyRow, StudySort,
};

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

    pub fn page_arrived(&mut self, generation: u64, page: u32, result: Result<StudyPage, String>) {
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

    pub fn modalities_arrived(&mut self, modalities: Vec<String>) {
        self.modalities = modalities;
    }

    pub fn preview_arrived(&mut self, study: StudyId, series: Result<Vec<SeriesRow>, String>) {
        if self.selected.is_some_and(|(_, s)| s == study) {
            self.preview = Some((study, series));
        }
    }

    // Queries

    fn want_page(&mut self, page: u32, library: &Library, tasks: &Tasks) {
        if self.requested.contains(&page) {
            return;
        }
        self.requested.push(page);
        let query = StudyQuery {
            offset: page * PAGE,
            limit: Some(PAGE),
            ..self.query.clone()
        };
        let (library, generation) = (library.clone(), self.generation);
        let latest = Arc::clone(&self.latest);
        tasks.query(move |bus: &Bus| {
            if latest.load(Ordering::Relaxed) != generation {
                return;
            }
            let result = library.studies(&query).map_err(|e| e.to_string());
            bus.send(Message::Page {
                generation,
                page,
                result,
            });
            if page == 0
                && let Ok(modalities) = library.modalities()
            {
                bus.send(Message::Modalities(modalities));
            }
        });
    }

    /// Asks for what is missing. Call once per frame, also while the list is hidden.
    pub fn update(&mut self, library: &Library, tasks: &Tasks) {
        if self.shown != self.generation {
            self.want_page(0, library, tasks);
        }
        if let Some((_, study)) = self.selected
            && self.preview.as_ref().is_none_or(|(s, _)| *s != study)
        {
            self.preview = Some((study, Ok(Vec::new())));
            let library = library.clone();
            tasks.query(move |bus: &Bus| {
                let series = library.series(study).map_err(|e| e.to_string());
                bus.send(Message::Preview(study, series));
            });
        }
    }

    // Drawing

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        tasks: &Tasks,
        thumbnails: &mut Thumbnails,
        importing: Option<&Importing>,
        requests: &mut Vec<Request>,
    ) {
        egui::Panel::top("list-tools")
            .frame(theme::bar(false))
            .show_separator_line(true)
            .show(ui, |ui| self.tools(ui, importing.is_some(), requests));
        egui::Panel::bottom("list-series")
            .frame(theme::well().inner_margin(8))
            .exact_size(theme::CARD.y + 30.0)
            .show_separator_line(true)
            .show(ui, |ui| self.series(ui, thumbnails, requests));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.table(ui, library, tasks, requests);
        });
    }

    fn tools(&mut self, ui: &mut Ui, busy: bool, requests: &mut Vec<Request>) {
        ui.horizontal(|ui| {
            let import = ui
                .add_enabled_ui(!busy, |ui| theme::action(ui, Icon::Folder, "Import folder"))
                .inner
                .on_hover_text("Copy the images of a folder into the library. Dropping files or folders on this window does the same.");
            if import.clicked() {
                requests.push(Request::PickFolder);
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
            if !text.is_empty() && theme::tool(ui, Icon::Close, false, "Clear search").clicked() {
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

    fn series(&mut self, ui: &mut Ui, thumbnails: &mut Thumbnails, requests: &mut Vec<Request>) {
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
                        let response = series_card(ui, s, false, thumbnails);
                        if response.double_clicked() && s.frame_count > 0 {
                            requests.push(Request::Open {
                                study,
                                series: Some(s.id),
                            });
                        }
                    }
                });
            });
    }
}

/// Used by the study list and the viewer.
pub fn series_card(
    ui: &mut Ui,
    series: &SeriesRow,
    selected: bool,
    thumbnails: &mut Thumbnails,
) -> egui::Response {
    let next = ui.next_widget_position();
    let visible = ui.is_rect_visible(egui::Rect::from_min_size(next, theme::CARD));
    let (picture, failed) = match &series.representative {
        Some(frame) if visible => thumbnails.get((frame.image, frame.source.frame)),
        _ => (None, false),
    };
    let placeholder = match series.frame_count {
        0 => "No images",
        _ if failed => "No preview",
        _ => "",
    };
    let detail = match series.frame_count {
        0 => format!("{} files", series.image_count),
        1 => "1 image".to_owned(),
        n => format!("{n} images"),
    };
    theme::card(
        ui,
        &theme::Card {
            picture,
            placeholder,
            title: &series_title(series),
            detail: format!("{}  {detail}", series.modality).trim(),
            selected,
        },
    )
}

pub fn series_title(series: &SeriesRow) -> String {
    let mut title = match series.series_number {
        Some(n) => format!("{n}  "),
        None => String::new(),
    };
    title += match (series.description.as_str(), series.protocol.as_str()) {
        ("", "") => "Series",
        ("", protocol) => protocol,
        (description, _) => description,
    };
    if !series.split_label.is_empty() {
        title += &format!(" ({})", series.split_label);
    }
    title
}

/// `YYYYMMDD` as `YYYY-MM-DD`; anything else as it is.
pub fn date(value: &str) -> String {
    if value.len() == 8 && value.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..])
    } else {
        value.to_owned()
    }
}
