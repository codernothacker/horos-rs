//! The tab for de-identified copies.

use super::export::{Item, Order, Outcome, Remark, effects, finish, run};
use super::export_names::{self, Names};
use super::files::Purpose;
use super::widgets::{
    Column, button, count, field, header, hint, main_button, page, places, row, row_width, title,
    warn,
};
use super::{Answer, Common};
use crate::feature::{FeatureContext, Request};
use crate::roi::copies;
use crate::theme;
use eframe::egui::{self, Align, Frame, Layout, RichText, ScrollArea, Sense, Ui};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viewer_deid::{Dates, Profile};
use viewer_library::StudyId;
use viewer_roi_store::Preview;

pub enum Step {
    /// Files done, and all.
    Progress(u32, u32),
    Done(Outcome),
    /// The ROIs of the studies, for the question with this number.
    Rois(u32, Result<Preview, String>),
    Finished(Result<PathBuf, String>),
    /// The patients of the studies, for the question with this number.
    Patients(u32, export_names::Found),
}

struct Running {
    cancel: Arc<AtomicBool>,
    done: u32,
    all: u32,
}

#[derive(Default)]
pub struct Export {
    pub studies: Vec<StudyId>,
    pub profile: Profile,
    pub names: Names,
    /// Of the choices that are saved.
    choices: String,
    /// Add the copies to the library when the export is finished.
    pub import: bool,
    pub rois: copies::Choice,
    pub folder: String,
    /// Write what links the copies to the patients, and where.
    pub link: bool,
    pub mapping: String,
    running: Option<Running>,
    /// Set while a thread writes, also when nobody waits for it any more.
    busy: Arc<AtomicBool>,
    pub outcome: Option<Outcome>,
    /// The user has looked at the files that were listed.
    pub looked: bool,
    finishing: bool,
    /// The folder with its final name.
    pub finished: Option<PathBuf>,
    pub wrong: Option<String>,
}

const ITEMS: [Column; 2] = [
    Column::new("File", 230.0, 0.0),
    Column::new("What to look at", 300.0, 1.0),
];

impl Export {
    // Commands, used by the widgets, the tests and `--flow`.

    /// For these studies. Does nothing while an export runs.
    pub fn choose(&mut self, mut studies: Vec<StudyId>) {
        if self.running.is_none() {
            studies.sort();
            studies.dedup();
            self.studies = studies;
            self.again();
        }
    }

    fn again(&mut self) {
        self.outcome = None;
        self.finished = None;
        self.wrong = None;
        self.looked = false;
        // One file is for one export.
        self.mapping.clear();
        self.link = false;
        self.rois.forget();
        self.names.forget();
    }

    /// Asks which ROIs there are, once for the chosen studies.
    fn look_for_rois(&mut self, common: &Common, cx: &FeatureContext) {
        let Some(number) = self.rois.ask() else {
            return;
        };
        let (library, studies) = (common.library.clone(), self.studies.clone());
        let post = common.post.clone();
        let started = cx.services.tasks.detached("pacs-rois", move |_| {
            let found = copies::look(&library, &studies, |_| true);
            post.send(Answer::Export(Step::Rois(number, found)));
        });
        if let Err(e) = started {
            self.rois.receive(number, Err(e));
        }
    }

    fn look_for_patients(&mut self, common: &Common, cx: &FeatureContext) {
        let Some(number) = self.names.ask() else {
            return;
        };
        let (library, studies) = (common.library.clone(), self.studies.clone());
        let post = common.post.clone();
        let started = cx.services.tasks.detached("pacs-patients", move |_| {
            let found = export_names::patients(&library, &studies);
            post.send(Answer::Export(Step::Patients(number, found)));
        });
        if let Err(e) = started {
            self.names.receive(number, Err(e));
        }
    }

    /// Copies with the UIDs of the originals would be the same images for the library.
    fn may_import(&self) -> bool {
        !self.profile.retain_uids
    }

    pub fn start(&mut self, common: &Common, cx: &FeatureContext) {
        self.wrong = None;
        if self.running.is_some() || self.studies.is_empty() {
            return;
        }
        if self.folder.trim().is_empty() {
            self.wrong = Some("Choose a folder.".into());
            return;
        }
        if self.link && self.mapping.trim().is_empty() {
            self.wrong =
                Some("Choose a file for the link to the patients, or leave it out.".into());
            return;
        }
        let rois = match self.rois.wanted() {
            Ok(rois) => rois,
            Err(why) => {
                self.rois.show = true;
                self.wrong = Some(why.into());
                return;
            }
        };
        let names = match self.names.wanted() {
            Ok(names) => names,
            Err(why) => {
                self.wrong = Some(why);
                return;
            }
        };
        let order = Order {
            names,
            studies: self.studies.clone(),
            profile: self.profile.clone(),
            rois,
            folder: self.folder.trim().into(),
            mapping: self.link.then(|| self.mapping.trim().into()),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (stop, busy) = (Arc::clone(&cancel), Arc::clone(&self.busy));
        let (library, post) = (common.library.clone(), common.post.clone());
        self.busy.store(true, Ordering::Release);
        let started = cx.services.tasks.detached("pacs-export", move |_| {
            let _ending = Ending(busy);
            let mut last = Instant::now();
            let outcome = run(&library, &order, |done, all| {
                if last.elapsed() > Duration::from_millis(100) {
                    last = Instant::now();
                    post.send(Answer::Export(Step::Progress(done, all)));
                }
                !stop.load(Ordering::Relaxed)
            });
            post.send(Answer::Export(Step::Done(outcome)));
        });
        match started {
            Ok(()) => {
                self.outcome = None;
                self.finished = None;
                self.looked = false;
                self.running = Some(Running {
                    cancel,
                    done: 0,
                    all: 0,
                });
            }
            Err(e) => {
                self.busy.store(false, Ordering::Release);
                self.wrong = Some(e);
            }
        }
    }

    pub fn cancel(&mut self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The user has looked at the files, so the folder gets its final name.
    pub fn finish(&mut self, common: &Common, cx: &FeatureContext) {
        let folder = self.outcome.as_ref().and_then(|o| o.folder.clone());
        let Some(folder) = folder.filter(|_| self.may_finish()) else {
            return;
        };
        self.wrong = None;
        self.finishing = true;
        let post = common.post.clone();
        let started = cx.services.tasks.detached("pacs-export", move |_| {
            post.send(Answer::Export(Step::Finished(finish(&folder))));
        });
        if let Err(e) = started {
            (self.finishing, self.wrong) = (false, Some(e));
        }
    }

    /// Something was written to the end, and the user has looked at what is listed.
    pub fn may_finish(&self) -> bool {
        let fine = |o: &Outcome| {
            o.stopped.is_none() && o.written > 0 && (o.items.is_empty() || self.looked)
        };
        self.outcome.as_ref().is_some_and(fine) && self.finished.is_none() && !self.finishing
    }

    // Results

    pub fn receive(&mut self, step: Step, common: &Common, cx: &FeatureContext) {
        match step {
            Step::Progress(done, all) => {
                if let Some(running) = &mut self.running {
                    (running.done, running.all) = (done, all);
                }
            }
            Step::Done(outcome) => {
                self.running = None;
                let clean = outcome.is_clean();
                self.outcome = Some(outcome);
                if clean {
                    self.finish(common, cx);
                }
            }
            Step::Rois(number, found) => self.rois.receive(number, found),
            Step::Patients(number, found) => self.names.receive(number, found),
            Step::Finished(finished) => {
                self.finishing = false;
                match finished {
                    Ok(folder) => {
                        if self.import && self.may_import() {
                            cx.services.ask(Request::Import(vec![folder.clone()]));
                        }
                        self.finished = Some(folder);
                    }
                    Err(e) => self.wrong = Some(e),
                }
            }
        }
    }

    pub fn picked(&mut self, purpose: Purpose, path: &Path) {
        let path = path.to_string_lossy().into_owned();
        match purpose {
            Purpose::ExportFolder => self.folder = path,
            Purpose::Mapping => self.mapping = path,
            _ => {}
        }
    }

    pub fn settled(&self) -> bool {
        let choosing = self.running.is_none() && self.outcome.is_none();
        let known =
            !choosing || self.studies.is_empty() || self.rois.is_known() && self.names.is_known();
        self.running.is_none() && !self.finishing && known
    }

    pub fn is_writing(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        if self.studies.is_empty() {
            page(ui, cx.own_window, |ui| {
                theme::notice(
                    ui,
                    ui.max_rect(),
                    "De-identified copies",
                    "Select studies in the study list, choose to send them, and then \"De-identified copies\".",
                    theme::DIM,
                );
            });
            return;
        }
        if self.running.is_none() && self.outcome.is_none() {
            self.look_for_rois(common, cx);
            self.look_for_patients(common, cx);
        }
        page(ui, cx.own_window, |ui| {
            if self.running.is_none() && self.outcome.is_none() {
                self.go(ui, common, cx);
            }
            ScrollArea::vertical()
                .id_salt("export-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new().inner_margin(14).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 7.0;
                        let studies = count(self.studies.len(), "study", "studies");
                        title(ui, &format!("De-identified copies of {studies}"));
                        self.result(ui, common, cx);
                        if self.running.is_none() && self.outcome.is_none() {
                            self.choices(ui, common, cx);
                        }
                    });
                });
        });
    }

    fn choices(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        let settings = &mut cx.settings.pacs;
        if export_names::saved_ui(ui, &mut self.profile, &mut self.choices, settings) {
            cx.services.ask(Request::SaveSettings);
        }
        // One below the other in a narrow window.
        let columns = if ui.available_width() > 760.0 { 2 } else { 1 };
        ui.columns(columns, |c| {
            options(&mut c[0], &mut self.profile, &mut self.rois);
            let last = &mut c[columns - 1];
            effects_ui(last, &self.profile, &self.rois);
        });
        ui.separator();
        ui.horizontal(|ui| {
            field(
                ui,
                "Folder",
                &mut self.folder,
                440.0,
                "a folder outside the library",
            );
            choose(ui, "Choose a folder", Purpose::ExportFolder, common, cx);
        });
        hint(
            ui,
            "A new folder is made in it, so nothing is replaced. Files and folders in it have numbers, not names.",
        );
        self.names.ui(ui);
        let why = "With the UIDs of the originals, the library would take them for the originals.";
        let import = egui::Checkbox::new(
            &mut self.import,
            "Import the copies into the library afterwards",
        );
        let import = ui.add_enabled(!self.profile.retain_uids, import);
        import
            .on_hover_text("When the export is finished. The files stay in the folder too.")
            .on_disabled_hover_text(why);
        let link = ui.checkbox(
            &mut self.link,
            "Also write a file that links the copies to the patients",
        );
        if self.link {
            warn(
                ui,
                "This file undoes the de-identification: anyone who has it can tell whose images these are. Keep it as safe as the originals, and never give it away with the copies.",
            );
            ui.horizontal(|ui| {
                field(
                    ui,
                    "File with the link",
                    &mut self.mapping,
                    440.0,
                    "a new file",
                );
                choose(
                    ui,
                    "Choose the file with the link",
                    Purpose::Mapping,
                    common,
                    cx,
                );
            });
            // What it says has to be seen.
            if link.changed() {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        }
    }

    /// Always in sight, whatever is chosen above.
    fn go(&mut self, ui: &mut Ui, common: &Common, cx: &FeatureContext) {
        egui::Panel::bottom(egui::Id::unique("copies-go"))
            .frame(Frame::new().inner_margin(egui::Margin::symmetric(14, 8)))
            .show(ui, |ui| {
                if let Some(wrong) = &self.wrong {
                    ui.colored_label(theme::ERROR, wrong);
                }
                if main_button(ui, "Make the copies", true).clicked() {
                    self.start(common, cx);
                }
            });
    }

    fn result(&mut self, ui: &mut Ui, common: &Common, cx: &FeatureContext) {
        if let Some(running) = &self.running {
            let part = (running.all > 0).then(|| running.done as f32 / running.all as f32);
            let stopping = running.cancel.load(Ordering::Relaxed);
            ui.horizontal(|ui| {
                theme::progress(ui, 260.0, part);
                ui.label(match (stopping, running.all) {
                    (true, _) => "Stopping".into(),
                    (_, 0) => "Reading the library".into(),
                    (_, all) => format!("{} of {all} files", running.done),
                });
                if button(ui, "Cancel export", !stopping).clicked() {
                    running.cancel.store(true, Ordering::Relaxed);
                }
            });
            return;
        }
        let Some(outcome) = &self.outcome else {
            return;
        };
        let done = self.finished.is_some();
        let state = match () {
            _ if done => RichText::new("The export is finished.").color(theme::ACCENT),
            _ if outcome.folder.is_none() => {
                RichText::new("Nothing was exported.").color(theme::ERROR)
            }
            _ if outcome.stopped.is_some() => {
                RichText::new("The export is not complete.").color(theme::ERROR)
            }
            _ if outcome.written == 0 => RichText::new("No file was copied.").color(theme::ERROR),
            _ => RichText::new("Not finished yet: files have to be looked at.").color(theme::WARN),
        };
        ui.label(state.size(14.0));
        if let Some(why) = &outcome.stopped {
            ui.colored_label(theme::ERROR, why);
        }
        if let Some(folder) = self.finished.as_ref().or(outcome.folder.as_ref()) {
            ui.label(format!(
                "{} of {} files are copied to",
                outcome.written, outcome.total
            ));
            ui.label(RichText::new(folder.to_string_lossy()).monospace());
        }
        for (line, look) in copies::lines(&outcome.rois) {
            ui.colored_label(if look { theme::WARN } else { theme::TEXT }, line);
        }
        match &outcome.mapping {
            Some(Ok(())) => warn(
                ui,
                "The file that links the copies to the patients is written. Keep it as safe as the originals.",
            ),
            Some(Err(why)) => {
                let text =
                    format!("The file that links the copies to the patients is missing: {why}");
                ui.colored_label(theme::ERROR, text);
            }
            None => {}
        }
        if outcome.written > 0 {
            warn(
                ui,
                "Text that is burned into the pixels is not removed, and cannot be found reliably. Look at the images before you give them away.",
            );
        }
        let items = outcome.items.clone();
        if !items.is_empty() {
            self.items(ui, &items, cx);
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        ui.horizontal_wrapped(|ui| {
            let ready = self.may_finish();
            if !done && !items.is_empty() && main_button(ui, "Finish the export", ready).clicked() {
                self.finish(common, cx);
            }
            // The renaming has failed without anything to look at.
            if !done && items.is_empty() && ready && main_button(ui, "Try again", true).clicked() {
                self.finish(common, cx);
            }
            if button(ui, "Make other copies", !self.finishing).clicked() {
                self.again();
            }
        });
    }

    fn items(&mut self, ui: &mut Ui, items: &[Item], cx: &FeatureContext) {
        let look = items.iter().filter(|i| matches!(i.remark, Remark::Look(_)));
        let look = look.count();
        ui.label(format!(
            "{} may still show who the patient is, {} left out. A double click opens the original series.",
            count(look, "file", "files"),
            items.len() - look
        ));
        let height = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let columns = places(&ITEMS, ui.max_rect().left(), row_width(ui));
        header(ui, &ITEMS, &columns, None);
        let mut open = None;
        ScrollArea::vertical()
            .id_salt("export-items")
            .max_height(260.0)
            .auto_shrink([false, true])
            .show_rows(ui, theme::ROW, items.len(), |ui, visible| {
                for item in &items[visible] {
                    let color = match item.remark {
                        Remark::Look(_) => theme::WARN,
                        Remark::LeftOut(_) => theme::DIM,
                    };
                    let cells = [(item.path(), theme::TEXT), (item.text(), color)];
                    let response = row(ui, &ITEMS, &columns, &cells, false, Sense::click());
                    if response.double_clicked() {
                        open = Some(item.source);
                    }
                }
            });
        ui.spacing_mut().item_spacing.y = height;
        if let Some((study, series)) = open {
            cx.services.ask(Request::OpenStudy(study, Some(series)));
        }
        if self.finished.is_none() {
            let text = "I have looked at these files, and know which were left out";
            ui.checkbox(&mut self.looked, text);
        }
    }
}

/// The choices of the user.
pub fn options(ui: &mut Ui, p: &mut Profile, rois: &mut copies::Choice) {
    ui.label(RichText::new("Dates").strong());
    ui.radio_value(&mut p.dates, Dates::Remove, "Remove them");
    ui.radio_value(
        &mut p.dates,
        Dates::Shift,
        "Move them by a secret number of days",
    );
    ui.radio_value(&mut p.dates, Dates::Keep, "Keep them");
    ui.add_space(4.0);
    ui.label(RichText::new("Keep").strong());
    ui.checkbox(
        &mut p.retain_patient_characteristics,
        "Age, sex, size and weight",
    );
    ui.checkbox(
        &mut p.retain_device_identity,
        "Names and numbers of the scanner",
    );
    ui.checkbox(&mut p.retain_uids, "UIDs");
    ui.checkbox(&mut p.keep_overlays, "Overlays (can show the name)");
    ui.add_space(4.0);
    ui.label(RichText::new("Include").strong());
    copies::options(ui, rois);
    ui.checkbox(
        &mut p.allow_structured_reports,
        "Structured reports, without content",
    );
    ui.checkbox(
        &mut p.allow_encapsulated_documents,
        "Documents, as blank ones",
    );
    ui.checkbox(
        &mut p.allow_videos,
        "Videos, unchanged (can show or speak the name)",
    );
    ui.add_space(4.0);
    hint(ui, "Follows the basic profile of DICOM PS3.15, Annex E.");
}

/// What the choices mean.
pub fn effects_ui(ui: &mut Ui, profile: &Profile, rois: &copies::Choice) {
    let (removed, kept) = effects(profile);
    let list = |ui: &mut Ui, name: &str, color, lines: &[&str]| {
        Frame::new()
            .fill(theme::WELL)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(name).strong().color(color));
                for line in lines {
                    // Columns stretch the lines of a text to the whole width.
                    let text = RichText::new(format!("•  {line}")).size(12.0);
                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| ui.label(text));
                }
            });
    };
    list(ui, "Not removed", theme::WARN, &kept);
    list(ui, "Removed or replaced", theme::ACCENT, &removed);
    warn(ui, &copies::note(profile, rois));
}

struct Ending(Arc<AtomicBool>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn choose(ui: &mut Ui, name: &str, purpose: Purpose, common: &Common, cx: &FeatureContext) {
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        let choose = button(ui, "Choose…", true);
        choose.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if choose.clicked() {
            common.pick(purpose, cx);
        }
    });
}
