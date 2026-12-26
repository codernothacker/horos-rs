//! The tab for the reports of a study: those that are being written, the way to the end, and
//! those that are finished.

use super::pages::Drawn;
use super::work::{Prepared, Ready, Shown};
use super::{Info, Settings, Wanted, dates};
use crate::pacs::widgets::{
    Answered, button, field, hint, main_button, page_look, part, question, title, warn,
};
use crate::theme;
use eframe::egui::{
    self, CollapsingHeader, Frame, Grid, Image, RichText, ScrollArea, Sense, TextureHandle,
    TextureOptions, Ui, vec2,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use viewer_library::{StudyId, StudyRow, display_name};
use viewer_report::{Compared, Found, State};

pub type Cancel = Arc<AtomicBool>;

/// The study, if it is still there, and its finished reports.
pub struct Reports {
    pub row: Option<Box<StudyRow>>,
    pub versions: Vec<Shown>,
    /// How many cannot be read.
    pub unreadable: usize,
}

/// From other threads, for one tab.
pub enum Step {
    Read(Result<Reports, String>),
    AskGoBack(String, u32),
    Picked(String, bool, Option<PathBuf>),
    /// With the file that the user has picked, if there is something to ask first.
    Prepared(Cancel, Result<Prepared, String>, Option<PathBuf>),
    Drawn(Arc<Vec<u8>>, Result<Drawn, String>),
    /// The number of the new version. The PDF comes back, for another try.
    Finished(Result<u32, String>, Ready),
}

struct Look {
    ready: Ready,
    title: String,
    picture: Option<Result<TextureHandle, String>>,
    page: usize,
    pages: usize,
    drawing: bool,
    /// The user has seen the PDF, here or in another program.
    seen: bool,
    /// The user has said that it belongs to this patient.
    sure: bool,
}

impl Look {
    fn may_finish(&self) -> bool {
        self.seen && (self.sure || self.ready.compared.agrees()) && !self.title.trim().is_empty()
    }
}

enum Stage {
    Making { office: bool },
    AskClosed,
    Look(Box<Look>),
    Writing { title: String },
}

struct Finishing {
    draft: String,
    stage: Stage,
    cancel: Cancel,
}

enum Question {
    Discard(String),
    GoBack(String, u32),
    /// The same, with a lock file.
    Closed(String, u32),
}

pub struct ReportPage {
    pub study: StudyId,
    row: Option<Box<StudyRow>>,
    read: bool,
    /// Answers that are on their way.
    pub reading: usize,
    pub versions: Vec<Shown>,
    unreadable: usize,
    pub creating: bool,
    pub notes: Vec<String>,
    pub error: Option<String>,
    /// Windows asks for a program for the document.
    pub asked: bool,
    /// A PDF that waits for an answer.
    pub picked: Option<PathBuf>,
    finishing: Option<Finishing>,
    question: Option<Question>,
    /// The only draft is wanted, see [`Settings::direct`].
    pub direct: bool,
    /// The version that was finished last.
    pub done: Option<u32>,
}

/// What the page needs from the feature.
pub struct More<'a> {
    pub drafts: &'a [Info],
    pub loaded: bool,
    pub bad: usize,
    pub has_office: bool,
    pub settings: &'a mut Settings,
}

fn small(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

/// A date and time as in DICOM.
fn made(made: &[String; 2]) -> String {
    let time = made[1].get(..4).filter(|t| t.is_ascii());
    let time = time.map(|t| format!(" {}:{}", &t[..2], &t[2..]));
    format!("{}{}", dates::of(&made[0]), time.unwrap_or_default())
}

impl ReportPage {
    #[cfg(test)]
    pub fn comment(&self) -> Option<&str> {
        self.row.as_ref().map(|r| r.comment.as_str())
    }

    pub fn new(study: StudyId) -> Self {
        Self {
            study,
            row: None,
            read: false,
            reading: 0,
            versions: Vec::new(),
            unreadable: 0,
            creating: false,
            notes: Vec::new(),
            error: None,
            asked: false,
            picked: None,
            finishing: None,
            question: None,
            direct: false,
            done: None,
        }
    }

    pub fn uid(&self) -> Option<String> {
        self.row.as_ref()?.study_instance_uid.clone()
    }

    fn look(&self) -> Option<&Look> {
        match &self.finishing.as_ref()?.stage {
            Stage::Look(look) => Some(look),
            _ => None,
        }
    }

    fn look_mut(&mut self) -> Option<&mut Look> {
        match &mut self.finishing.as_mut()?.stage {
            Stage::Look(look) => Some(look),
            _ => None,
        }
    }

    pub fn pdf(&self) -> Option<Arc<Vec<u8>>> {
        self.look().map(|l| Arc::clone(&l.ready.pdf))
    }

    /// The page of the PDF that is shown, from 0.
    pub fn page(&self) -> Option<usize> {
        self.look().map(|l| l.page)
    }

    /// Whether the PDF names the patient of the study.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn compared(&self) -> Option<Compared> {
        self.look().map(|l| l.ready.compared)
    }

    pub fn may_finish(&self) -> bool {
        self.look().is_some_and(Look::may_finish)
    }

    pub fn was_shown(&mut self) {
        if let Some(look) = self.look_mut() {
            look.seen = true;
        }
    }

    /// Something runs for the end of a report. Stops what ran before.
    pub fn begin(&mut self, draft: &str, picked: bool) -> Cancel {
        self.cancel();
        self.done = None;
        let cancel = Cancel::default();
        self.finishing = Some(Finishing {
            draft: draft.to_owned(),
            stage: Stage::Making { office: !picked },
            cancel: Arc::clone(&cancel),
        });
        cancel
    }

    /// Stops LibreOffice. What is on its way to the library goes on.
    pub fn cancel(&self) {
        if let Some(finishing) = &self.finishing {
            finishing.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The user has pressed the button at the end. `None` when that is not possible.
    pub fn write(&mut self) -> Option<(String, Ready, String)> {
        if !self.may_finish() {
            return None;
        }
        self.picked = None;
        let finishing = self.finishing.as_mut()?;
        let stage = Stage::Writing {
            title: String::new(),
        };
        let Stage::Look(look) = std::mem::replace(&mut finishing.stage, stage) else {
            return None;
        };
        let Look { ready, title, .. } = *look;
        finishing.stage = Stage::Writing {
            title: title.clone(),
        };
        Some((finishing.draft.clone(), ready, title))
    }

    fn look_at(&mut self, ready: Ready, title: String) {
        if let Some(finishing) = &mut self.finishing {
            finishing.stage = Stage::Look(Box::new(Look {
                ready,
                title,
                picture: None,
                page: 0,
                pages: 0,
                drawing: true,
                seen: false,
                sure: false,
            }));
        }
    }

    /// Returns whether the first page of a PDF is to be drawn.
    pub fn receive(&mut self, step: Step, ctx: &egui::Context) -> bool {
        match step {
            Step::Read(Ok(read)) => {
                self.reading = self.reading.saturating_sub(1);
                self.read = true;
                self.row = read.row;
                (self.versions, self.unreadable) = (read.versions, read.unreadable);
            }
            Step::Read(Err(e)) => {
                self.reading = self.reading.saturating_sub(1);
                self.read = true;
                self.error = Some(e);
            }
            Step::AskGoBack(draft, copy) => {
                self.question = Some(Question::Closed(draft, copy));
            }
            // Dealt with before, unless the user has cancelled.
            Step::Picked(..) => {}
            Step::Prepared(cancel, prepared, file) => {
                let current = self.finishing.as_ref();
                if !current.is_some_and(|f| Arc::ptr_eq(&f.cancel, &cancel)) {
                    return false;
                }
                match prepared {
                    Ok(Prepared::Ready(ready)) => {
                        self.look_at(ready, "Report".into());
                        return true;
                    }
                    Ok(Prepared::AskClosed) => {
                        self.picked = file;
                        if let Some(finishing) = &mut self.finishing {
                            finishing.stage = Stage::AskClosed;
                        }
                    }
                    Err(e) => {
                        self.finishing = None;
                        self.error = Some(e);
                    }
                }
            }
            Step::Drawn(pdf, drawn) => {
                let Some(look) = self.look_mut() else {
                    return false;
                };
                if !Arc::ptr_eq(&look.ready.pdf, &pdf) {
                    return false;
                }
                look.drawing = false;
                look.picture = Some(match drawn {
                    Ok(drawn) => {
                        (look.page, look.pages) = (drawn.page, drawn.pages);
                        look.seen = true;
                        // Names in the memory of the graphics device say nothing about anybody.
                        let options = TextureOptions::LINEAR;
                        Ok(ctx.load_texture("report-page", drawn.picture, options))
                    }
                    Err(e) => Err(e),
                });
            }
            Step::Finished(Ok(number), _) => {
                self.finishing = None;
                self.done = Some(number);
            }
            Step::Finished(Err(e), ready) => {
                let title = match self.finishing.as_ref().map(|f| &f.stage) {
                    Some(Stage::Writing { title }) => title.clone(),
                    _ => "Report".into(),
                };
                self.look_at(ready, title);
                self.error = Some(e);
                return true;
            }
        }
        false
    }

    pub fn settled(&self) -> bool {
        let busy = match self.finishing.as_ref().map(|f| &f.stage) {
            Some(Stage::Making { .. } | Stage::Writing { .. }) => true,
            Some(Stage::Look(look)) => look.drawing,
            _ => false,
        };
        self.read && self.reading == 0 && !self.creating && !busy
    }

    /// Without patient data.
    pub fn state(&self) -> String {
        let stage = match self.finishing.as_ref().map(|f| &f.stage) {
            _ if self.creating => "making a draft",
            Some(Stage::Making { .. }) => "making the PDF",
            Some(Stage::AskClosed) => "asks whether it is closed",
            Some(Stage::Look(_)) => "shows the PDF",
            Some(Stage::Writing { .. }) => "writing",
            None => "idle",
        };
        format!("{stage}, {} finished", self.reports().count())
    }

    pub fn ui(&mut self, ui: &mut Ui, more: More) -> Vec<Wanted> {
        let mut wanted = Vec::new();
        let ground = Frame::new().fill(crate::look::GROUND).inner_margin(16);
        ground.show(ui, |ui| {
            page_look(ui);
            ui.set_min_size(ui.available_size());
            let Some(row) = self.row.clone() else {
                let (title, why) = match (&self.error, self.read) {
                    (Some(e), _) => ("The study cannot be read", e.as_str()),
                    (None, true) => ("The study is not in the library any more", ""),
                    (None, false) => ("Reading the study", ""),
                };
                theme::notice(ui, ui.max_rect(), title, why, theme::DIM);
                return;
            };
            ScrollArea::vertical()
                .id_salt("reports")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    who(ui, &row);
                    ui.add_space(8.0);
                    if let Some(e) = &self.error {
                        ui.colored_label(theme::ERROR, e);
                    } else if self.asked {
                        ui.colored_label(theme::TEXT, crate::shell::ASKS);
                    }
                    for note in &self.notes {
                        warn(ui, note);
                    }
                    if self.finishing.is_some() {
                        part().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.finishing_ui(ui, &row, &more, &mut wanted);
                        });
                    } else {
                        self.lists(ui, &row, more, &mut wanted);
                    }
                });
        });
        wanted
    }

    fn lists(&mut self, ui: &mut Ui, row: &StudyRow, more: More, wanted: &mut Vec<Wanted>) {
        if let Some(number) = self.done {
            let text = format!("Version {number} is finished and in the library.");
            ui.colored_label(theme::TEXT, text);
        }
        let whole = |ui: &mut Ui| ui.set_width(ui.available_width());
        part().show(ui, |ui| {
            whole(ui);
            self.being_written(ui, &more, wanted);
        });
        ui.add_space(4.0);
        let settings = more.settings;
        let possible = more.loaded && !self.creating && row.study_instance_uid.is_some();
        part().show(ui, |ui| {
            whole(ui);
            new_report(ui, row, settings, possible, wanted);
        });
        ui.add_space(4.0);
        part().show(ui, |ui| {
            whole(ui);
            self.finished(ui, more.drafts, more.loaded, possible, wanted);
        });
    }

    fn being_written(&mut self, ui: &mut Ui, more: &More, wanted: &mut Vec<Wanted>) {
        title(ui, "Being written");
        if !more.loaded {
            hint(ui, "Looking for drafts");
        } else if more.drafts.is_empty() {
            hint(ui, "There is no draft for this study.");
        }
        if more.bad > 0 {
            warn(
                ui,
                "Some drafts in the library folder cannot be read. They stay as they are.",
            );
        }
        for draft in more.drafts {
            self.draft(ui, draft, more.has_office, wanted);
        }
    }
    fn draft(&mut self, ui: &mut Ui, draft: &Info, has_office: bool, wanted: &mut Vec<Wanted>) {
        let id = &draft.id;
        let ground = Frame::new().fill(crate::look::hovered()).inner_margin(12);
        let ground = ground.corner_radius(crate::look::radius(12.0));
        ground.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let begun = dates::moment(draft.created);
            let copies = draft.kept.len();
            let states = if copies == 1 { "state" } else { "states" };
            ui.label(format!(
                "Report {id}, begun {begun}, {copies} saved {states}"
            ));
            match &draft.state {
                State::Changing => hint(ui, "It is being saved."),
                State::Kept(kept) if !kept.whole => warn(
                    ui,
                    "What was saved last cannot be read as a document. Save it again as ODT, or \
                     go back to an earlier state.",
                ),
                State::Kept(_) if !draft.open => {
                    hint(
                        ui,
                        "Finished. When it is changed and saved, it is a new draft.",
                    );
                }
                State::Kept(_) => hint(ui, "What was saved is kept."),
                State::Missing => warn(
                    ui,
                    "The document is not where it was. Go back to a saved state.",
                ),
                State::Trouble(why) => warn(ui, &format!("The document is not kept: {why}")),
            }
            ui.horizontal_wrapped(|ui| {
                if button(ui, "Edit", true).clicked() {
                    wanted.push(Wanted::Edit(id.clone()));
                }
                let draft = id.clone();
                let is_closed = false;
                if button(ui, "Finish…", has_office && !self.creating).clicked() {
                    wanted.push(Wanted::Convert { draft, is_closed });
                } else if button(ui, "Finish with a PDF of yours…", true).clicked() {
                    wanted.push(Wanted::Pick { draft, is_closed });
                }
                if button(ui, "Discard…", true).clicked() {
                    self.question = Some(Question::Discard(id.clone()));
                }
            });
            if !has_office {
                hint(
                    ui,
                    "LibreOffice is not installed. Save the document as PDF in your program, and \
                     finish the report with that file.",
                );
            }
            CollapsingHeader::new("Saved states")
                .id_salt(("states", id))
                .show(ui, |ui| {
                    for kept in draft.kept.iter().rev() {
                        ui.horizontal(|ui| {
                            let time = kept.path.metadata().and_then(|m| m.modified()).ok();
                            let time =
                                time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                            let time =
                                time.map_or_else(String::new, |t| dates::moment(t.as_secs()));
                            ui.label(format!("{}. {time}", kept.number));
                            if !kept.whole {
                                small(ui, "Cannot be read as a document");
                            } else if button(ui, "Go back to this", true).clicked() {
                                self.question = Some(Question::GoBack(id.clone(), kept.number));
                            }
                        });
                    }
                });
            self.ask(ui, id, wanted);
        });
    }

    fn ask(&mut self, ui: &mut Ui, id: &str, wanted: &mut Vec<Wanted>) {
        let (text, yes, wish) = match &self.question {
            Some(Question::Discard(draft)) if draft == id => (
                "Discard this report? It is moved to the folder \"discarded\" beside the drafts."
                    .to_owned(),
                "Discard",
                Wanted::Discard(draft.clone()),
            ),
            Some(Question::GoBack(draft, copy)) if draft == id => (
                format!("Make state {copy} the document again? What it is now stays as a state."),
                "Go back",
                Wanted::GoBack {
                    draft: draft.clone(),
                    copy: *copy,
                    is_closed: false,
                },
            ),
            Some(Question::Closed(draft, copy)) if draft == id => (
                CLOSED.to_owned(),
                "It is closed",
                Wanted::GoBack {
                    draft: draft.clone(),
                    copy: *copy,
                    is_closed: true,
                },
            ),
            _ => return,
        };
        match question(ui, &text, yes) {
            Answered::NotYet => return,
            Answered::No => {}
            Answered::Yes => wanted.push(wish),
        }
        self.question = None;
    }

    fn finished(
        &mut self,
        ui: &mut Ui,
        drafts: &[Info],
        loaded: bool,
        possible: bool,
        wanted: &mut Vec<Wanted>,
    ) {
        title(ui, "Finished");
        if self.reports().next().is_none() {
            hint(ui, "There is no finished report.");
        } else {
            hint(ui, "They are never changed, and none of them is signed.");
        }
        if self.unreadable > 0 {
            warn(ui, "Some documents of the study cannot be read.");
        }
        for shown in self.reports() {
            let version = &shown.version;
            let uid = &version.object.sop_instance_uid;
            ui.horizontal_wrapped(|ui| {
                let number = version
                    .number
                    .map_or_else(String::new, |n| format!("Version {n}, "));
                let name = match version.title.is_empty() {
                    true => "Document",
                    false => version.title.as_str(),
                };
                let text = format!("{name}, {number}{}", made(&version.made));
                if shown.replaced {
                    ui.colored_label(theme::DIM, format!("{text}, replaced by a later one"));
                } else {
                    ui.label(text);
                }
                // Before that, the folder for the copy is being emptied.
                if button(ui, "Open", loaded).clicked() {
                    wanted.push(Wanted::Open(shown.path.clone()));
                }
                let written = |d: &Info| d.finished.iter().any(|f| f.uid == *uid);
                if version.ours && !shown.replaced && !drafts.iter().any(written) {
                    let new = button(ui, "New version…", possible);
                    let text = "Begins a new document. The text of this one is not here.";
                    if new.on_hover_text(text).clicked() {
                        let replaces = vec![uid.clone()];
                        wanted.push(Wanted::New { replaces });
                    }
                }
            });
        }
        let mut documents = self.versions.iter().filter(|s| s.is_document()).peekable();
        if documents.peek().is_none() {
            return;
        }
        title(ui, "Documents from elsewhere");
        hint(
            ui,
            "They were imported or received with the study, and are no reports of this program.",
        );
        for shown in documents {
            ui.horizontal_wrapped(|ui| {
                let name = match shown.version.title.as_str() {
                    "" => "Document",
                    title => title,
                };
                let made = made(&shown.version.made);
                ui.label(match made.as_str() {
                    "" => name.to_owned(),
                    made => format!("{name}, {made}"),
                });
                if button(ui, "Open", loaded).clicked() {
                    wanted.push(Wanted::Open(shown.path.clone()));
                }
            });
        }
    }

    /// Without the documents that were brought along.
    fn reports(&self) -> impl Iterator<Item = &Shown> {
        self.versions.iter().filter(|s| !s.is_document())
    }

    fn finishing_ui(&mut self, ui: &mut Ui, row: &StudyRow, more: &More, wanted: &mut Vec<Wanted>) {
        let picked = self.picked.is_some();
        let Some(finishing) = &mut self.finishing else {
            return;
        };
        let id = finishing.draft.clone();
        let mut over = false;
        match &mut finishing.stage {
            Stage::Making { office } => {
                let text = match office {
                    true => "LibreOffice makes the PDF",
                    false => "Reading the PDF",
                };
                ui.label(text);
                theme::progress(ui, 220.0, None);
                over = button(ui, "Cancel", true).clicked();
            }
            Stage::AskClosed => match question(ui, CLOSED, "It is closed") {
                Answered::NotYet => {}
                Answered::No => over = true,
                Answered::Yes => wanted.push(match picked {
                    true => Wanted::Pick {
                        draft: id,
                        is_closed: true,
                    },
                    false => Wanted::Convert {
                        draft: id,
                        is_closed: true,
                    },
                }),
            },
            Stage::Writing { .. } => {
                ui.label("Writing the report into the library");
                theme::progress(ui, 220.0, None);
            }
            Stage::Look(look) => {
                let draft = more.drafts.iter().find(|d| d.id == id);
                let last = draft.and_then(|d| d.kept.last()).map_or(0, |k| k.number);
                over = look.ui(ui, row, last, wanted);
            }
        }
        if over {
            self.cancel();
            self.finishing = None;
            self.picked = None;
        }
    }
}

const CLOSED: &str = "There is a lock file, so the document may still be open in another program. \
                      Is it saved and closed?";

const OURS: &str = "The one of this program";

/// With its folder where another one has the same name.
fn template_name(path: &Path, all: &[PathBuf]) -> String {
    let same = all.iter().filter(|t| t.file_name() == path.file_name());
    match path.file_name() {
        Some(name) if same.count() < 2 => name.to_string_lossy().into_owned(),
        _ => path.display().to_string(),
    }
}

/// What a new one gets, and the button for it.
fn new_report(
    ui: &mut Ui,
    row: &StudyRow,
    settings: &mut Settings,
    possible: bool,
    wanted: &mut Vec<Wanted>,
) {
    title(ui, "New report");
    let before = settings.clone();
    ui.checkbox(
        &mut settings.measurements,
        "Table with the saved measurements",
    );
    ui.checkbox(&mut settings.key_images, "Key images with the saved ROIs");
    ui.add_enabled_ui(settings.key_images, |ui| {
        let text = "Names of the ROIs and texts on the key images";
        ui.checkbox(&mut settings.names, text);
    });
    // One that was chosen before there was a list.
    if let Some(one) = &settings.template
        && !settings.templates.contains(one)
    {
        settings.templates.push(one.clone());
    }
    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Template");
        let name = |t: &Option<PathBuf>| match t {
            None => OURS.to_owned(),
            Some(path) => template_name(path, &settings.templates),
        };
        let mut chosen = settings.template.clone();
        egui::ComboBox::from_id_salt("template")
            .selected_text(name(&chosen))
            .width(220.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, None, OURS);
                for path in &settings.templates {
                    let this = Some(path.clone());
                    let text = name(&this);
                    ui.selectable_value(&mut chosen, this, text);
                }
            })
            .response
            .labelled_by(label.id);
        settings.template = chosen;
        if button(ui, "Add a template…", true).clicked() {
            wanted.push(Wanted::Template);
        }
        if let Some(one) = settings.template.clone()
            && button(ui, "Take it off the list", true)
                .on_hover_text("The file stays where it is.")
                .clicked()
        {
            settings.templates.retain(|t| *t != one);
            settings.template = None;
        }
    });
    if *settings != before {
        wanted.push(Wanted::SaveSettings);
    }
    if main_button(ui, "New report", possible).clicked() {
        let replaces = Vec::new();
        wanted.push(Wanted::New { replaces });
    }
    if row.study_instance_uid.is_none() {
        hint(
            ui,
            "The images have no Study Instance UID, so no report can belong to them.",
        );
    }
}

fn who(ui: &mut Ui, row: &StudyRow) {
    let name = match display_name(&row.patient_name) {
        name if name.is_empty() => "No name".to_owned(),
        name => name,
    };
    ui.heading(name);
    let mut parts = vec![
        format!("ID {}", row.patient_id),
        format!("Born {}", dates::of(&row.patient_birth_date)),
        format!("Study of {}", dates::of(&row.study_date)),
    ];
    if !row.description.is_empty() {
        parts.push(row.description.clone());
    }
    ui.label(parts.join("     "));
}

impl Look {
    /// Returns whether the user has cancelled.
    fn ui(&mut self, ui: &mut Ui, row: &StudyRow, last: u32, wanted: &mut Vec<Wanted>) -> bool {
        let mut over = false;
        let side = 330.0;
        let width = (ui.available_width() - side - 16.0).clamp(200.0, 900.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                self.picture(ui, width, wanted);
            });
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.set_width(side.min(ui.available_width()));
                over = self.beside(ui, row, last, wanted);
            });
        });
        over
    }

    fn picture(&mut self, ui: &mut Ui, width: f32, wanted: &mut Vec<Wanted>) {
        match &self.picture {
            None => {
                ui.label("Drawing the page");
            }
            Some(Err(why)) => {
                warn(ui, why);
                ui.label("Open the PDF in your program and look at it there.");
            }
            Some(Ok(texture)) => {
                let size = texture.resolution_vec2();
                let image = Image::new((texture.id(), size * (width / size.x)));
                let shown = ui.add(image.sense(Sense::hover()));
                let text = format!("Page {} of the report", self.page + 1);
                shown.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Image, true, text.as_str())
                });
            }
        }
        if self.pages > 1 {
            ui.horizontal(|ui| {
                let free = !self.drawing;
                let mut go = |page| {
                    wanted.push(Wanted::Page(page));
                };
                let (page, pages) = (self.page, self.pages);
                if button(ui, "Previous page", free && page > 0).clicked() {
                    go(page - 1);
                    self.drawing = true;
                }
                ui.label(format!("{} of {pages}", page + 1));
                if button(ui, "Next page", free && page + 1 < pages).clicked() {
                    go(page + 1);
                    self.drawing = true;
                }
            });
        }
    }

    fn beside(&mut self, ui: &mut Ui, row: &StudyRow, last: u32, wanted: &mut Vec<Wanted>) -> bool {
        title(ui, "Is this the report of this study?");
        Grid::new("who")
            .num_columns(2)
            .spacing(vec2(12.0, 6.0))
            .show(ui, |ui| {
                let name = display_name(&row.patient_name);
                for (what, value) in [
                    ("Name", name),
                    ("ID", row.patient_id.clone()),
                    ("Study date", dates::of(&row.study_date)),
                ] {
                    ui.colored_label(theme::DIM, what);
                    ui.label(RichText::new(value).size(16.0).strong());
                    ui.end_row();
                }
            });
        ui.add_space(6.0);
        for text in differences(&self.ready.compared) {
            warn(ui, &text);
        }
        if self.ready.compared.agrees() {
            hint(ui, "Name and ID are in the text of the PDF.");
        } else {
            let text = "I have compared the PDF with the study. It is the right patient.";
            ui.checkbox(&mut self.sure, text);
        }
        match self.ready.changed {
            0 => {}
            n => {
                let are = if n == 1 { "ROI is" } else { "ROIs are" };
                warn(
                    ui,
                    &format!(
                        "{n} saved {are} not as when this report was begun. Table and key images \
                         have the earlier state, unless you have changed them."
                    ),
                );
            }
        }
        if last > self.ready.copy {
            warn(
                ui,
                "The document was saved again since. This PDF does not have these changes.",
            );
        }
        if button(ui, "Open the PDF in another program", true).clicked() {
            wanted.push(Wanted::ShowPdf);
        }
        ui.add_space(6.0);
        field(ui, "Title in the library", &mut self.title, 220.0, "Report");
        hint(
            ui,
            "A finished report cannot be changed, only replaced by a new version that names it. \
             It has no electronic signature, and says so.",
        );
        ui.add_space(6.0);
        let mut over = false;
        ui.horizontal(|ui| {
            over = button(ui, "Cancel", true).clicked();
            if main_button(ui, "Finish the report", self.may_finish()).clicked() {
                wanted.push(Wanted::Finish);
            }
        });
        if !self.seen && !self.drawing {
            hint(ui, "Look at the PDF first.");
        }
        over
    }
}

/// What the text of the PDF says about the patient, if it is not the same.
fn differences(compared: &Compared) -> Vec<String> {
    let Compared::Text { name, id } = compared else {
        return vec![
            "The PDF has no text that can be read, so nobody has compared the patient. Look \
             closely."
                .into(),
        ];
    };
    let mut out = Vec::new();
    for (what, found) in [("name", name), ("ID", id)] {
        match found {
            Found::Yes => {}
            Found::No => out.push(format!(
                "The {what} of the patient is not in the text of the PDF. It may be the report of \
                 somebody else."
            )),
            Found::Nothing => out.push(format!("The study has no {what} to compare with.")),
        }
    }
    out
}
