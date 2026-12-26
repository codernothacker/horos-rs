//! Patients that are one person although their files have different names or IDs. The library
//! lists them as one afterwards, and the files stay as they are. Nothing is joined before the
//! user has seen all names, IDs and birth dates and has said that they are one patient.

use super::dialog::{Asked, Dialog, choose};
use super::work::Done;
use super::{Browser, dates, words};
use crate::theme;
use eframe::egui::{Button, Frame, RichText, ScrollArea, Ui};
use viewer_library::{Library, PatientId, Spelling, StudyId, display_name};

/// Others that are proposed.
const MOST: usize = 8;
const YES: &str = "Treat as One Patient";

/// A patient with all names that the files of its studies have.
#[derive(Clone, Debug, PartialEq)]
struct Other {
    spellings: Vec<Spelling>,
    chosen: bool,
}

/// What the library knows about the patient of a study.
#[derive(Clone, Debug, PartialEq)]
pub struct Persons {
    own: Vec<Spelling>,
    others: Vec<Other>,
}

impl Persons {
    /// Of the first study. The patients of the other ones are chosen already.
    fn read(library: &Library, studies: &[StudyId]) -> viewer_library::Result<Self> {
        let Some(first) = studies.first() else {
            return Err(viewer_library::Error::NotFound("study"));
        };
        let own = library.spellings(*first)?;
        let mut others: Vec<Other> = Vec::new();
        let mut add = |mut spellings: Vec<Spelling>, chosen| {
            spellings.sort_by_key(|s| s.patient.0);
            let all = own.iter().chain(others.iter().flat_map(|o| &o.spellings));
            let known: Vec<PatientId> = all.map(|s| s.patient).collect();
            if !spellings.iter().any(|s| known.contains(&s.patient)) {
                others.push(Other { spellings, chosen });
            }
        };
        for study in &studies[1..] {
            add(library.spellings(*study)?, true);
        }
        for alike in library.alike_patients(*first, MOST)? {
            add(alike, false);
        }
        Ok(Self { own, others })
    }

    fn chosen(&self) -> Vec<&Spelling> {
        let chosen = self.others.iter().filter(|o| o.chosen);
        chosen.flat_map(|o| &o.spellings).collect()
    }

    /// What differs between those that would become one.
    fn unlike(&self) -> Vec<&'static str> {
        let all: Vec<&Spelling> = self.own.iter().chain(self.chosen()).collect();
        let differs = |value: fn(&Spelling) -> &str| {
            let mut values = all.iter().map(|s| value(s).trim());
            let first = values.next();
            values.any(|v| Some(v) != first)
        };
        let all = [
            ("birth date", differs(|s| &s.birth_date)),
            ("sex", differs(|s| &s.sex)),
            ("ID", differs(|s| &s.patient_id)),
        ];
        all.iter().filter(|a| a.1).map(|a| a.0).collect()
    }
}

pub struct PersonsDialog {
    /// `None` while they are being read.
    found: Option<Result<Persons, String>>,
    decided: bool,
    focused: bool,
}

impl PersonsDialog {
    pub fn arrived(&mut self, found: Result<Persons, String>) {
        self.focused = false;
        self.found = Some(found);
    }

    /// For `--flow`: the first one that is proposed, and that this is right.
    pub fn agree(&mut self) {
        if let Some(Ok(found)) = &mut self.found {
            if found.chosen().is_empty()
                && let Some(first) = found.others.first_mut()
            {
                first.chosen = true;
            }
            self.decided = true;
        }
    }

    pub fn is_read(&self) -> bool {
        matches!(self.found, Some(Ok(_)))
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("One Patient, Several Names");
        let found = match &mut self.found {
            None => {
                ui.colored_label(theme::DIM, "Reading the patients");
                ui.add_space(8.0);
                return choose(ui, YES, false, false, &mut self.focused) == Asked::Cancel;
            }
            Some(Err(e)) => {
                ui.colored_label(theme::ERROR, format!("The patients cannot be read: {e}"));
                return super::dialog::close(ui, &mut self.focused);
            }
            Some(Ok(found)) => found,
        };
        let named = |s: &Spelling| !(s.name.trim().is_empty() && s.patient_id.trim().is_empty());
        if !found.own.iter().all(named) {
            ui.label("This study has neither a name nor an ID, so nobody can say whose it is.");
            return super::dialog::close(ui, &mut self.focused);
        }
        found.others.retain(|o| o.spellings.iter().all(named));
        let height = (ui.ctx().content_rect().height() - 330.0).clamp(110.0, 520.0);
        let before = found.clone();
        let mut part = None;
        ScrollArea::vertical()
            .id_salt("persons")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.colored_label(theme::DIM, "This patient");
                let several = found.own.len() > 1;
                for own in &found.own {
                    well(ui, |ui| {
                        spelling(ui, own, None);
                        let button = Button::new("Separate");
                        if several && ui.add(button).clicked() {
                            part = Some(own.patient);
                        }
                    });
                }
                if found.others.is_empty() {
                    let text = "Nobody else has a similar name with the same ID or birth date. \
                                To join others, select a study of each in the table.";
                    ui.colored_label(theme::DIM, text);
                    return;
                }
                ui.add_space(6.0);
                ui.colored_label(theme::DIM, "Perhaps the same. Tick only who really is.");
                let first = found.own[0].clone();
                for other in &mut found.others {
                    well(ui, |ui| {
                        let names = other.spellings.iter().map(name);
                        let label = format!("Choose {}", names.collect::<Vec<_>>().join(", "));
                        let tick = ui.checkbox(&mut other.chosen, "");
                        tick.widget_info(|| {
                            let kind = eframe::egui::Role::CheckBox;
                            eframe::egui::WidgetInfo::selected(kind, true, other.chosen, &label)
                        });
                        ui.vertical(|ui| {
                            for one in &other.spellings {
                                spelling(ui, one, Some(&first));
                            }
                        });
                    });
                }
            });
        if before != *found {
            // The answer was for other patients.
            self.decided = false;
        }
        if let Some(patient) = part {
            list.part_patient(patient);
            return true;
        }
        let count = found.chosen().len();
        let unlike = found.unlike();
        if count > 0 {
            ui.add_space(4.0);
            if !unlike.is_empty() {
                let text = format!("Not the same: {}.", unlike.join(", "));
                ui.colored_label(theme::WARN, text);
            }
            let text = "I have compared them, and they are one patient";
            ui.checkbox(&mut self.decided, text);
        }
        ui.add_space(4.0);
        let text = "They become one entry with one history. The files stay as they are: each \
                    study keeps its own name and ID, also when it is sent, exported or \
                    anonymised. This window separates them again.";
        ui.colored_label(theme::DIM, text);
        ui.add_space(8.0);
        let ready = count > 0 && self.decided;
        match choose(ui, YES, ready, !unlike.is_empty(), &mut self.focused) {
            Asked::Yes => {
                let all = found.own.iter().chain(found.chosen());
                list.join_patients(all.map(|s| s.patient).collect());
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }
}

fn well(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(theme::WELL)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(add);
        });
}

fn name(s: &Spelling) -> String {
    match display_name(&s.name) {
        name if name.trim().is_empty() => "No name".into(),
        name => name,
    }
}

/// What is not as in `first` stands out.
fn spelling(ui: &mut Ui, s: &Spelling, first: Option<&Spelling>) {
    let or_none = |text: &str| match text.trim() {
        "" => "none".to_owned(),
        text => text.to_owned(),
    };
    let studies = words::studies(s.studies as usize);
    let same = |value: fn(&Spelling) -> &str| first.is_none_or(|f| value(f) == value(s));
    let day = or_none(&dates::day(&s.birth_date));
    ui.vertical(|ui| {
        ui.label(RichText::new(name(s)).strong());
        ui.horizontal(|ui| {
            for (text, same) in [
                (
                    format!("ID {}", or_none(&s.patient_id)),
                    same(|s| &s.patient_id),
                ),
                (format!("born {day}"), same(|s| &s.birth_date)),
                (format!("sex {}", or_none(&s.sex)), same(|s| &s.sex)),
                (studies, true),
            ] {
                let color = if same { theme::DIM } else { theme::WARN };
                ui.colored_label(color, text);
            }
        });
    });
}

impl Browser {
    /// About the patient of the study with the focus, and those of the others that are selected.
    pub fn ask_persons(&mut self) {
        let mut studies = self.selected();
        if let Some((_, focus)) = self.selection.focus() {
            studies.sort_by_key(|s| *s != focus);
        }
        if studies.is_empty() {
            return;
        }
        let ticket = self.next_ticket();
        self.long(move |library| Done::Persons {
            ticket,
            result: Persons::read(library, &studies).map_err(|e| e.to_string()),
        });
        self.dialog = Some(Dialog::Persons(PersonsDialog {
            found: None,
            decided: false,
            focused: false,
        }));
    }

    /// The question about patients is there with all that it asks about.
    pub fn persons_read(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Persons(d)) if d.is_read())
    }

    fn join_patients(&mut self, patients: Vec<PatientId>) {
        self.change(move |library| {
            Done::Joined(library.join_patients(&patients).map_err(|e| e.to_string()))
        });
    }

    fn part_patient(&mut self, patient: PatientId) {
        self.change(move |library| {
            Done::Joined(library.part_patient(patient).map_err(|e| e.to_string()))
        });
    }

    pub(super) fn joined_now(&mut self, result: Result<(), String>) {
        if let Err(e) = result {
            self.say(format!("The patients stay as they were: {e}"), true);
        }
        self.preview_due = true;
        self.refresh();
    }
}

#[cfg(test)]
mod tests;
