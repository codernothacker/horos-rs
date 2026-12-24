//! Finds studies that could be deleted to save space. Nothing is deleted by itself: the user
//! sets rules, sees the list, and confirms it.

use super::delete::Facts;
use super::dialog::{Asked, Dialog, choose, close, lines};
use super::settings::Clean;
use super::work::Done;
use super::{Browser, BrowserContext, Request, words};
use crate::theme;
use eframe::egui::{self, Ui};
use viewer_library::{CleanReason, StudyId, StudyRow};

/// A study that the rules allow to delete.
#[derive(Clone)]
pub struct Candidate {
    pub study: StudyRow,
    pub reason: CleanReason,
    pub bytes: u64,
    pub last_used: i64,
}

pub struct CleanDialog {
    rules: Clean,
    /// `None` before the list was asked for, and while it is being made.
    pub found: Option<Result<Vec<Candidate>, String>>,
    searching: bool,
    asking: bool,
    focused: bool,
}

/// Values for a rule that is switched on.
const DAYS: u32 = 365;
const GIGABYTES: u32 = 50;

impl CleanDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser, cx: &mut BrowserContext) -> bool {
        ui.heading("Clean up the library");
        ui.label(
            "Nothing is deleted by itself. Set rules, look at the list, and then decide. \
             Studies that are locked, in an album, added in the last 7 days, or have files that \
             need a decision are never in the list. Neither are older studies of a patient who \
             has a recent one.",
        );
        ui.add_space(4.0);
        let before = self.rules.clone();
        ui.add_enabled_ui(!self.asking, |ui| {
            let r = &mut self.rules;
            rule(
                ui,
                "The last examination is older than",
                "days",
                DAYS,
                &mut r.older_than_days,
            );
            rule(ui, "Not opened for", "days", DAYS, &mut r.unopened_for_days);
            rule(
                ui,
                "The longest unused, until this much is free:",
                "GB",
                GIGABYTES,
                &mut r.free_gigabytes,
            );
            if r.older_than_days.is_some() && r.unopened_for_days.is_some() {
                ui.colored_label(theme::DIM, "Both numbers of days have to be exceeded.");
            }
            ui.checkbox(&mut r.keep_commented, "Keep studies with a comment");
        });
        if self.rules != before {
            // The list belongs to the old rules.
            self.found = None;
            self.searching = false;
            list.next_ticket();
        }
        ui.add_space(4.0);
        if self.rules.is_off() {
            ui.colored_label(theme::DIM, "No rule is on, so nothing would be deleted.");
        }
        match &self.found {
            None if self.searching => {
                ui.colored_label(theme::DIM, "Looking for studies");
            }
            None => {}
            Some(Err(e)) => {
                ui.colored_label(theme::ERROR, format!("The list cannot be made: {e}"));
            }
            Some(Ok(found)) if found.is_empty() => {
                ui.label("By these rules nothing would be deleted.");
            }
            Some(Ok(found)) => {
                ui.strong(format!("Would be deleted: {}", total(found)));
                lines(ui, "candidates", 190.0, found, line);
            }
        }
        ui.add_space(8.0);
        if self.asking {
            return self.question(ui, list);
        }
        let mut ended = false;
        ui.horizontal_wrapped(|ui| {
            ended = close(ui, &mut self.focused);
            let ready = !self.rules.is_off() && !self.searching;
            let show = egui::Button::new("Show what would be deleted");
            if ui.add_enabled(ready, show).clicked() {
                self.searching = true;
                self.found = None;
                list.propose(self.rules.clone());
                if cx.settings.clean != self.rules {
                    cx.settings.clean = self.rules.clone();
                    cx.requests.push(Request::SaveSettings);
                }
            }
            if let Some(Ok(found)) = &self.found
                && !found.is_empty()
            {
                let text = format!("Delete these {}…", words::studies(found.len()));
                let delete = egui::Button::new(egui::RichText::new(text).color(theme::ERROR));
                if ui.add_enabled(list.deleting.is_none(), delete).clicked() {
                    self.asking = true;
                    self.focused = false;
                }
            }
        });
        self.searching &= self.found.is_none();
        ended
    }

    fn question(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        let Some(Ok(found)) = &self.found else {
            self.asking = false;
            return false;
        };
        ui.strong(format!("Delete the {} in this list?", total(found)));
        ui.label(
            "The copies in the library are deleted for good, not moved to a recycle bin. \
             Files outside the library folder are not touched.",
        );
        let yes = format!("Delete {}", words::studies(found.len()));
        match choose(ui, &yes, true, true, &mut self.focused) {
            Asked::Open => false,
            Asked::Cancel => {
                self.asking = false;
                false
            }
            Asked::Yes => {
                list.delete_found(self.rules.clone(), found.clone());
                true
            }
        }
    }
}

fn rule(ui: &mut Ui, text: &str, unit: &str, usual: u32, value: &mut Option<u32>) {
    ui.horizontal(|ui| {
        let mut on = value.is_some();
        if ui.checkbox(&mut on, text).changed() {
            *value = on.then_some(usual);
        }
        if let Some(n) = value {
            ui.add(egui::DragValue::new(n).range(1..=36_500));
            ui.label(unit);
        }
    });
}

fn total(found: &[Candidate]) -> String {
    let sum = |n: fn(&StudyRow) -> u32| found.iter().map(|c| u64::from(n(&c.study))).sum();
    let bytes = found.iter().map(|c| c.bytes).sum();
    format!(
        "{} with {}, {}",
        words::studies(found.len()),
        words::images(sum(|s| s.frame_count), sum(|s| s.image_count)),
        words::size(bytes)
    )
}

fn line(c: &Candidate) -> String {
    let why = match c.reason {
        CleanReason::Age => "old by the rules",
        CleanReason::FreeSpace => "for free space",
    };
    let (used, size) = (words::time(c.last_used), words::size(c.bytes));
    format!(
        "{}: {why}, last used {used}, {size}",
        words::study(&c.study)
    )
}

impl Browser {
    /// Shows the rules for cleaning up.
    pub fn clean_up(&mut self, rules: &Clean) {
        self.dialog = Some(Dialog::Clean(CleanDialog {
            rules: rules.clone(),
            found: None,
            searching: false,
            asking: false,
            focused: false,
        }));
    }

    /// Shows what these rules find.
    pub fn show_found(&mut self, rules: &Clean) {
        self.clean_up(rules);
        if let Some(Dialog::Clean(dialog)) = &mut self.dialog {
            dialog.searching = true;
        }
        self.propose(rules.clone());
    }

    /// Number of studies in the list of the clean-up.
    pub fn found(&self) -> Option<usize> {
        match &self.dialog {
            Some(Dialog::Clean(CleanDialog {
                found: Some(Ok(found)),
                ..
            })) => Some(found.len()),
            _ => None,
        }
    }

    fn propose(&mut self, rules: Clean) {
        let ticket = self.next_ticket();
        self.long(move |library| {
            let find = || {
                let proposed = library.propose_autoclean(&rules.policy())?;
                let ids: Vec<StudyId> = proposed.iter().map(|c| c.study).collect();
                let mut studies = Facts::read(library, &ids, &[])?
                    .studies
                    .into_iter()
                    .peekable();
                // In the same order, but one may have been deleted meanwhile.
                let found = proposed.into_iter().filter_map(|c| {
                    let study = studies.next_if(|s| s.id == c.study)?;
                    Some(Candidate {
                        study,
                        reason: c.reason,
                        bytes: c.bytes,
                        last_used: c.last_used,
                    })
                });
                Ok(found.collect())
            };
            Done::Proposed {
                ticket,
                result: find().map_err(|e: viewer_library::Error| e.to_string()),
            }
        });
    }
}
