//! Status, comments and locks.

use super::dialog::{Asked, Dialog, choose};
use super::{Browser, delete::Facts, words};
use crate::theme;
use eframe::egui::{self, Ui};
use viewer_library::{Error, Library, SeriesRow, StudyId, StudyStatus};

/// Comments that are edited.
pub enum Commented {
    Studies(Vec<StudyId>),
    Series(Box<SeriesRow>),
}

pub struct CommentDialog {
    target: Commented,
    text: String,
    /// The comments 2 to 4 of one study, as they were and as they are.
    more: Option<[[String; 3]; 2]>,
    /// `None` while the comments of the studies are being read.
    loaded: Option<Result<(), String>>,
    /// The studies have different ones.
    mixed: bool,
    /// The comment to write in, 1 to 4. Zero when it has the keys already.
    begin: u32,
}

impl CommentDialog {
    pub fn arrived(&mut self, facts: Result<Facts, String>) {
        self.loaded = Some(facts.map(|facts| {
            if let [one] = facts.studies.as_slice() {
                let more = one.more_comments.clone();
                self.more = Some([more.clone(), more]);
            }
            let mut comments = facts.studies.into_iter().map(|s| s.comment);
            self.text = comments.next().unwrap_or_default();
            self.mixed = comments.any(|c| c != self.text);
            if self.mixed {
                self.text.clear();
            }
        }));
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        let title = match &self.target {
            Commented::Studies(ids) if ids.len() == 1 => "Comment on the study".to_owned(),
            Commented::Studies(ids) => format!("Comment on {}", words::studies(ids.len())),
            Commented::Series(s) => format!("Comment on series {}", words::series(s)),
        };
        ui.heading(title);
        match &self.loaded {
            None => {
                ui.colored_label(theme::DIM, "Reading the comments");
            }
            Some(Err(e)) => {
                ui.colored_label(theme::ERROR, format!("The comments cannot be read: {e}"));
            }
            Some(Ok(())) => {
                if self.mixed {
                    let text = "These studies have different comments. Saving replaces them all.";
                    ui.colored_label(theme::WARN, text);
                }
                let edit = egui::TextEdit::multiline(&mut self.text)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY);
                let edit = ui.add(edit);
                let begin = std::mem::take(&mut self.begin);
                if begin == 1 {
                    edit.request_focus();
                }
                if let Some([_, now]) = &mut self.more {
                    for (i, text) in now.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            let name = ui.label(format!("Comments {}", i + 2));
                            // Its lines stay as they are.
                            let edit = match text.contains('\n') {
                                true => egui::TextEdit::multiline(text).desired_rows(2),
                                false => egui::TextEdit::singleline(text),
                            };
                            let edit = ui.add(edit.desired_width(f32::INFINITY));
                            if begin == i as u32 + 2 {
                                edit.request_focus();
                            }
                            edit.labelled_by(name.id);
                        });
                    }
                }
            }
        }
        ui.add_space(8.0);
        let ready = matches!(self.loaded, Some(Ok(())));
        match choose(ui, "Save", ready, false, &mut true) {
            Asked::Yes => {
                list.set_comment(&self.target, self.text.trim().to_owned());
                if let (Commented::Studies(ids), Some([before, now])) = (&self.target, &self.more) {
                    for (i, (before, now)) in before.iter().zip(now).enumerate() {
                        if before.trim() != now.trim() {
                            let (number, text) = (i as u32 + 2, now.trim().to_owned());
                            list.change_all("comment", ids.clone(), move |library, id| {
                                library.set_more_comment(id, number, &text)
                            });
                        }
                    }
                }
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }
}

impl Browser {
    pub fn set_status(&mut self, status: StudyStatus) {
        self.for_each("status", move |library, id| library.set_status(id, status));
    }

    /// Locked studies cannot be deleted.
    pub fn set_locked(&mut self, locked: bool) {
        self.for_each("lock", move |library, id| library.set_locked(id, locked));
    }

    /// Only this one, whatever is selected.
    pub(super) fn lock_one(&mut self, study: StudyId, locked: bool) {
        let change = move |library: &Library, id| library.set_locked(id, locked);
        self.change_all("lock", vec![study], change);
    }

    fn for_each(
        &mut self,
        what: &'static str,
        change: impl Fn(&Library, StudyId) -> Result<(), Error> + Send + 'static,
    ) {
        let ids = self.selected();
        self.change_all(what, ids, change);
    }

    /// Each study by itself, so that one that is gone does not hold up the others.
    pub(super) fn change_all(
        &mut self,
        what: &'static str,
        ids: Vec<StudyId>,
        change: impl Fn(&Library, StudyId) -> Result<(), Error> + Send + 'static,
    ) {
        if ids.is_empty() {
            return;
        }
        self.change(move |library| {
            let failed = ids.iter().filter_map(|id| change(library, *id).err());
            let failed: Vec<Error> = failed.collect();
            super::Done::Changed(failed.first().map(|e| {
                let (n, all) = (failed.len(), words::studies(ids.len()));
                format!("The {what} of {n} of {all} was not changed: {e}")
            }))
        });
    }

    pub fn edit_comment(&mut self) {
        self.edit_comment_from(1);
    }

    /// The dialog begins with this one of the comments of a study.
    pub(super) fn edit_comment_from(&mut self, begin: u32) {
        let ids = self.selected();
        if ids.is_empty() {
            return;
        }
        self.read_facts(ids.clone(), Vec::new());
        self.dialog = Some(Dialog::Comment(CommentDialog {
            target: Commented::Studies(ids),
            text: String::new(),
            loaded: None,
            mixed: false,
            more: None,
            begin,
        }));
    }

    pub(super) fn edit_series_comment(&mut self, series: SeriesRow) {
        self.dialog = Some(Dialog::Comment(CommentDialog {
            text: series.comment.clone(),
            target: Commented::Series(Box::new(series)),
            loaded: Some(Ok(())),
            mixed: false,
            more: None,
            begin: 1,
        }));
    }

    pub(super) fn set_comment(&mut self, target: &Commented, text: String) {
        match target {
            Commented::Studies(ids) => {
                self.change_all("comment", ids.clone(), move |library, id| {
                    library.set_study_comment(id, &text)
                });
            }
            Commented::Series(series) => {
                let id = series.id;
                self.change(move |library| {
                    let failed = library.set_series_comment(id, &text).err();
                    let text = |e| format!("The comment of the series was not changed: {e}");
                    super::Done::Changed(failed.map(text))
                });
            }
        }
    }
}
