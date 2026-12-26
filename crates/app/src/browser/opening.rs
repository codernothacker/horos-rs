//! Opening what is selected: one study, several at once, or two beside each other.

use super::dialog::{Asked, Dialog, choose};
use super::{Browser, BrowserContext, Request, words};
use crate::feature::{self, Command, Kind, QUERY_PATIENT};
use crate::look::search;
use crate::theme;
use eframe::egui::{Button, Ui};
use viewer_library::{StudyId, StudyRow};

/// So many are opened at once without a question. Each one is read and needs memory.
const AT_ONCE: usize = 4;

pub struct OpenDialog {
    studies: Vec<StudyId>,
    focused: bool,
}

impl OpenDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        let studies = words::studies(self.studies.len());
        ui.heading(format!("Open {studies}?"));
        ui.label("Each study gets a tab of its own, and its images are read into the memory.");
        ui.colored_label(theme::DIM, "Ctrl+A selects the whole list.");
        ui.add_space(8.0);
        let yes = format!("Open {studies}");
        match choose(ui, &yes, true, false, &mut self.focused) {
            Asked::Yes => {
                list.open_these(&self.studies);
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }
}

impl Browser {
    /// Everything that is selected, or the series whose line is. When the list is being read
    /// again it waits for the answer: until then nobody knows what is still selected.
    pub fn open_selection(&mut self) {
        if !self.settled() || self.locating || self.jump.waits() {
            self.opens = true;
            return;
        }
        self.opens = false;
        if let (Some(series), Some((_, study))) = (self.on_series, self.selection.focus()) {
            if !self.deletes(study) {
                let series = Some(series);
                self.outbox.push(Request::Open { study, series });
            }
            return;
        }
        let mut studies = self.selected();
        if studies.is_empty() {
            // The keys have moved there without selecting it.
            studies.extend(self.selection.focus().map(|f| f.1));
        }
        self.in_order_of_list(&mut studies);
        if studies.len() > AT_ONCE {
            let focused = false;
            self.dialog = Some(Dialog::Open(OpenDialog { studies, focused }));
        } else {
            self.open_these(&studies);
        }
    }

    /// What Enter has asked for while the list was being read.
    pub(super) fn go_on_opening(&mut self) {
        if self.opens
            && self.settled()
            && !self.locating
            && self.finding.is_none()
            && !self.jump.waits()
        {
            self.open_selection();
        }
    }

    /// The one with the focus ends in front.
    fn open_these(&mut self, studies: &[StudyId]) {
        let front = self.selection.focus().map(|f| f.1);
        let front = front.filter(|f| studies.contains(f) && studies.last() != Some(f));
        for study in studies.iter().copied().chain(front) {
            if !self.deletes(study) {
                let series = None;
                self.outbox.push(Request::Open { study, series });
            }
        }
    }

    fn in_order_of_list(&self, studies: &mut [StudyId]) {
        let places = self.loaded_places();
        studies.sort_by_key(|s| (places.get(s).copied().unwrap_or(u32::MAX), *s));
    }

    pub(super) fn known(&self, study: StudyId) -> Option<&StudyRow> {
        let mut rows = self.pages.values().flatten().chain(&self.history);
        rows.find(|r| r.id == study)
    }

    /// The newer one first, and the older one beside it. The viewer says when they may be of
    /// different patients.
    pub fn compare_selection(&mut self) {
        let [a, b] = self.selected()[..] else {
            return;
        };
        if self.deletes(a) || self.deletes(b) {
            return;
        }
        let taken = |s| self.known(s).map(|r| (&r.study_date, &r.study_time));
        let (first, second) = match taken(a) < taken(b) {
            true => (b, a),
            false => (a, b),
        };
        self.outbox.push(Request::Compare(first, second));
    }

    /// Asks other nodes for studies of the patient of this study.
    pub(super) fn query_entry(&self, ui: &mut Ui, studies: &[StudyId], cx: &BrowserContext) {
        let one = match studies {
            [one] => self.known(*one),
            _ => None,
        };
        let ask = ui.add_enabled(one.is_some(), Button::new(QUERY_PATIENT));
        let ask = ask.on_disabled_hover_text("Select one study");
        if let Some(row) = one.filter(|_| ask.clicked()) {
            let key = viewer_pacs::PatientKey {
                name: row.patient_name.clone(),
                id: row.patient_id.clone(),
                birth_date: row.patient_birth_date.clone(),
            };
            let command = Command::QueryPatient(key);
            cx.services.ask(feature::Request::To(Kind::Pacs, command));
        }
    }

    /// "Open" and "Compare" of the menus.
    pub(super) fn open_entries(&mut self, ui: &mut Ui, studies: &[StudyId]) {
        let text = match studies.len() {
            1 => "Open".to_owned(),
            n => format!("Open {}", words::studies(n)),
        };
        let open = Button::new(text).shortcut_text(search::key("Enter"));
        if ui.add(open).clicked() {
            // Also when the line of a series is selected: this menu is about studies.
            self.leave_series();
            self.open_selection();
        }
        let two = ui.add_enabled(studies.len() == 2, Button::new("Compare"));
        let two = two.on_disabled_hover_text("Select exactly two studies");
        let hint = "Opens both beside each other, the newer one first";
        if two.on_hover_text(hint).clicked() {
            self.compare_selection();
        }
    }
}
