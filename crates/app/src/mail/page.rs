//! The tab: what is attached, what is to be known about it, and the way to the mail program.

use super::Answer;
use super::mapi::{Draft, Opener, Outcome};
use super::work::{self, Prepared};
use crate::browser::size;
use crate::feature::{Command, FeatureContext, Kind, Request};
use crate::pacs::widgets::{
    Answered, button, count, hint, main_button, page, page_look, part, question, title, warn,
};
use crate::shell;
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{self, ScrollArea, Ui};
use std::path::PathBuf;
use std::sync::Arc;
use viewer_engine::CancelToken;
use viewer_library::{Library, StudyId};

pub enum Step {
    Progress(u32, usize, usize),
    Prepared(u32, Box<Result<Prepared, String>>),
    Opened(Outcome),
    Shown(Result<(), String>),
}

impl Step {
    /// The tab is gone, and nobody else would remove the files.
    pub fn discard(self) {
        if let Self::Prepared(_, made) = self
            && let Ok(made) = *made
        {
            work::remove(&made.folder);
        }
    }
}

/// Pictures that the page for exporting images has written.
#[derive(Clone, Debug, PartialEq)]
pub struct Pictures {
    /// From [`super::new_folder`].
    pub folder: PathBuf,
    /// The patient is named in them.
    pub identified: bool,
    pub missing: usize,
}

pub struct MailPage {
    number: u32,
    post: Post<Answer>,
    writing: Arc<()>,
    opener: Opener,
    pub studies: Vec<StudyId>,
    /// Asks for the pictures that the viewer or the list has chosen.
    pictures: Option<Box<Command>>,
    /// The files keep the data of the patient. Never remembered.
    pub identified: bool,
    order: u32,
    preparing: Option<(CancelToken, usize, usize)>,
    pub prepared: Option<Result<Prepared, String>>,
    /// The mail program has got the files, perhaps with an earlier message, and may read them
    /// only when it sends that. Only their age removes them then.
    given: bool,
    /// The user has to say yes to sending what names the patient.
    pub asks: bool,
    opening: bool,
    pub outcome: Option<Outcome>,
    wrong: Option<String>,
}

impl Drop for MailPage {
    fn drop(&mut self) {
        self.cancel();
        self.forget();
    }
}

impl MailPage {
    pub fn new(number: u32, post: Post<Answer>, writing: Arc<()>, opener: Opener) -> Self {
        Self {
            number,
            post,
            writing,
            opener,
            studies: Vec::new(),
            pictures: None,
            identified: false,
            order: 0,
            preparing: None,
            prepared: None,
            given: false,
            asks: false,
            opening: false,
            outcome: None,
            wrong: None,
        }
    }

    pub fn of_studies(&mut self, studies: Vec<StudyId>, pictures: Option<Box<Command>>) {
        (self.studies, self.pictures) = (studies, pictures);
    }

    pub fn of_pictures(&mut self, pictures: Pictures, cx: &FeatureContext) {
        let Pictures {
            folder,
            identified,
            missing,
        } = pictures;
        self.identified = identified;
        self.prepare_with(cx, move |go_on| {
            let made = work::pictures(&folder, identified, missing, go_on);
            made.inspect_err(|_| work::remove(&folder))
        });
    }

    // Commands, used by the widgets, the tests and `--flow`.

    /// Writes the zip file of the studies.
    pub fn prepare(&mut self, library: &Library, cx: &FeatureContext) {
        let (library, studies) = (library.clone(), self.studies.clone());
        let identified = self.identified;
        self.prepare_with(cx, move |go_on| {
            work::studies(&library, &studies, identified, go_on)
        });
    }

    fn prepare_with(
        &mut self,
        cx: &FeatureContext,
        job: impl FnOnce(&mut dyn FnMut(usize, usize) -> bool) -> Result<Prepared, String>
        + Send
        + 'static,
    ) {
        self.forget();
        self.order += 1;
        let cancel = CancelToken::default();
        self.preparing = Some((cancel.clone(), 0, 0));
        let (post, tab, order) = (self.post.clone(), self.number, self.order);
        let writing = Arc::clone(&self.writing);
        let started = cx.services.tasks.detached("mail-files", move |_| {
            let _writing = writing;
            let made = job(&mut |done, all| {
                post.send(Answer(tab, Step::Progress(order, done, all)));
                !cancel.is_cancelled()
            });
            post.send(Answer(tab, Step::Prepared(order, Box::new(made))));
        });
        if let Err(e) = started {
            (self.preparing, self.wrong) = (None, Some(e));
        }
    }

    /// What was made before is not what is wanted now.
    fn forget(&mut self) {
        (self.asks, self.outcome, self.wrong) = (false, None, None);
        let given = std::mem::take(&mut self.given) || self.opening;
        if let Some(Ok(made)) = self.prepared.take().filter(|_| !given) {
            work::remove(&made.folder);
        }
    }

    pub fn cancel(&self) {
        if let Some((cancel, ..)) = &self.preparing {
            cancel.cancel();
        }
    }

    /// Hands the files to the mail program, or asks first when they name the patient. `sure`
    /// is the answer to that, and it is asked each time.
    pub fn open(&mut self, sure: bool, cx: &FeatureContext) {
        self.asks = false;
        let Some(Ok(made)) = &self.prepared else {
            return;
        };
        if made.identified && !sure {
            self.asks = true;
            return;
        }
        let draft = Draft {
            subject: "Medical images".into(),
            text: format!("Attached: {}.\nNot for diagnostic use.\n", made.what),
            files: made.files.clone(),
        };
        (self.opening, self.outcome) = (true, None);
        let (post, tab, opener) = (self.post.clone(), self.number, self.opener);
        let folder = made.folder.clone();
        // The program does not wait for it at its end: the draft belongs to the mail program.
        let started = cx.services.tasks.detached("mail-program", move |_| {
            work::begin_day(&folder);
            let outcome = opener(&draft);
            // It can have been open for hours.
            work::begin_day(&folder);
            post.send(Answer(tab, Step::Opened(outcome)));
        });
        if let Err(e) = started {
            (self.opening, self.wrong) = (false, Some(e));
        }
    }

    // Results

    pub fn receive(&mut self, step: Step) {
        match step {
            Step::Progress(order, done, all) => {
                if let Some(now) = self.preparing.as_mut().filter(|_| order == self.order) {
                    (now.1, now.2) = (done, all);
                }
            }
            Step::Prepared(order, made) if order == self.order => {
                self.preparing = None;
                self.prepared = Some(*made);
            }
            step @ Step::Prepared(..) => step.discard(),
            Step::Opened(outcome) => {
                (self.opening, self.outcome) = (false, Some(outcome));
                self.given |= outcome == Outcome::Handed;
            }
            Step::Shown(shown) => self.wrong = shown.err(),
        }
    }

    pub fn settled(&self) -> bool {
        self.preparing.is_none() && !self.opening
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        page(ui, cx.own_window, |ui| {
            page_look(ui);
            ScrollArea::vertical()
                .id_salt("mail-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(12).show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(900.0));
                        part().show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            self.content(ui, cx);
                        });
                    });
                });
        });
    }

    fn content(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        title(ui, "Send by E-mail");
        hint(
            ui,
            "Your own mail program opens a new message with the files. You choose there who gets \
             it, and send it. This program sends nothing.",
        );
        ui.add_space(4.0);
        if let Some((cancel, done, all)) = &self.preparing {
            let part = (*all > 0).then(|| *done as f32 / *all as f32);
            theme::progress(ui, 300.0, part);
            ui.label(format!("Writing the files, {done} of {all}"));
            if button(ui, "Cancel", !cancel.is_cancelled()).clicked() {
                cancel.cancel();
            }
            return;
        }
        if !self.studies.is_empty() {
            self.choices(ui, cx);
        }
        match self.prepared.clone() {
            None => {}
            Some(Err(why)) => drop(ui.colored_label(theme::ERROR, why)),
            Some(Ok(made)) => self.review(ui, &made, cx),
        }
    }

    fn choices(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        let ready = !self.opening;
        let some = self.prepared.is_some();
        ui.horizontal_wrapped(|ui| {
            if let Some(command) = self.pictures.clone() {
                if button(ui, "Choose pictures (JPEG, PNG)…", ready).clicked() {
                    let command = Command::ForMail(command);
                    cx.services.ask(Request::To(Kind::Movie, command));
                }
                ui.label("or");
            }
            let studies = count(self.studies.len(), "study", "studies");
            let text = format!("Put {studies} into a zip file");
            let clicked = match some {
                true => button(ui, &text, ready).clicked(),
                false => main_button(ui, &text, ready).clicked(),
            };
            if clicked {
                let library = cx.services.library.clone();
                self.prepare(&library, cx);
            }
        });
        let before = self.identified;
        ui.add_enabled_ui(ready, |ui| {
            let text = "Keep the data of the patient in the DICOM files";
            ui.checkbox(&mut self.identified, text);
        });
        if self.identified {
            warn(
                ui,
                "Name, ID, birth date and all else stay in the files. Whoever gets the message, \
                 and every mail server on the way, can read them.",
            );
        } else {
            hint(
                ui,
                "Names, dates and other data of the patient are taken out of copies. The originals \
                 stay as they are.",
            );
        }
        if self.identified != before {
            self.forget();
        }
    }

    fn review(&mut self, ui: &mut Ui, made: &Prepared, cx: &mut FeatureContext) {
        ui.add_space(6.0);
        title(ui, "Attached");
        ui.label(format!("{}, {}", made.what, size(made.bytes)));
        for file in &made.files {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            ui.label(egui::RichText::new(name).monospace());
        }
        if made.identified {
            warn(ui, "The files name the patient.");
        } else {
            warn(
                ui,
                "Text that is part of the pictures is not taken out, for example in ultrasound \
                 images, screen captures and scanned papers. Look at them before you send them.",
            );
        }
        for warning in &made.warnings {
            warn(ui, warning);
        }
        if let Some(outcome) = self.outcome {
            let color = match outcome {
                Outcome::Handed => theme::ACCENT,
                Outcome::Closed => theme::DIM,
                _ => theme::ERROR,
            };
            ui.colored_label(color, outcome.text());
        }
        if self.opening {
            ui.colored_label(theme::DIM, "The message is open in your mail program.");
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        ui.horizontal_wrapped(|ui| {
            let ready = !self.opening;
            if main_button(ui, "Open a new message", ready && !self.asks).clicked() {
                self.open(false, cx);
            }
            if button(ui, "Show the files", true).clicked() {
                let (post, tab, folder) = (self.post.clone(), self.number, made.folder.clone());
                let _ = cx.services.tasks.detached("mail-folder", move |_| {
                    let shown = shell::open_folder(&folder, &mut || {});
                    post.send(Answer(tab, Step::Shown(shown)));
                });
            }
        });
        hint(
            ui,
            "The files are removed a day after the mail program has got them, or at the next start \
             if this program does not run then. Otherwise they are removed when you close this.",
        );
        if self.asks {
            let who = match made.patients {
                0 | 1 => "the patient".to_owned(),
                n => format!("{n} different patients"),
            };
            let text = format!(
                "The files name {who}, and e-mail can be read on its way. Do you \
                        have the right to send them like this, and is there no safer way?"
            );
            match question(ui, &text, "Open the message with patient data") {
                Answered::Yes => self.open(true, cx),
                Answered::No => self.asks = false,
                Answered::NotYet => {}
            }
        }
    }
}
