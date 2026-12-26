//! The tab "DICOM Auto Query/Retrieve": searches that repeat, and what they have found.

use super::form::{SearchForm, is_everything};
use super::query::warning;
use super::retrieve::Retrieves;
use super::widgets::{
    Answered, Column, button, count, field, header, hint, main_button, named, page, page_look,
    part, places, question, row, row_width, time, title, warn,
};
use super::{Answer, Common};
use crate::browser::date;
use crate::feature::FeatureContext;
use crate::theme;
use eframe::egui::{
    self, Align, Button, Color32, ComboBox, Layout, ScrollArea, Sense, Ui, WidgetInfo, vec2,
};
use std::time::Duration;
use viewer_library::display_name;
use viewer_pacs::{
    AutoConfig, AutoId, AutoSearch, AutoStudy, Earlier, Found, NodeId, PatientKey, QueryEnd,
    Reason, RetrieveRequest,
};

const EVERY: [u64; 9] = [1, 5, 10, 15, 30, 60, 120, 360, 1440];
const DAYS: [Option<u32>; 5] = [Some(0), Some(1), Some(7), Some(30), None];

pub enum Step {
    /// All searches, and whether they are held.
    All(Vec<AutoSearch>, bool),
    Saved(Result<AutoId, String>),
    Removed(Result<(), String>),
}

/// A search as typed.
#[derive(Clone, PartialEq)]
pub struct AutoForm {
    pub id: Option<AutoId>,
    pub name: String,
    pub enabled: bool,
    pub nodes: Vec<NodeId>,
    /// Without dates.
    pub search: SearchForm,
    pub days: Option<u32>,
    pub minutes: u64,
    pub retrieve: bool,
    pub most: String,
    pub earlier: Option<Earlier>,
}

impl AutoForm {
    pub fn of(id: Option<AutoId>, c: &AutoConfig) -> Self {
        let s = &c.search;
        Self {
            id,
            name: c.name.clone(),
            enabled: c.enabled,
            nodes: c.nodes.clone(),
            search: SearchForm {
                name: s.patient_name.clone(),
                id: s.patient_id.clone(),
                accession: s.accession_number.clone(),
                description: s.description.clone(),
                modalities: s.modalities.join(", "),
                ..SearchForm::default()
            },
            days: c.days,
            minutes: c.every.as_secs().div_ceil(60),
            retrieve: c.retrieve,
            most: c.most.to_string(),
            earlier: c.earlier,
        }
    }

    pub fn read(&self) -> Result<AutoConfig, String> {
        if self.name.trim().is_empty() {
            return Err("Give the search a name.".into());
        }
        if self.nodes.is_empty() {
            return Err("Choose at least one node.".into());
        }
        let search = self.search.read(None)?;
        if self.days.is_none() && is_everything(&search) {
            let text = "This asks for every study of the node again and again. \
                        Choose the days, or another condition.";
            return Err(text.into());
        }
        let most = self.most.trim().parse().ok();
        let most = most.filter(|n| (1..=1000).contains(n));
        Ok(AutoConfig {
            name: self.name.trim().into(),
            enabled: self.enabled,
            nodes: self.nodes.clone(),
            search,
            days: self.days,
            every: Duration::from_secs(self.minutes * 60),
            retrieve: self.retrieve,
            most: most.ok_or("The number of studies in a run is from 1 to 1000.")?,
            earlier: self.earlier,
        })
    }
}

fn every_text(minutes: u64) -> String {
    match minutes {
        1 => "every minute".into(),
        60 => "every hour".into(),
        1440 => "once a day".into(),
        m if m % 60 == 0 => format!("every {} hours", m / 60),
        m => format!("every {m} minutes"),
    }
}

fn days_text(days: Option<u32>) -> String {
    match days {
        None => "Any date".into(),
        Some(0) => "Today".into(),
        Some(1) => "Since yesterday".into(),
        Some(n) => format!("Last {n} days"),
    }
}

/// What a search does now, in one line.
pub fn state_text(search: &AutoSearch, paused: bool) -> (String, Color32) {
    let s = &search.state;
    let failed = s.nodes.iter().any(|n| n.failures > 0);
    match () {
        _ if s.running => ("Running".into(), theme::ACCENT),
        _ if !search.config.enabled => ("Off".into(), theme::DIM),
        _ if paused => ("Paused".into(), theme::WARN),
        _ => {
            let next = s.next.map_or_else(String::new, time);
            match s.problem.is_some() || failed {
                true => (format!("Problem, again at {next}"), theme::ERROR),
                false => (format!("Next at {next}"), theme::DIM),
            }
        }
    }
}

/// What has become of a study, and in which colour that is said.
fn found_text(found: Found) -> (String, Color32) {
    match found {
        Found::Listed => ("Not here yet".into(), theme::TEXT),
        Found::Later => ("Waits".into(), theme::DIM),
        Found::Growing => ("Still arriving there".into(), theme::DIM),
        Found::Fetching(c) => match c.requested {
            Some(all) => (format!("{} of {all} images", c.received), theme::ACCENT),
            None => (format!("{} images", c.received), theme::ACCENT),
        },
        Found::Here => ("Here".into(), theme::ACCENT),
        Found::OtherPatient => ("Here for another patient".into(), theme::WARN),
        Found::Removed => ("Deleted here, not fetched again".into(), theme::DIM),
        Found::Failed { reason, again } => {
            let next = match again {
                Some(at) => format!("again at {}", time(at)),
                None => "given up".into(),
            };
            (format!("{reason}, {next}"), theme::ERROR)
        }
    }
}

const COLUMNS: [Column; 8] = [
    Column::new("Found", 120.0, 0.0),
    Column::new("Name", 130.0, 1.2),
    Column::new("ID", 74.0, 0.5),
    Column::new("Study date", 92.0, 0.0),
    Column::new("Modality", 62.0, 0.1),
    Column::new("Description", 110.0, 1.2),
    Column::number("Images", 56.0),
    Column::new("State", 150.0, 1.0),
];

#[derive(Default)]
pub struct Auto {
    pub all: Vec<AutoSearch>,
    pub paused: bool,
    known: bool,
    asked: bool,
    again: bool,
    pub chosen: Option<AutoId>,
    /// The conditions are being changed.
    pub form: Option<AutoForm>,
    wrong: Option<String>,
    saving: bool,
    pub removes: bool,
    /// Study Instance UID.
    pub selected: Option<(String, PatientKey)>,
}

impl Auto {
    // Commands, used by the widgets, the tests and `--flow`.

    /// Asks for the state. One question at a time.
    pub fn read(&mut self, common: &Common) {
        if std::mem::replace(&mut self.asked, true) {
            self.again = true;
            return;
        }
        common.link.ask(|service, post| {
            let all = Step::All(service.auto_searches(), service.auto_paused());
            post.send(Answer::Auto(all));
        });
    }

    pub fn begin(&mut self, common: &Common) {
        let mut form = AutoForm::of(None, &AutoConfig::default());
        let nodes: Vec<_> = common.nodes.iter().filter(|n| n.config.for_query).collect();
        if let [only] = nodes[..] {
            form.nodes = vec![only.id];
        }
        (self.form, self.wrong, self.removes) = (Some(form), None, false);
    }

    fn edit(&mut self) {
        if let Some(search) = self.current() {
            let form = AutoForm::of(Some(search.id), &search.config);
            (self.form, self.wrong, self.removes) = (Some(form), None, false);
        }
    }

    fn choose(&mut self, id: AutoId, common: &Common) {
        self.chosen = Some(id);
        (self.form, self.wrong, self.removes, self.selected) = (None, None, false, None);
        common.link.ask(move |service, _| service.auto_looked(id));
    }

    pub fn current(&self) -> Option<&AutoSearch> {
        self.all.iter().find(|s| Some(s.id) == self.chosen)
    }

    pub fn save(&mut self, common: &Common) {
        let Some(form) = &self.form else {
            return;
        };
        match form.read() {
            Err(e) => self.wrong = Some(e),
            Ok(config) => self.store(form.id, config, common),
        }
    }

    fn store(&mut self, id: Option<AutoId>, config: AutoConfig, common: &Common) {
        (self.wrong, self.saving) = (None, true);
        common.link.ask(move |service, post| {
            let saved = match id {
                Some(id) => service.update_auto(id, &config).map(|()| id),
                None => service.add_auto(&config),
            };
            let saved = saved.map_err(|e| e.to_string());
            post.send(Answer::Auto(Step::Saved(saved)));
        });
    }

    /// Switches the chosen one on or off.
    pub fn switch(&mut self, on: bool, common: &Common) {
        if let Some(search) = self.current() {
            let config = AutoConfig {
                enabled: on,
                ..search.config.clone()
            };
            self.store(Some(search.id), config, common);
        }
    }

    pub fn run_now(&self, common: &Common) {
        if let Some(id) = self.chosen {
            common.change("The search was not started", move |s| s.run_auto_now(id));
        }
    }

    pub fn pause(&mut self, paused: bool, common: &Common) {
        common.change("This was not stored", move |s| s.pause_auto(paused));
        self.read(common);
    }

    fn remove(&mut self, common: &Common) {
        self.removes = false;
        if let Some(id) = self.chosen {
            self.saving = true;
            common.link.ask(move |service, post| {
                let removed = service.remove_auto(id).map_err(|e| e.to_string());
                post.send(Answer::Auto(Step::Removed(removed)));
            });
        }
    }

    // Results

    pub fn receive(&mut self, step: Step, common: &Common) {
        match step {
            Step::All(all, paused) => {
                (self.all, self.paused, self.known) = (all, paused, true);
                self.asked = false;
                if self.current().is_none() {
                    self.chosen = self.all.first().map(|s| s.id);
                }
                if std::mem::take(&mut self.again) {
                    self.read(common);
                }
            }
            Step::Saved(saved) => {
                self.saving = false;
                match saved {
                    Ok(id) => (self.chosen, self.form) = (Some(id), None),
                    Err(e) => self.wrong = Some(format!("Not stored: {e}.")),
                }
                self.read(common);
            }
            Step::Removed(removed) => {
                self.saving = false;
                self.wrong = removed.err();
                self.read(common);
            }
        }
    }

    /// Studies that nobody has seen in the lists yet.
    pub fn unseen(&self) -> u32 {
        self.all.iter().map(|s| s.state.new).sum()
    }

    /// Searches that begin on their own.
    pub fn repeating(&self) -> usize {
        self.all.iter().filter(|s| s.state.next.is_some()).count()
    }

    pub fn is_running(&self) -> bool {
        self.all.iter().any(|s| s.state.running)
    }

    pub fn settled(&self) -> bool {
        self.known && !self.asked && !self.saving
    }

    pub fn wrong(&self) -> Option<&str> {
        self.wrong.as_deref()
    }

    // Drawing

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        common: &Common,
        retrieves: &mut Retrieves,
        cx: &mut FeatureContext,
    ) {
        egui::Panel::left("auto-searches")
            .frame(theme::well().inner_margin(8))
            .exact_size(230.0)
            .resizable(false)
            .show(ui, |ui| {
                page_look(ui);
                self.list(ui, common);
            });
        page(ui, cx.own_window, |ui| {
            page_look(ui);
            egui::Frame::new().inner_margin(12).show(ui, |ui| {
                if self.form.is_some() {
                    ScrollArea::vertical()
                        .id_salt("auto-form")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.form_ui(ui, common));
                } else if self.current().is_some() {
                    self.found_ui(ui, common, retrieves);
                } else {
                    let (title, detail) = match self.known {
                        true => (
                            "Nothing is searched by itself",
                            "\"New\" makes a search that repeats, for example for the studies \
                             of today. It is off until you switch it on.",
                        ),
                        false => ("The searches are being read", ""),
                    };
                    theme::notice(ui, ui.max_rect(), title, detail, theme::DIM);
                }
            });
        });
    }

    fn list(&mut self, ui: &mut Ui, common: &Common) {
        ui.horizontal(|ui| {
            title(ui, "Auto Query/Retrieve");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "New", true).clicked() {
                    self.begin(common);
                }
            });
        });
        ui.add_space(4.0);
        let mut chosen = None;
        egui::Panel::bottom("auto-pause")
            .frame(egui::Frame::new())
            .show_separator_line(false)
            .show(ui, |ui| {
                let some = self.all.iter().any(|s| s.config.enabled);
                if self.paused {
                    warn(ui, "All searches are paused.");
                    if button(ui, "Go on", true).clicked() {
                        self.pause(false, common);
                    }
                } else if some && button(ui, "Pause all", true).clicked() {
                    self.pause(true, common);
                }
            });
        ScrollArea::vertical()
            .id_salt("auto-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for search in &self.all {
                    let on = self.form.is_none() && self.chosen == Some(search.id);
                    let new = search.state.new;
                    let name = match new {
                        0 => search.config.name.clone(),
                        n => format!("{} ({n} new)", search.config.name),
                    };
                    let size = vec2(ui.available_width(), theme::CONTROL);
                    let entry = Button::selectable(on, name).truncate().min_size(size);
                    if ui.add(entry).clicked() {
                        chosen = Some(search.id);
                    }
                    let (text, color) = state_text(search, self.paused);
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        let small = egui::RichText::new(text).size(theme::SMALL);
                        ui.label(small.color(color));
                    });
                }
            });
        if let Some(id) = chosen {
            self.choose(id, common);
        }
    }

    fn form_ui(&mut self, ui: &mut Ui, common: &Common) {
        let Some(mut f) = self.form.take() else {
            return;
        };
        part().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(
                ui,
                if f.id.is_some() {
                    "Search"
                } else {
                    "New search"
                },
            );
            field(ui, "Name of the search", &mut f.name, 260.0, "CT of today");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| node_choice(ui, &mut f.nodes, common));
        });
        part().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(ui, "Which studies");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                choice(ui, "Days", days_text(f.days), |ui| {
                    for days in DAYS {
                        ui.selectable_value(&mut f.days, days, days_text(days));
                    }
                });
                let s = &mut f.search;
                field(ui, "Modalities", &mut s.modalities, 90.0, "CT, MR");
                field(ui, "Study description", &mut s.description, 150.0, "");
                field(ui, "Patient name", &mut s.name, 140.0, "");
                field(ui, "Patient ID", &mut s.id, 100.0, "");
                field(ui, "Accession number", &mut s.accession, 110.0, "");
            });
        });
        part().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(ui, "When, and what then");
            choice(ui, "Repeat", every_text(f.minutes), |ui| {
                for minutes in EVERY {
                    ui.selectable_value(&mut f.minutes, minutes, every_text(minutes));
                }
            });
            ui.add_space(4.0);
            ui.radio_value(&mut f.retrieve, false, "Only list what is new");
            ui.radio_value(&mut f.retrieve, true, "Retrieve what is new");
            ui.add_enabled_ui(f.retrieve, |ui| {
                field(ui, "Studies in one run, at most", &mut f.most, 60.0, "20");
                let mut earlier = f.earlier.is_some();
                let text = "Also earlier studies of the same patient";
                if ui.checkbox(&mut earlier, text).changed() {
                    f.earlier = earlier.then(Earlier::default);
                }
                if let Some(e) = &mut f.earlier {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("At most");
                        ui.add(egui::DragValue::new(&mut e.count).range(1..=20));
                        ui.checkbox(&mut e.same_modality, "with the same modality");
                        ui.checkbox(&mut e.same_description, "with the same description");
                    });
                }
            });
            hint(
                ui,
                "What is here as a whole is not fetched again. A node that does not answer is \
                 asked less and less often.",
            );
            ui.checkbox(&mut f.enabled, "Switched on");
        });
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        let (mut save, mut close) = (false, false);
        ui.horizontal(|ui| {
            save = main_button(ui, "Save", !self.saving).clicked();
            close = button(ui, "Cancel", true).clicked();
        });
        self.form = (!close).then_some(f);
        if close {
            self.wrong = None;
        }
        if save {
            self.save(common);
        }
    }

    fn found_ui(&mut self, ui: &mut Ui, common: &Common, retrieves: &mut Retrieves) {
        let Some(search) = self.current().cloned() else {
            return;
        };
        let (config, state) = (&search.config, &search.state);
        // Somebody is here, so what is new has been seen now.
        if state.new > 0 && !state.running && ui.input(|i| i.pointer.is_moving()) {
            let id = search.id;
            common.link.ask(move |service, _| service.auto_looked(id));
        }
        ui.horizontal_wrapped(|ui| {
            title(ui, &config.name);
            let what = if config.retrieve {
                "retrieves"
            } else {
                "only lists"
            };
            let every = every_text(config.every.as_secs().div_ceil(60));
            let text = format!("{}, {every}, {what} what is new", days_text(config.days));
            ui.colored_label(theme::DIM, text);
        });
        ui.horizontal_wrapped(|ui| {
            if main_button(ui, "Search now", !state.running).clicked() {
                self.run_now(common);
            }
            let mut on = config.enabled;
            if ui.checkbox(&mut on, "Switched on").changed() {
                self.switch(on, common);
            }
            if button(ui, "Change…", true).clicked() {
                self.edit();
            }
            if button(ui, "Remove", !self.saving).clicked() {
                self.removes = true;
            }
            let (text, color) = state_text(&search, self.paused);
            ui.colored_label(color, text);
            if let Some(last) = state.last {
                ui.colored_label(theme::DIM, format!("Last at {}", time(last)));
            }
        });
        ui.horizontal_wrapped(|ui| {
            for node in &state.nodes {
                let name = common.node_name(node.node);
                let Some((rows, end)) = node.answer else {
                    ui.colored_label(theme::DIM, format!("{name}: not asked yet"));
                    continue;
                };
                let rows = count(rows as usize, "study", "studies");
                let (text, color) = match end {
                    QueryEnd::Complete => (rows, theme::TEXT),
                    QueryEnd::LimitReached => (format!("{rows}, there are more"), theme::WARN),
                    QueryEnd::Cancelled => ("cancelled".into(), theme::DIM),
                    QueryEnd::Failed(why) => {
                        let again = node.again.map_or_else(String::new, |t| {
                            format!(", not asked before {}", time(t))
                        });
                        (format!("{why}{again}"), theme::ERROR)
                    }
                };
                ui.colored_label(color, format!("{name}: {text}"));
            }
            if let Some(problem) = state.problem {
                ui.colored_label(theme::ERROR, problem);
            }
        });
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        if self.removes {
            let text = format!(
                "Remove the search \"{}\"? What it has fetched stays in the library.",
                config.name
            );
            match question(ui, &text, "Remove it") {
                Answered::Yes => self.remove(common),
                Answered::No => self.removes = false,
                Answered::NotYet => {}
            }
        }
        let off = Found::Failed {
            reason: Reason::ListenerOff,
            again: None,
        };
        let needs = |f: &AutoStudy| match (f.state, off) {
            (Found::Failed { reason: a, .. }, Found::Failed { reason: b, .. }) => a == b,
            _ => false,
        };
        if state.found.iter().any(needs) {
            warn(
                ui,
                "This node sends with C-MOVE, which needs the listener of this viewer. Turn it \
                 on under \"Nodes and Listener\", or choose C-GET for the node.",
            );
        }
        ui.add_space(4.0);
        self.table(ui, &state.found, common, retrieves);
    }

    fn table(
        &mut self,
        ui: &mut Ui,
        found: &[AutoStudy],
        common: &Common,
        retrieves: &mut Retrieves,
    ) {
        let chosen = found
            .iter()
            .find(|f| Some(&key(f)) == self.selected.as_ref());
        let mut open = None;
        egui::Panel::bottom("auto-study")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let here = |f: &AutoStudy| matches!(f.state, Found::Here | Found::OtherPatient);
                    let here = chosen.is_some_and(here);
                    let text = if here { "Open" } else { "Retrieve and open" };
                    if button(ui, text, chosen.is_some()).clicked() {
                        open = chosen;
                    }
                    // The node may have been corrected since.
                    let again = "The images come once more, and are filed as they are now";
                    if let Some(f) = chosen.filter(|f| here && !is_surely_here(f))
                        && button(ui, "Retrieve again", true)
                            .on_hover_text(again)
                            .clicked()
                    {
                        retrieves.start(common, f.node, request(f), true);
                    }
                    if let Some(f) = chosen {
                        let about = format!("on {}", common.node_name(f.node));
                        ui.colored_label(theme::DIM, about);
                        if let Some(text) = warning(&f.study) {
                            ui.colored_label(theme::WARN, text);
                        }
                        if f.earlier {
                            ui.colored_label(theme::DIM, "earlier study of a new one");
                        }
                    }
                });
            });
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.painter()
            .rect_filled(ui.available_rect_before_wrap(), 0.0, theme::WELL);
        let places = places(&COLUMNS, ui.max_rect().left(), row_width(ui));
        header(ui, &COLUMNS, &places, None);
        if found.is_empty() {
            let rect = ui.available_rect_before_wrap();
            let detail = "Studies that are complete in the library are not listed.";
            theme::notice(ui, rect, "Nothing new", detail, theme::DIM);
        }
        let mut selected = None;
        ScrollArea::vertical()
            .id_salt("auto-found")
            .auto_shrink([false, false])
            .show_rows(ui, theme::ROW, found.len(), |ui, visible| {
                for f in &found[visible] {
                    let s = &f.study;
                    let (state, color) = match f.state {
                        Found::Here if !is_surely_here(f) => {
                            ("Here, compare the patient".into(), theme::WARN)
                        }
                        state => found_text(state),
                    };
                    let images = s.image_count.map_or_else(String::new, |n| n.to_string());
                    let mut cells = [
                        time(f.first),
                        display_name(&s.patient_name),
                        s.patient_id.clone(),
                        date(&s.study_date),
                        s.modalities.join(" "),
                        s.description.clone(),
                        images,
                        state,
                    ]
                    .map(|c| (c, theme::TEXT));
                    cells[7].1 = color;
                    let on = Some(&key(f)) == self.selected.as_ref();
                    let line = row(ui, &COLUMNS, &places, &cells, on, Sense::click());
                    if line.clicked() {
                        selected = Some(key(f));
                    }
                    if line.double_clicked() {
                        open = Some(f);
                    }
                }
            });
        self.selected = selected.or(self.selected.take());
        if let Some(f) = open {
            open_found(f, common, retrieves);
        }
    }
}

/// Two patients can have the same UID.
fn key(f: &AutoStudy) -> (String, PatientKey) {
    (f.study.study_instance_uid.clone(), PatientKey::of(&f.study))
}

/// In the library, and without a doubt of this patient.
fn is_surely_here(f: &AutoStudy) -> bool {
    f.state == Found::Here && f.study.local.is_none_or(|l| l.is_sure())
}

fn request(f: &AutoStudy) -> RetrieveRequest {
    RetrieveRequest {
        study_instance_uid: f.study.study_instance_uid.clone(),
        series_instance_uid: None,
        expected: f.study.image_count,
        patient: Some(PatientKey::of(&f.study)),
    }
}

/// Shows it, after fetching it when that is needed.
fn open_found(f: &AutoStudy, common: &Common, retrieves: &mut Retrieves) {
    match f.state {
        Found::Here | Found::OtherPatient => common.open_local(request(f), f.node),
        _ => retrieves.start(common, f.node, request(f), true),
    }
}

/// A list to choose from, with its name above it.
fn choice(ui: &mut Ui, name: &str, now: String, content: impl FnOnce(&mut Ui)) {
    named(ui, name, |ui| {
        let list = ComboBox::from_id_salt(name)
            .selected_text(now)
            .width(140.0)
            .show_ui(ui, content);
        list.response
            .widget_info(|| WidgetInfo::labeled(egui::Role::ComboBox, true, name));
    });
}

/// Nodes with a tick each.
pub fn node_choice(ui: &mut Ui, nodes: &mut Vec<NodeId>, common: &Common) {
    ui.colored_label(theme::DIM, "Nodes");
    let mut some = false;
    for node in common.nodes.iter().filter(|n| n.config.for_query) {
        some = true;
        let mut on = nodes.contains(&node.id);
        if ui.checkbox(&mut on, node.config.name.as_str()).changed() {
            nodes.retain(|n| *n != node.id);
            if on {
                nodes.push(node.id);
            }
        }
        if super::form::is_plain(&node.config) {
            theme::chip(ui, "not encrypted", theme::WARN)
                .on_hover_text("Names and images can be read on the way to this node.");
        }
        ui.add_space(6.0);
    }
    if !some {
        ui.label("There is no node to search yet. Add one under \"Nodes and Listener\".");
    }
}
