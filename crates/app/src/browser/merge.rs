//! Merging studies, and taking them apart again. The library shows them as one and leaves the
//! files as they are. With different patients the question is another one: it shows them side
//! by side, and nothing is merged before the user has said that this is wanted.

use super::delete::Facts;
use super::dialog::{Asked, Dialog, choose, close};
use super::work::Done;
use super::{Browser, Request, dates, words};
use crate::theme;
use eframe::egui::{self, Button, Frame, Grid, RichText, ScrollArea, Ui};
use viewer_library::{Library, StudyId, StudyPart, StudyRow, display_name};

/// Which of the values that say whose a study is are not the same in all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unlike {
    pub name: bool,
    pub id: bool,
    pub birth_date: bool,
    pub sex: bool,
}

impl Unlike {
    /// As they are written: a missing one, or another way to write a name, is for the user to
    /// judge.
    pub fn of(studies: &[StudyRow]) -> Self {
        let unlike = |value: fn(&StudyRow) -> &str| {
            let mut all = studies.iter().map(|s| value(s).trim());
            let first = all.next();
            all.any(|v| Some(v) != first)
        };
        Self {
            name: unlike(|s| &s.patient_name),
            id: unlike(|s| &s.patient_id),
            birth_date: unlike(|s| &s.patient_birth_date),
            sex: unlike(|s| &s.patient_sex),
        }
    }

    pub fn any(self) -> bool {
        self != Self::default()
    }

    fn text(self) -> String {
        let all = [
            (self.name, "name"),
            (self.id, "ID"),
            (self.birth_date, "birth date"),
            (self.sex, "sex"),
        ];
        let all: Vec<&str> = all.iter().filter(|a| a.0).map(|a| a.1).collect();
        match all.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => all.concat(),
        }
    }
}

pub struct MergeDialog {
    /// In the order in which they were selected.
    order: Vec<StudyId>,
    /// `None` while they are being read.
    studies: Option<Result<Vec<StudyRow>, String>>,
    /// The one that the others go into.
    into: StudyId,
    /// The user has looked at the patients.
    decided: bool,
    focused: bool,
}

/// The values that are asked about: whose it is, and which one.
fn same_question(a: &StudyRow, b: &StudyRow) -> bool {
    let key = |s: &StudyRow| {
        [
            s.patient_name.clone(),
            s.patient_id.clone(),
            s.patient_birth_date.clone(),
            s.patient_sex.clone(),
        ]
    };
    a.id == b.id && key(a) == key(b) && a.merged_count == b.merged_count
}

fn or_none(text: String) -> String {
    match text.trim() {
        "" => "none".into(),
        _ => text,
    }
}

impl MergeDialog {
    pub fn agree(&mut self) {
        self.decided = true;
    }

    pub fn arrived(&mut self, facts: Result<Facts, String>) {
        // "Cancel" is at another place now, so it has to get the focus again.
        self.focused = false;
        self.studies = Some(facts.map(|f| {
            let mut studies = f.studies;
            studies.sort_by_key(|s| self.order.iter().position(|id| *id == s.id));
            studies
        }));
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Merge Selected Studies");
        let studies = match &self.studies {
            None => {
                ui.colored_label(theme::DIM, "Reading the studies");
                ui.add_space(8.0);
                return choose(ui, "Merge", false, false, &mut self.focused) == Asked::Cancel;
            }
            Some(Err(e)) => {
                ui.colored_label(theme::ERROR, format!("The studies cannot be read: {e}"));
                return close(ui, &mut self.focused);
            }
            Some(Ok(studies)) if studies.len() < 2 => {
                ui.label("There are no two studies to merge any more.");
                return close(ui, &mut self.focused);
            }
            Some(Ok(studies)) => studies,
        };
        let unlike = Unlike::of(studies);
        let mixed = studies.iter().any(|s| s.merged_patients);
        let warned = unlike.any() || mixed;
        if warned {
            let title = "These studies may be of different patients";
            ui.label(RichText::new(title).size(18.0).color(theme::WARN));
            let text = match unlike.any() {
                true => format!("Not the same: {}. Compare them here.", unlike.text()),
                false => "One of them has studies of several patients already.".into(),
            };
            ui.colored_label(theme::WARN, text);
            ui.add_space(4.0);
        }
        compare(ui, studies, unlike, &mut self.into);
        ui.add_space(6.0);
        let what = "The studies are shown as one, with the patient and the date of the one that \
                    is chosen above. The files stay as they are, and Merged Studies\u{2026} takes them \
                    apart again. Images that arrive later for any of them are found in it too.";
        ui.label(what);
        let out = "Sending and exporting hand on the original studies, each with its own patient \
                   and date. A new report names the patient of the chosen study.";
        ui.colored_label(theme::DIM, out);
        let locked = studies.iter().filter(|s| s.locked).count();
        if locked > 0 {
            let text = format!(
                "{} locked. Unlock them first.",
                match locked {
                    1 => "1 study is".to_owned(),
                    n => format!("{n} studies are"),
                }
            );
            ui.colored_label(theme::WARN, text);
        }
        if warned {
            ui.add_space(4.0);
            let text = "I have compared the patients, and these studies belong together";
            ui.checkbox(&mut self.decided, text);
        }
        ui.add_space(8.0);
        let yes = if warned {
            "Merge in spite of the differences".to_owned()
        } else {
            format!("Merge {}", words::studies(studies.len()))
        };
        let ready = locked == 0 && (!warned || self.decided);
        match choose(ui, &yes, ready, warned, &mut self.focused) {
            Asked::Yes => {
                list.merge(self.into, studies.clone());
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }
}

/// The studies beside each other, a column for each.
fn compare(ui: &mut Ui, studies: &[StudyRow], unlike: Unlike, into: &mut StudyId) {
    type Value = fn(&StudyRow) -> String;
    let rows: [(&str, bool, Value); 8] = [
        ("Patient name", unlike.name, |s| {
            or_none(display_name(&s.patient_name))
        }),
        ("Patient ID", unlike.id, |s| or_none(s.patient_id.clone())),
        ("Date of birth", unlike.birth_date, |s| {
            or_none(dates::day(&s.patient_birth_date))
        }),
        ("Sex", unlike.sex, |s| or_none(s.patient_sex.clone())),
        ("Study date", false, |s| {
            or_none(dates::at(&s.study_date, &s.study_time))
        }),
        ("Description", false, |s| or_none(s.description.clone())),
        ("Modality", false, |s| or_none(s.modalities.join(" "))),
        ("Images", false, |s| s.frame_count.to_string()),
    ];
    let height = (ui.ctx().content_rect().height() - 330.0).max(120.0);
    Frame::new()
        .fill(theme::WELL)
        .inner_margin(8)
        .show(ui, |ui| {
            ScrollArea::both()
                .id_salt("merge-compare")
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    Grid::new("merge-compare")
                        .spacing([18.0, 5.0])
                        .show(ui, |ui| {
                            ui.colored_label(theme::DIM, "Shown as");
                            for (n, study) in studies.iter().enumerate() {
                                ui.radio_value(into, study.id, format!("Study {}", n + 1));
                            }
                            ui.end_row();
                            for (title, differs, value) in rows {
                                ui.colored_label(theme::DIM, title);
                                for study in studies {
                                    let text = RichText::new(value(study));
                                    let text = match differs {
                                        true => text.color(theme::WARN).strong(),
                                        false => text,
                                    };
                                    ui.scope(|ui| {
                                        ui.set_max_width(230.0);
                                        ui.add(egui::Label::new(text).wrap());
                                    });
                                }
                                ui.end_row();
                            }
                        });
                });
        });
}

/// What was merged into a study.
pub struct PartsDialog {
    study: Box<StudyRow>,
    parts: Option<Result<Vec<StudyPart>, String>>,
    focused: bool,
}

impl PartsDialog {
    pub fn arrived(&mut self, parts: Result<Vec<StudyPart>, String>) {
        self.focused = false;
        self.parts = Some(parts);
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Merged Studies");
        ui.label("Shown as");
        ui.label(words::study(&self.study));
        ui.add_space(6.0);
        let mut out: Option<Vec<StudyId>> = None;
        match &self.parts {
            None => {
                ui.colored_label(theme::DIM, "Reading the studies");
            }
            Some(Err(e)) => {
                ui.colored_label(theme::ERROR, format!("The studies cannot be read: {e}"));
            }
            Some(Ok(parts)) => {
                let height = (ui.ctx().content_rect().height() - 300.0).clamp(100.0, 420.0);
                ScrollArea::vertical()
                    .id_salt("merged-parts")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for part in parts {
                            if self.part(ui, part, 0) {
                                out = Some(vec![part.study.id]);
                            }
                        }
                    });
                ui.add_space(4.0);
                let text = "Taken out, a study is again what it was. A status, comment, album or \
                            report that was added to the merged study stays with the one that it \
                            is shown as.";
                ui.colored_label(theme::DIM, text);
                if self.study.locked {
                    ui.colored_label(theme::WARN, "It is locked. Unlock it first.");
                }
                if parts.len() > 1
                    && ui
                        .add_enabled(!self.study.locked, Button::new("Take all apart"))
                        .clicked()
                {
                    out = Some(parts.iter().map(|p| p.study.id).collect());
                }
            }
        }
        if let Some(parts) = out {
            list.unmerge(self.study.id, parts);
            return true;
        }
        ui.add_space(8.0);
        close(ui, &mut self.focused)
    }

    fn part(&self, ui: &mut Ui, part: &StudyPart, depth: usize) -> bool {
        let mut out = false;
        Frame::new()
            .fill(theme::WELL)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let row = &part.study;
                ui.label(words::study(row));
                if row.patient_in_files != self.study.patient_in_files {
                    let who = match row.patient == self.study.patient {
                        true => "Joined with this patient, but its files say otherwise",
                        false => "Another patient",
                    };
                    let id = or_none(row.patient_id.trim().to_owned());
                    let born = or_none(dates::day(&row.patient_birth_date));
                    let text = format!("{who}: ID {id}, date of birth {born}");
                    ui.colored_label(theme::WARN, text);
                }
                if !row.comment.is_empty() {
                    ui.label(format!("Comment: {}", row.comment));
                }
                ui.horizontal(|ui| {
                    let images = words::images(row.frame_count.into(), row.image_count.into());
                    let text = format!("{images}, merged {}", words::time(part.merged));
                    ui.colored_label(theme::DIM, text);
                    if depth == 0 {
                        let button = Button::new("Take out");
                        out = ui.add_enabled(!self.study.locked, button).clicked();
                    }
                });
                for inside in &part.parts {
                    ui.indent(row.id, |ui| self.part(ui, inside, depth + 1));
                }
            });
        out
    }
}

impl Browser {
    pub fn ask_merge(&mut self) {
        let order = self.selected();
        let Some(first) = order.first().copied().filter(|_| order.len() > 1) else {
            return;
        };
        // The one that was selected last is where the user is looking.
        let into = self.selection.focus().map(|f| f.1);
        let into = into.filter(|s| order.contains(s)).unwrap_or(first);
        self.read_facts(order.clone(), Vec::new());
        self.dialog = Some(Dialog::Merge(MergeDialog {
            order,
            studies: None,
            into,
            decided: false,
            focused: false,
        }));
    }

    /// Of the study with the focus, when others were merged into it.
    pub fn merged(&self) -> Option<&StudyRow> {
        let (index, study) = self.selection.focus()?;
        let row = self.row(index).filter(|r| r.id == study)?;
        (row.merged_count > 0).then_some(row)
    }

    pub fn show_merged(&mut self) {
        let Some(row) = self.merged().cloned() else {
            return;
        };
        let (ticket, study) = (self.next_ticket(), row.id);
        self.long(move |library| Done::Parts {
            ticket,
            result: library.parts(study).map_err(|e| e.to_string()),
        });
        self.dialog = Some(Dialog::Parts(PartsDialog {
            study: Box::new(row),
            parts: None,
            focused: false,
        }));
    }

    fn merge(&mut self, into: StudyId, asked: Vec<StudyRow>) {
        self.change(move |library| Done::Merged {
            study: into,
            result: merge(library, into, &asked),
        });
    }

    /// All that was merged into it. For `--flow`.
    pub fn take_apart(&mut self, study: StudyId) {
        self.change(move |library| {
            let parts = library.parts(study).map_err(|e| e.to_string());
            let all = |p: Vec<StudyPart>| p.iter().map(|p| p.study.id).collect::<Vec<_>>();
            let result = parts.and_then(|p| library.unmerge(&all(p)).map_err(|e| e.to_string()));
            Done::Merged { study, result }
        });
    }

    fn unmerge(&mut self, study: StudyId, parts: Vec<StudyId>) {
        self.change(move |library| Done::Merged {
            study,
            result: library.unmerge(&parts).map_err(|e| e.to_string()),
        });
    }

    pub(super) fn merged_now(&mut self, study: StudyId, result: Result<(), String>) {
        match result {
            Ok(()) => self.outbox.push(Request::StudyChanged(study)),
            Err(e) => self.say(format!("Nothing was merged or taken apart: {e}"), true),
        }
        self.refresh();
    }
}

/// Only what the user has seen.
fn merge(library: &Library, into: StudyId, asked: &[StudyRow]) -> Result<(), String> {
    for study in asked {
        let now = library.study(study.id).map_err(|e| e.to_string())?;
        if !now.is_some_and(|now| same_question(study, &now)) {
            return Err("the studies have changed since the question. Please try again.".into());
        }
    }
    let others: Vec<StudyId> = asked.iter().map(|s| s.id).filter(|s| *s != into).collect();
    library
        .merge_studies(into, &others)
        .map_err(|e| e.to_string())
}
