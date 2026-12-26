//! Conditions that few searches need, and searches kept under a name.

use super::form::{Days, SearchForm};
use super::query::Query;
use super::widgets::{Answered, button, date_field, field, main_button, named, question};
use super::{Answer, Common};
use crate::browser::{date_example, date_in_field, words};
use crate::feature::{FeatureContext, Request};
use crate::theme;
use eframe::egui::{self, ComboBox, Key, Ui, WidgetInfo, vec2};
use viewer_library::StudyStatus;
use viewer_pacs::{Born, Condition, PacsService, SavedSearch, StudySearch};

fn born_text(born: Born) -> &'static str {
    match born {
        Born::On => "on",
        Born::Before => "until",
        Born::After => "from",
    }
}

fn status_text(status: Option<u8>) -> &'static str {
    let status = status.and_then(|s| StudyStatus::ALL.get(usize::from(s)));
    status.map_or("Any", |s| words::status(*s))
}

/// A list with a name for those who do not see it.
fn choice(ui: &mut Ui, name: &str, now: &str, width: f32, content: impl FnOnce(&mut Ui)) {
    let list = ComboBox::from_id_salt(name)
        .selected_text(now)
        .width(width)
        .show_ui(ui, content);
    list.response
        .widget_info(|| WidgetInfo::labeled(egui::Role::ComboBox, true, name));
}

/// The part with more conditions. True when Enter was pressed in one of them.
pub fn more(ui: &mut Ui, f: &mut SearchForm, open: &mut bool) -> bool {
    let mut enter = false;
    let title = match f.more() {
        0 => "More conditions".to_owned(),
        n => format!("More conditions ({n})"),
    };
    let part = egui::CollapsingHeader::new(title).id_salt("more-conditions");
    let part = part.open(Some(*open)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            named(ui, "Born", |ui| {
                choice(ui, "Born", born_text(f.born_when), 70.0, |ui| {
                    for when in [Born::On, Born::Before, Born::After] {
                        ui.selectable_value(&mut f.born_when, when, born_text(when));
                    }
                });
            });
            let born = date_field(ui, "Birth date", &mut f.born, &date_example());
            enter |= born.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let mut line = |ui: &mut Ui, name, text: &mut String, width, example| {
                let response = field(ui, name, text, width, example);
                enter |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            };
            line(
                ui,
                "Referring physician",
                &mut f.physician,
                140.0,
                "Doe John",
            );
            line(ui, "Institution", &mut f.institution, 130.0, "");
            line(ui, "Comments", &mut f.comments, 130.0, "");
            named(ui, "Status", |ui| {
                choice(ui, "Status", status_text(f.status), 100.0, |ui| {
                    ui.selectable_value(&mut f.status, None, status_text(None));
                    for status in 0..StudyStatus::ALL.len() as u8 {
                        let some = Some(status);
                        ui.selectable_value(&mut f.status, some, status_text(some));
                    }
                });
            });
            line(ui, "Other attribute", &mut f.own_key, 130.0, "0010,1010");
            line(ui, "Its value", &mut f.own_value, 110.0, "");
        });
    });
    if part.header_response.clicked() {
        *open = !*open;
    }
    enter
}

/// Names of conditions, as they are in the form.
pub fn names(conditions: &[Condition]) -> String {
    let name = |c: &Condition| match c {
        Condition::BirthDate => "birth date".to_owned(),
        Condition::Physician => "referring physician".into(),
        Condition::Institution => "institution".into(),
        Condition::Comments => "comments".into(),
        Condition::Status => "status".into(),
        Condition::Own(key) => key.name(),
    };
    conditions.iter().map(name).collect::<Vec<_>>().join(", ")
}

/// A search that is to be kept.
#[derive(Default)]
pub struct Keep {
    pub name: String,
    /// It always asks the nodes that are chosen now.
    pub nodes: bool,
}

/// What the user does with the searches that are kept.
#[derive(Default)]
pub struct Saved {
    pub keep: Option<Keep>,
    remove: Option<String>,
    /// For `--flow`: the list is to be opened.
    pub show: bool,
    pub opened: bool,
}

impl SearchForm {
    pub fn of(s: &StudySearch) -> Self {
        let day = |day: &Option<String>| day.as_deref().map(date_in_field).unwrap_or_default();
        let (own_key, own_value) = match &s.own {
            Some((key, value)) => (key.name(), value.clone()),
            None => Default::default(),
        };
        Self {
            name: s.patient_name.clone(),
            id: s.patient_id.clone(),
            accession: s.accession_number.clone(),
            description: s.description.clone(),
            from: day(&s.date_from),
            to: day(&s.date_to),
            days: None,
            modalities: s.modalities.join(", "),
            born: day(&s.birth_date),
            born_when: s.born,
            physician: s.referring_physician.clone(),
            institution: s.institution.clone(),
            comments: s.comments.clone(),
            status: s.status,
            own_key,
            own_value,
        }
    }

    /// How many of the conditions in the part that may be closed are filled in.
    fn more(&self) -> usize {
        let texts = [
            &self.born,
            &self.physician,
            &self.institution,
            &self.comments,
            &self.own_value,
        ];
        let texts = texts.iter().filter(|t| !t.trim().is_empty()).count();
        texts + usize::from(self.status.is_some())
    }
}

impl Query {
    /// Fills the form in. Nothing is searched before the user says so.
    pub fn fill_in(&mut self, saved: &SavedSearch, common: &Common, cx: &mut FeatureContext) {
        self.wrong = None;
        self.asks = false;
        self.form = SearchForm::of(&saved.search);
        if let Some(from) = saved.days {
            let until = saved.until;
            self.form.choose_days(Days { from, until });
        }
        if let Some(wanted) = &saved.nodes {
            let nodes = common.nodes.iter().filter(|n| n.config.for_query);
            let (chosen, others): (Vec<_>, Vec<_>) = nodes.partition(|n| wanted.contains(&n.id));
            if chosen.is_empty() {
                self.wrong = Some("The nodes of this search are not there any more.".into());
                return;
            }
            cx.settings.pacs.nodes_left_out = others.iter().map(|n| n.id.0).collect();
            cx.services.ask(Request::SaveSettings);
        }
    }

    /// Stores what is in the form. Returns whether it could be read.
    pub fn keep(&mut self, keep: &Keep, common: &Common, cx: &FeatureContext) -> bool {
        self.wrong = None;
        let mut search = match self.form.read(None) {
            Ok(search) => search,
            Err(e) => {
                self.wrong = Some(e);
                return false;
            }
        };
        let days = self.form.relative();
        if days.is_some() {
            (search.date_from, search.date_to) = (None, None);
        }
        let saved = SavedSearch {
            name: keep.name.trim().into(),
            search,
            days: days.map(|d| d.from),
            until: days.and_then(|d| d.until),
            nodes: keep.nodes.then(|| self.nodes(common, cx)),
        };
        change(common, move |s| s.save_search(&saved));
        true
    }

    /// The list of searches that are kept.
    pub fn saved_menu(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        let mut chosen = None;
        let menu = ui.menu_button("Saved searches", |ui| {
            for one in &common.saved {
                if ui.button(&one.name).clicked() {
                    chosen = Some(one.clone());
                }
            }
            if !common.saved.is_empty() {
                ui.separator();
            }
            if ui.button("Save this search…").clicked() {
                self.saved.keep = Some(Keep::default());
                self.saved.remove = None;
            }
            if !common.saved.is_empty() {
                ui.menu_button("Remove", |ui| {
                    for one in &common.saved {
                        if ui.button(&one.name).clicked() {
                            self.saved.remove = Some(one.name.clone());
                            self.saved.keep = None;
                        }
                    }
                });
            }
        });
        if std::mem::take(&mut self.saved.show) {
            let id = egui::Popup::default_response_id(&menu.response);
            egui::Popup::open_id(ui.ctx(), id);
        }
        menu.response
            .widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, "Saved searches"));
        if let Some(chosen) = chosen {
            self.fill_in(&chosen, common, cx);
        }
    }

    /// Name for a search that is to be kept, or the question before one is removed.
    pub fn saved_ui(&mut self, ui: &mut Ui, common: &Common, cx: &FeatureContext) {
        if let Some(name) = self.saved.remove.clone() {
            let text = format!("Remove the saved search “{name}”?");
            match question(ui, &text, "Remove it") {
                Answered::Yes => {
                    self.saved.remove = None;
                    change(common, move |s| s.remove_saved(&name));
                }
                Answered::No => self.saved.remove = None,
                Answered::NotYet => {}
            }
        }
        let Some(mut keep) = self.saved.keep.take() else {
            return;
        };
        let name = keep.name.trim().to_lowercase();
        let there = common.saved.iter().any(|s| s.name.to_lowercase() == name);
        let (mut save, mut cancel) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            let response = field(
                ui,
                "Name of the saved search",
                &mut keep.name,
                200.0,
                "CT of today",
            );
            save = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let some = !self.nodes(common, cx).is_empty();
            let text = "Always ask the nodes that are chosen now";
            ui.vertical(|ui| {
                ui.add_space(theme::SMALL + 4.0);
                ui.horizontal(|ui| {
                    ui.add_enabled(some, egui::Checkbox::new(&mut keep.nodes, text));
                    let text = if there { "Replace" } else { "Save" };
                    save |= main_button(ui, text, !name.is_empty()).clicked();
                    cancel = button(ui, "Discard", true).clicked();
                });
            });
        });
        let done = save && !name.is_empty() && self.keep(&keep, common, cx);
        self.saved.keep = (!done && !cancel).then_some(keep);
    }
}

fn change(
    common: &Common,
    change: impl FnOnce(&PacsService) -> viewer_pacs::Result<()> + Send + 'static,
) {
    common.change("The saved searches were not changed", change);
    common.read_saved();
}

impl Common {
    pub(super) fn read_saved(&self) {
        self.link
            .ask(|service, post| match service.saved_searches() {
                Ok(saved) => post.send(Answer::Saved(saved)),
                Err(e) => {
                    let text = format!("The saved searches cannot be read: {e}.");
                    post.send(Answer::Trouble(text));
                }
            });
    }
}
