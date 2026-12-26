//! Status and comments of the study, without going back to the list.

use super::menu::entry;
use super::{Answer, StudyView, ViewContext};
use crate::browser::dialog::{Asked, choose};
use crate::browser::{series_title, study_status};
use crate::look::search;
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
}

/// What was written to the library, for the error message.
#[derive(Clone, Copy, Debug)]
pub enum Noted {
    Status(StudyStatus),
    Comments,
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

/// Only what was changed, so that nothing is lost that somebody else wrote meanwhile.
fn write(library: &Library, study: StudyId, before: &Texts, now: &Texts) -> Result<(), Error> {
    if before.study.trim() != now.study.trim() {
        library.set_study_comment(study, now.study.trim())?;
    }
    for (i, (before, now)) in before.more.iter().zip(&now.more).enumerate() {
        if before.trim() != now.trim() {
            library.set_more_comment(study, i as u32 + 2, now.trim())?;
        }
    }
    if let (Some(before), Some(now)) = (&before.series, &now.series)
        && before.2.trim() != now.2.trim()
    {
        library.set_series_comment(now.0, now.2.trim())?;
    }
    Ok(())
}

impl StudyView {
    pub fn study_status(&self) -> Option<StudyStatus> {
        self.row.as_ref().map(|r| r.status)
    }

    pub fn set_status(&mut self, status: StudyStatus, services: Services) {
        let study = self.study;
        self.note(Noted::Status(status), services, move |library| {
            library.set_status(study, status)
        });
    }

    fn note(
        &mut self,
        what: Noted,
        services: Services,
        write: impl FnOnce(&Library) -> Result<(), Error> + Send + 'static,
    ) {
        self.problem = None;
        let (view, library) = (self.id, services.library.clone());
        services.tasks.query(move |bus: &Bus| {
            let result = write(&library).map_err(|e| e.to_string());
            bus.send(Message::View(view, Answer::Noted(what, result)));
        });
    }

    pub(super) fn noted(&mut self, what: Noted, result: Result<(), String>) {
        match (what, result) {
            (Noted::Status(status), Ok(())) => {
                if let Some(row) = &mut self.row {
                    row.status = status;
                }
            }
            (Noted::Comments, Ok(())) => {}
            (what, Err(e)) => {
                let what = match what {
                    Noted::Status(_) => "The status was not changed",
                    Noted::Comments => "Not all comments were saved",
                };
                self.problem = Some(format!("{what}: {e}"));
            }
        }
        self.library_changed = true;
    }

    /// Of the study, and of the series in the active tile.
    pub fn edit_comments(&mut self, services: Services) {
        self.requests += 1;
        let (view, request, study) = (self.id, self.requests, self.study);
        self.comments = Some(Sheet {
            request,
            texts: None,
            focused: false,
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

    pub(super) fn comment_sheet(&mut self, ui: &Ui, cx: &ViewContext) {
        let Some(mut sheet) = self.comments.take() else {
            return;
        };
        let id = ui.scope_id().with("comments");
        let modal = egui::Modal::new(id).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.heading("Comments");
            match &mut sheet.texts {
                None => {
                    ui.colored_label(theme::DIM, "Reading the comments");
                }
                Some(Err(e)) => {
                    let text = format!("The comments cannot be read: {e}");
                    ui.colored_label(theme::ERROR, text);
                }
                Some(Ok([_, now])) => {
                    let first = fields(ui, now);
                    if !std::mem::replace(&mut sheet.focused, true) {
                        first.request_focus();
                    }
                }
            }
            ui.add_space(8.0);
            let ready = matches!(sheet.texts, Some(Ok(_)));
            choose(ui, "Save", ready, false, &mut true)
        });
        let asked = match modal.inner {
            Asked::Open if modal.should_close() => Asked::Cancel,
            asked => asked,
        };
        match (asked, sheet.texts) {
            (Asked::Open, texts) => self.comments = Some(Sheet { texts, ..sheet }),
            (Asked::Yes, Some(Ok([before, now]))) if before != now => {
                let study = self.study;
                self.note(Noted::Comments, cx.services, move |library| {
                    write(library, study, &before, &now)
                });
            }
            _ => {}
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
