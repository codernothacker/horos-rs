//! Status and comments of the study, without going back to the list.

use super::menu::entry;
use super::{Answer, StudyView, ViewContext};
use crate::browser::dialog::{Asked, choose};
use crate::browser::{series_title, study_status};
use crate::look::search;
use crate::roi::Leaving;
use crate::tasks::{Bus, Message, Services};
use crate::theme;
use eframe::egui::{self, TextEdit, Ui};
use viewer_library::{Error, Library, SeriesId, StudyId, StudyStatus};

/// Of the study, its numbers 2 to 4, and of the series.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Texts {
    study: String,
    more: [String; 3],
    series: Option<(SeriesId, String, String)>,
}

/// While the comments are edited.
pub(super) struct Sheet {
    request: u64,
    /// As the library has them and as they are now.
    texts: Option<Result<[Texts; 2], String>>,
    focused: bool,
    /// They are being written.
    saving: bool,
    /// Why the last try did not write all of them.
    problem: Option<String>,
}

impl Sheet {
    /// Something would be lost without it.
    fn is_unsaved(&self) -> bool {
        self.saving || matches!(&self.texts, Some(Ok([before, now])) if before != now)
    }
}

/// The view is to be closed, and the sheet has something that is not saved.
pub(super) struct Held {
    leaving: Leaving,
    /// Nothing else holds it.
    alone: bool,
    /// The question was brought to the front.
    seen: bool,
}

fn read(library: &Library, study: StudyId, series: Option<SeriesId>) -> Result<Texts, Error> {
    let row = library.study(study)?.ok_or(Error::NotFound("study"))?;
    let all = library.series(study)?;
    let series = all.into_iter().find(|s| Some(s.id) == series);
    Ok(Texts {
        study: row.comment,
        more: row.more_comments,
        series: series.map(|s| (s.id, series_title(&s), s.comment)),
    })
}

/// Only what was changed, so that nothing is lost that somebody else wrote meanwhile. What is
/// written is in `before` from then on, so that another try goes on from there.
fn write(library: &Library, study: StudyId, before: &mut Texts, now: &Texts) -> Result<(), Error> {
    if before.study.trim() != now.study.trim() {
        library.set_study_comment(study, now.study.trim())?;
    }
    before.study.clone_from(&now.study);
    for (i, (before, now)) in before.more.iter_mut().zip(&now.more).enumerate() {
        if before.trim() != now.trim() {
            library.set_more_comment(study, i as u32 + 2, now.trim())?;
        }
        before.clone_from(now);
    }
    if let (Some(before), Some(now)) = (&mut before.series, &now.series) {
        if before.2.trim() != now.2.trim() {
            library.set_series_comment(now.0, now.2.trim())?;
        }
        before.2.clone_from(&now.2);
    }
    Ok(())
}

impl StudyView {
    pub fn study_status(&self) -> Option<StudyStatus> {
        self.row.as_ref().map(|r| r.status)
    }

    pub fn set_status(&mut self, status: StudyStatus, services: Services) {
        self.problem = None;
        let (view, study, library) = (self.id, self.study, services.library.clone());
        services.tasks.query(move |bus: &Bus| {
            let result = library.set_status(study, status);
            let result = result.map_err(|e| e.to_string());
            bus.send(Message::View(view, Answer::Status(status, result)));
        });
    }

    pub(super) fn status_written(&mut self, status: StudyStatus, result: Result<(), String>) {
        match result {
            Ok(()) => {
                if let Some(row) = &mut self.row {
                    row.status = status;
                }
            }
            Err(e) => self.problem = Some(format!("The status was not changed: {e}")),
        }
        self.library_changed = true;
    }

    /// Of the study, and of the series in the active tile.
    pub fn edit_comments(&mut self, services: Services) {
        if self.edits_comments() {
            return;
        }
        self.requests += 1;
        let (view, request, study) = (self.id, self.requests, self.study);
        self.comments = Some(Sheet {
            request,
            texts: None,
            focused: false,
            saving: false,
            problem: None,
        });
        let (series, library) = (self.tile_series(self.active), services.library.clone());
        services.tasks.query(move |bus: &Bus| {
            let texts = read(&library, study, series).map_err(|e| e.to_string());
            let answer = Answer::Comments(request, texts.map(Box::new));
            bus.send(Message::View(view, answer));
        });
    }

    pub(super) fn comments_arrived(&mut self, request: u64, texts: Result<Box<Texts>, String>) {
        if let Some(sheet) = self.comments.as_mut().filter(|s| s.request == request) {
            sheet.texts = Some(texts.map(|t| [(*t).clone(), *t]));
        }
    }

    /// The sheet waits for the user.
    pub fn edits_comments(&self) -> bool {
        let ready = |s: &Sheet| matches!(s.texts, Some(Ok(_)));
        self.comments.as_ref().is_some_and(ready)
    }

    #[cfg(test)]
    pub fn saves_comments(&self) -> bool {
        self.comments.as_ref().is_some_and(|s| s.saving)
    }

    /// They are only given up by the user.
    pub(crate) fn has_unsaved_comments(&self) -> bool {
        self.comments.as_ref().is_some_and(Sheet::is_unsaved)
    }

    /// The sheet stays with what was typed until all of it is in the library.
    fn save_comments(&mut self, services: Services) {
        let Some(sheet) = &mut self.comments else {
            return;
        };
        let Some(Ok([before, now])) = &sheet.texts else {
            return;
        };
        (sheet.saving, sheet.problem) = (true, None);
        let (mut before, now) = (before.clone(), now.clone());
        let (view, request, study) = (self.id, sheet.request, self.study);
        let library = services.library.clone();
        services.tasks.query(move |bus: &Bus| {
            let result = write(&library, study, &mut before, &now);
            let result = result.map_err(|e| e.to_string());
            let answer = Answer::Commented(request, Box::new(before), result);
            bus.send(Message::View(view, answer));
        });
    }

    pub(super) fn comments_written(
        &mut self,
        request: u64,
        stored: Texts,
        result: Result<(), String>,
    ) {
        self.library_changed = true;
        let Some(sheet) = self.comments.as_mut().filter(|s| s.request == request) else {
            return;
        };
        sheet.saving = false;
        match result {
            Ok(()) => self.comments = None,
            Err(e) => {
                sheet.problem = Some(format!("Not all comments were saved: {e}"));
                if let Some(Ok([before, _])) = &mut sheet.texts {
                    *before = stored;
                }
            }
        }
    }

    /// Whether nothing is lost when the view is closed. Otherwise it is being saved, or the
    /// user is asked.
    pub fn leave(&mut self, leaving: Leaving) -> bool {
        let alone = self.rois.leave(leaving);
        let held = self.has_unsaved_comments();
        self.held = held.then_some(Held {
            leaving,
            alone,
            seen: false,
        });
        alone && !held
    }

    /// `rois` is what they have been saved for.
    pub(super) fn leave_comments(&mut self, rois: Option<Leaving>) -> Option<Leaving> {
        let unsaved = self.has_unsaved_comments();
        let Some(held) = &mut self.held else {
            return rois;
        };
        held.alone |= rois.is_some();
        let leaving = held.leaving;
        if held.alone && !unsaved {
            self.held = None;
            return Some(leaving);
        }
        if !held.alone && !self.rois.is_leaving() {
            // The user has chosen to stay.
            (self.held, self.stays) = (None, true);
        }
        None
    }

    /// Once, when the user has to answer: its tab can be behind others.
    pub(crate) fn begins_to_ask(&mut self) -> bool {
        let held = self.held.as_mut().filter(|h| h.alone);
        held.is_some_and(|h| !std::mem::replace(&mut h.seen, true))
    }

    /// Once, when the user does not want to close it.
    pub(crate) fn stays(&mut self) -> bool {
        std::mem::take(&mut self.stays)
    }

    pub fn is_leaving(&self) -> bool {
        self.rois.is_leaving() || self.held.is_some()
    }

    /// Only the user can go on with closing it.
    pub fn asks(&self) -> bool {
        let saving = self.comments.as_ref().is_some_and(|s| s.saving);
        self.rois.asks() || self.held.as_ref().is_some_and(|h| h.alone) && !saving
    }

    /// What has to be answered before it can be closed.
    pub fn leaving_questions(&mut self, ui: &Ui, services: Services) {
        self.rois.leaving_question(ui);
        self.comment_sheet(ui, services);
    }

    pub(super) fn comment_sheet(&mut self, ui: &Ui, services: Services) {
        let leaving = self.held.as_ref().filter(|h| h.alone).map(|h| h.leaving);
        let Some(mut sheet) = self.comments.take() else {
            return;
        };
        let id = ui.scope_id().with("comments");
        let modal = egui::Modal::new(id).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.heading(match leaving {
                Some(_) => "The comments are not saved",
                None => "Comments",
            });
            match &mut sheet.texts {
                None => {
                    ui.colored_label(theme::DIM, "Reading the comments");
                }
                Some(Err(e)) => {
                    let text = format!("The comments cannot be read: {e}");
                    ui.colored_label(theme::ERROR, text);
                }
                Some(Ok([_, now])) => {
                    let first = ui.add_enabled_ui(!sheet.saving, |ui| fields(ui, now));
                    if !std::mem::replace(&mut sheet.focused, true) {
                        first.inner.request_focus();
                    }
                }
            }
            if let Some(problem) = &sheet.problem {
                ui.colored_label(theme::ERROR, problem);
            }
            ui.add_space(8.0);
            if sheet.saving {
                ui.colored_label(theme::DIM, "Saving the comments");
                return Choice::Open;
            }
            let save = match sheet.problem {
                Some(_) => "Try again",
                None => "Save",
            };
            if let Some(leaving) = leaving {
                return before_leaving(ui, save, leaving);
            }
            let ready = matches!(sheet.texts, Some(Ok(_)));
            match choose(ui, save, ready, false, &mut true) {
                Asked::Open => Choice::Open,
                Asked::Yes => Choice::Save,
                Asked::Cancel => Choice::GiveUp,
            }
        });
        let unsaved = sheet.is_unsaved();
        // A click beside it is easily made by mistake.
        let beside = modal.backdrop_response.clicked();
        let can_close = leaving.is_none() && !sheet.saving && !(beside && unsaved);
        let choice = match modal.inner {
            Choice::Open if can_close && modal.should_close() => Choice::GiveUp,
            choice => choice,
        };
        match choice {
            Choice::GiveUp => {}
            Choice::Save if !unsaved => {}
            _ => self.comments = Some(sheet),
        }
        match choice {
            Choice::Save => self.save_comments(services),
            Choice::Stay => (self.held, self.stays) = (None, true),
            Choice::Open | Choice::GiveUp => {}
        }
    }

    pub(super) fn note_entries(&mut self, ui: &mut Ui, cx: &ViewContext) {
        search::sub(ui, "Study Status", |ui| {
            for status in StudyStatus::ALL {
                let on = self.study_status() == Some(status);
                if ui.radio(on, study_status(status)).clicked() {
                    self.set_status(status, cx.services);
                }
            }
        });
        if entry(ui, "Comments\u{2026}", "comments") {
            self.edit_comments(cx.services);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Open,
    Save,
    /// Without what is not saved.
    GiveUp,
    /// The view is not closed.
    Stay,
}

fn before_leaving(ui: &mut Ui, save: &str, leaving: Leaving) -> Choice {
    let mut choice = Choice::Open;
    ui.horizontal(|ui| {
        if ui.button(save).clicked() {
            choice = Choice::Save;
        }
        if ui.button("Close without saving").clicked() {
            choice = Choice::GiveUp;
        }
        // The program has already ended other work.
        if leaving == Leaving::Tab && ui.button("Do not close").clicked() {
            choice = Choice::Stay;
        }
    });
    choice
}

/// Gives the first one.
fn fields(ui: &mut Ui, now: &mut Texts) -> egui::Response {
    let name = ui.label("Study");
    let edit = TextEdit::multiline(&mut now.study)
        .desired_rows(3)
        .desired_width(f32::INFINITY);
    let first = ui.add(edit).labelled_by(name.id);
    for (i, text) in now.more.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let name = ui.label(format!("Comments {}", i + 2));
            let edit = TextEdit::singleline(text).desired_width(f32::INFINITY);
            ui.add(edit).labelled_by(name.id);
        });
    }
    if let Some((_, title, text)) = &mut now.series {
        ui.add_space(6.0);
        let name = ui.label(format!("Series {title}"));
        let edit = TextEdit::multiline(text)
            .desired_rows(2)
            .desired_width(f32::INFINITY);
        ui.add(edit).labelled_by(name.id);
    }
    first
}
