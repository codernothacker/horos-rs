//! The tab for an export.

use super::export::{
    Chosen, Item, Kind, Level, Order, Outcome, Remark, What, check_name, collect, finish,
    look_for_rois, measure, run, size,
};
use super::{Answer, Purpose, show};
use crate::feature::{FeatureContext, Request};
use crate::pacs::export_page::{effects_ui, options};
use crate::pacs::widgets::{
    Column, button, count, field, header, hint, main_button, named, page, places, row, row_width,
    title, warn,
};
use crate::roi::copies::{self, Wanted};
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{
    self, Align2, Frame, RichText, ScrollArea, Sense, TextEdit, Ui, ViewportId, vec2,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viewer_deid::Profile;
use viewer_media::{Forbidden, MediaProfile, Progress, Room, Stage};
use viewer_roi_store::Preview;

pub enum Step {
    /// What the library has.
    Collected(Result<Chosen, String>),
    /// For the question with this number.
    Measured(u32, Result<Room, String>),
    /// The ROIs of the studies, for the question with this number.
    Rois(u32, Result<Preview, String>),
    Progress(Progress),
    Done(Box<Outcome>),
    Finished(Result<(), String>),
}

struct Running {
    cancel: Arc<AtomicBool>,
    at: Option<Progress>,
}

/// What the room depends on.
#[derive(Clone, PartialEq)]
struct Question {
    folder: String,
    kind: Kind,
    profile: MediaProfile,
    forbidden: Forbidden,
}

/// How much room is needed, and how much there is.
#[derive(Default)]
struct Measuring {
    number: u32,
    /// The latest question, and when it came up.
    asked: Option<(Question, Instant)>,
    /// Set while a thread looks for the answer.
    cancel: Option<Arc<AtomicBool>>,
    answer: Option<Result<Room, String>>,
}

pub struct ExportPage {
    number: u32,
    post: Post<Answer>,
    writing: Arc<()>,
    pub what: What,
    chosen: Option<Result<Chosen, String>>,
    pub kind: Kind,
    pub protect: bool,
    /// Typed twice. Both are gone as soon as the export begins.
    pub passwords: [String; 2],
    pub profile: MediaProfile,
    pub forbidden: Forbidden,
    pub deidentify: bool,
    pub deid: Profile,
    pub rois: copies::Choice,
    pub folder: String,
    pub name: String,
    /// Write what links the copies to the patients, and where.
    pub link: bool,
    pub mapping: String,
    measuring: Measuring,
    running: Option<Running>,
    /// The folder to show in the file manager.
    pub show: Option<PathBuf>,
    pub outcome: Option<Outcome>,
    /// The user has looked at what was listed.
    pub looked: bool,
    finishing: bool,
    pub finished: bool,
    copied: bool,
    pub wrong: Option<String>,
    /// From before the program started itself again.
    pub note: Option<String>,
    /// A dialog to open before the next frame.
    pub wants: Cell<Option<Purpose>>,
}

const ITEMS: [Column; 2] = [
    Column::new("File", 210.0, 0.0),
    Column::new("What about it", 300.0, 1.0),
];
/// Not at every letter that is typed.
const PAUSE: Duration = Duration::from_millis(300);

impl ExportPage {
    pub fn new(
        number: u32,
        what: What,
        post: Post<Answer>,
        writing: Arc<()>,
        cx: &FeatureContext,
    ) -> Self {
        let mut page = Self {
            number,
            post,
            writing,
            what,
            chosen: None,
            kind: Kind::Folder,
            protect: false,
            passwords: Default::default(),
            profile: MediaProfile::KeepAll,
            forbidden: Forbidden::Convert,
            deidentify: false,
            deid: Profile::default(),
            rois: copies::Choice::default(),
            folder: String::new(),
            name: String::new(),
            link: false,
            mapping: String::new(),
            measuring: Measuring::default(),
            running: None,
            show: None,
            outcome: None,
            looked: false,
            finishing: false,
            finished: false,
            copied: false,
            wrong: None,
            note: None,
            wants: Cell::new(None),
        };
        page.begin(cx);
        page
    }

    // Commands, used by the widgets, the tests and `--flow`.

    /// The choices once more. What was chosen stays, except what is for one export only.
    pub fn begin(&mut self, cx: &FeatureContext) {
        let time = chrono::Local::now().format("%Y-%m-%d %H.%M.%S");
        self.name = format!("DICOM {time}");
        self.outcome = None;
        self.finished = false;
        self.looked = false;
        self.copied = false;
        self.wrong = None;
        self.link = false;
        self.mapping.clear();
        self.forget_passwords();
        self.chosen = None;
        self.measuring.forget();
        self.rois.forget();
        let (library, what) = (cx.services.library.clone(), self.what.clone());
        let post = self.answers();
        let started = cx.services.tasks.detached("media-collect", move |_| {
            post(Step::Collected(collect(&library, &what)));
        });
        if let Err(e) = started {
            self.chosen = Some(Err(e));
        }
    }

    fn answers(&self) -> impl Fn(Step) + Send + 'static {
        let (post, number) = (self.post.clone(), self.number);
        move |step| post.send(Answer::Export(number, step))
    }

    fn forget_passwords(&mut self) {
        self.passwords = Default::default();
    }

    /// The password, or what is wrong with it.
    fn password(&self) -> Result<Option<String>, &'static str> {
        let [first, second] = &self.passwords;
        match () {
            _ if self.kind != Kind::Zip || !self.protect => Ok(None),
            _ if first.is_empty() => Err("Enter a password, or do not protect the file."),
            _ if first != second => Err("The two passwords are not the same."),
            // Programs do not agree about other characters.
            _ if !first.bytes().all(|b| (0x20..0x7F).contains(&b)) => {
                Err("Use only letters without accents, digits and common signs in the password.")
            }
            _ => Ok(Some(first.clone())),
        }
    }

    fn order(&self) -> Order {
        Order {
            what: self.what.clone(),
            kind: self.kind,
            password: None,
            profile: self.profile,
            forbidden: self.forbidden,
            deidentify: self.deidentify.then(|| self.deid.clone()),
            rois: Wanted::default(),
            folder: self.folder.trim().into(),
            name: self.name.trim().to_owned(),
            mapping: (self.deidentify && self.link).then(|| self.mapping.trim().into()),
        }
    }

    pub fn start(&mut self, cx: &FeatureContext) {
        self.wrong = None;
        if self.running.is_some() || self.outcome.is_some() {
            return;
        }
        let password = self.password();
        let mut order = self.order();
        let refused = check_name(&order.name).err();
        let refused = refused.or(password.as_ref().err().copied());
        let wrong = match refused {
            _ if self.folder.trim().is_empty() => Some("Choose a folder."),
            Some(why) => Some(why),
            _ if self.deidentify && self.link && self.mapping.trim().is_empty() => {
                Some("Choose a file for the link to the patients, or leave it out.")
            }
            _ => None,
        };
        if let Some(wrong) = wrong {
            self.wrong = Some(wrong.into());
            return;
        }
        if self.deidentify {
            match self.rois.wanted() {
                Ok(rois) => order.rois = rois,
                Err(why) => {
                    self.rois.show = true;
                    self.wrong = Some(why.into());
                    return;
                }
            }
        }
        order.password = password.unwrap_or_default();
        self.measuring.forget();
        let cancel = Arc::new(AtomicBool::new(false));
        let (stop, writing) = (Arc::clone(&cancel), Arc::clone(&self.writing));
        let (library, post) = (cx.services.library.clone(), self.answers());
        let started = cx.services.tasks.detached("media-export", move |_| {
            let _writing = writing;
            let mut last: Option<Instant> = None;
            let outcome = run(&library, &order, |at| {
                if last.is_none_or(|l| l.elapsed() > Duration::from_millis(100)) {
                    last = Some(Instant::now());
                    post(Step::Progress(at));
                }
                !stop.load(Ordering::Relaxed)
            });
            post(Step::Done(Box::new(outcome)));
        });
        match started {
            Ok(()) => {
                self.note = None;
                self.forget_passwords();
                self.running = Some(Running { cancel, at: None });
            }
            Err(e) => self.wrong = Some(e),
        }
    }

    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The user has looked at the files, so the copies get their final name.
    pub fn finish(&mut self, cx: &FeatureContext) {
        if !self.may_finish() {
            return;
        }
        let names = self.outcome.as_ref();
        let Some((from, to)) = names.and_then(|o| Some((o.made.clone()?, o.finished.clone()?)))
        else {
            return;
        };
        self.wrong = None;
        self.finishing = true;
        let (post, writing) = (self.answers(), Arc::clone(&self.writing));
        let started = cx.services.tasks.detached("media-export", move |_| {
            let _writing = writing;
            post(Step::Finished(finish(&from, &to)));
        });
        if let Err(e) = started {
            (self.finishing, self.wrong) = (false, Some(e));
        }
    }

    pub fn may_finish(&self) -> bool {
        let fine = |o: &Outcome| o.finished.is_some() && (!o.to_look_at() || self.looked);
        self.outcome.as_ref().is_some_and(fine) && !self.finished && !self.finishing
    }

    // Results

    /// Returns whether the export has ended, so that the user has to see the report.
    pub fn receive(&mut self, step: Step, cx: &FeatureContext) -> bool {
        match step {
            Step::Collected(chosen) => self.chosen = Some(chosen),
            Step::Measured(number, room) => {
                if number == self.measuring.number {
                    self.measuring.cancel = None;
                    self.measuring.answer = Some(room);
                }
            }
            Step::Rois(number, found) => self.rois.receive(number, found),
            Step::Progress(at) => {
                if let Some(running) = &mut self.running {
                    running.at = Some(at);
                }
            }
            Step::Done(outcome) => {
                self.running = None;
                let link = !matches!(outcome.mapping, Some(Err(_)));
                let clean = !outcome.to_look_at() && link;
                self.outcome = Some(*outcome);
                if clean {
                    self.finish(cx);
                }
                return true;
            }
            Step::Finished(finished) => {
                self.finishing = false;
                match finished {
                    Ok(()) => self.finished = true,
                    Err(e) => self.wrong = Some(e),
                }
            }
        }
        false
    }

    pub fn picked(&mut self, purpose: Purpose, path: &Path) {
        let path = path.to_string_lossy().into_owned();
        match purpose {
            Purpose::Folder => self.folder = path,
            Purpose::Mapping => self.mapping = path,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some() || self.finishing
    }

    /// How much is done, while it runs.
    /// Begins with an image of a disc as what to make.
    pub fn make_disc(&mut self) {
        if !self.is_running() {
            self.kind = Kind::Iso;
        }
    }

    pub fn part(&self) -> Option<f32> {
        let at = self.running.as_ref()?.at;
        Some(at.map_or(0.0, |p| part(&p)))
    }

    pub fn settled(&self) -> bool {
        let choosing = self.outcome.is_none();
        let asked = self.measuring.asked.as_ref().map(|a| &a.0);
        let measured = self.folder.trim().is_empty()
            || matches!(self.chosen, Some(Err(_)))
            || (self.measuring.answer.is_some() && asked == Some(&self.question()));
        let rois = !self.deidentify || self.rois.is_known();
        !self.is_running() && (!choosing || (self.chosen.is_some() && measured && rois))
    }

    /// For after a new start of the program. Says nothing about patients.
    pub fn for_later(&self) -> Option<String> {
        if self.running.is_some() {
            let text = "The program has started itself again. The export was stopped, and nothing \
                        is left of it.";
            return Some(text.into());
        }
        let outcome = self.outcome.as_ref()?;
        outcome.made.as_ref()?;
        let left_out = outcome.count(Remark::LeftOut);
        let name = match outcome.finished.is_some() && !self.finished {
            true => " It still has \"not finished\" in its name.",
            false => "",
        };
        Some(format!(
            "The program has started itself again. The export before that is complete: {} files \
             are written and {left_out} left out. The list of them is gone.{name}",
            outcome.report.files
        ))
    }

    pub fn room(&self) -> Option<&Result<Room, String>> {
        self.measuring.answer.as_ref()
    }

    fn question(&self) -> Question {
        Question {
            folder: self.folder.trim().to_owned(),
            kind: self.kind,
            profile: self.profile,
            forbidden: self.forbidden,
        }
    }

    /// Asks which ROIs there are, once for an export.
    fn look_for_rois(&mut self, cx: &FeatureContext) {
        let Some(number) = self.rois.ask() else {
            return;
        };
        let (library, what) = (cx.services.library.clone(), self.what.clone());
        let post = self.answers();
        let started = cx.services.tasks.detached("media-rois", move |_| {
            post(Step::Rois(number, look_for_rois(&library, &what)));
        });
        if let Err(e) = started {
            self.rois.receive(number, Err(e));
        }
    }

    /// Asks for the room when the choices have changed.
    fn measure(&mut self, cx: &FeatureContext) {
        let Some(Ok(chosen)) = &self.chosen else {
            return;
        };
        let question = self.question();
        if question.folder.is_empty() {
            self.measuring.forget();
            return;
        }
        let m = &mut self.measuring;
        match &m.asked {
            Some((asked, since)) if *asked == question => {
                if m.answer.is_some() || m.cancel.is_some() {
                    return;
                }
                let waited = since.elapsed();
                if waited < PAUSE {
                    let ctx = cx.services.tasks.bus.ctx();
                    ctx.request_repaint_after_for(PAUSE - waited, ViewportId::ROOT);
                    return;
                }
            }
            _ => {
                m.forget();
                m.asked = Some((question, Instant::now()));
                let ctx = cx.services.tasks.bus.ctx();
                ctx.request_repaint_after_for(PAUSE, ViewportId::ROOT);
                return;
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        m.cancel = Some(Arc::clone(&cancel));
        let (number, files) = (m.number, chosen.files.clone());
        let (order, post) = (self.order(), self.answers());
        let started = cx.services.tasks.detached("media-room", move |_| {
            let room = measure(&order, &files, || !cancel.load(Ordering::Relaxed));
            post(Step::Measured(number, room));
        });
        if let Err(e) = started {
            (self.measuring.cancel, self.measuring.answer) = (None, Some(Err(e)));
        }
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        if self.running.is_none() && self.outcome.is_none() {
            self.measure(cx);
            if self.deidentify {
                self.look_for_rois(cx);
            }
        }
        let own_window = cx.own_window;
        let choosing = self.running.is_none() && self.outcome.is_none();
        page(ui, own_window, |ui| {
            if choosing {
                // Always in sight, however long the choices are.
                egui::Panel::bottom(egui::Id::unique(("media-place", self.number)))
                    .frame(Frame::new().inner_margin(egui::Margin::symmetric(14, 8)))
                    .show_separator_line(true)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        self.place(ui);
                        self.room_ui(ui);
                        if let Some(wrong) = &self.wrong {
                            ui.colored_label(theme::ERROR, wrong);
                        }
                        let ready = matches!(&self.chosen, Some(Ok(c)) if !c.files.is_empty());
                        if main_button(ui, "Export", ready).clicked() {
                            self.start(cx);
                        }
                    });
            }
            ScrollArea::vertical()
                .id_salt("media-export")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new().inner_margin(14).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 7.0;
                        title(ui, &self.heading());
                        if let Some(note) = &self.note {
                            warn(ui, note);
                        }
                        if self.running.is_some() {
                            self.progress(ui);
                        } else if self.outcome.is_some() {
                            self.result(ui, cx);
                        } else if choosing {
                            self.choices(ui);
                        }
                    });
                });
        });
    }

    fn heading(&self) -> String {
        match &self.what {
            What::Studies(ids) => format!("Export of {}", count(ids.len(), "study", "studies")),
            What::Series(ids) => format!("Export of {} series", ids.len()),
        }
    }

    fn choices(&mut self, ui: &mut Ui) {
        // One below the other in a narrow window.
        let columns = if ui.available_width() > 760.0 { 2 } else { 1 };
        ui.columns(columns, |c| {
            self.form(&mut c[0]);
            let last = &mut c[columns - 1];
            self.contents(last);
            self.patients(last);
        });
    }

    fn form(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("What to make").strong());
        let kinds = [
            (
                Kind::Folder,
                "Folder",
                "For a USB stick, a network drive or another program",
            ),
            (
                Kind::Iso,
                "Disc image (ISO)",
                "Windows opens it as a drive, and burns it to a CD or DVD",
            ),
            (
                Kind::Zip,
                "Zip file",
                "For sending it. Can be protected with a password",
            ),
        ];
        for (kind, name, text) in kinds {
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.kind, kind, name);
                hint(ui, text);
            });
        }
        if self.kind == Kind::Zip {
            ui.checkbox(&mut self.protect, "Protect it with a password (AES-256)");
        }
        if self.kind == Kind::Zip && self.protect {
            ui.horizontal(|ui| {
                secret(ui, "Password", &mut self.passwords[0]);
                secret(ui, "Password again", &mut self.passwords[1]);
            });
            hint(
                ui,
                "The program does not keep the password. Without it nobody can open the file. \
                 Windows Explorer may not open such a file; 7-Zip does.",
            );
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Compression of the images").strong());
        let profiles = [
            (
                MediaProfile::KeepAll,
                "As they are",
                "Nothing is changed. Some viewers may not open every kind",
            ),
            (
                MediaProfile::GeneralPurposeCd,
                "None",
                "Every DICOM viewer can open them, but they need more room (profile for CD)",
            ),
            (
                MediaProfile::GeneralPurposeJpeg,
                "None or JPEG",
                "Most viewers can open them (profile for DVD and USB with JPEG)",
            ),
            (
                MediaProfile::GeneralPurposeJpeg2000,
                "None or JPEG 2000",
                "Profile for DVD and USB with JPEG 2000",
            ),
        ];
        for (profile, name, text) in profiles {
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.profile, profile, name);
                hint(ui, text);
            });
        }
        if self.profile != MediaProfile::KeepAll {
            named(ui, "Images that are compressed in another way", |ui| {
                ui.radio_value(
                    &mut self.forbidden,
                    Forbidden::Convert,
                    "Write them without compression",
                );
                ui.radio_value(&mut self.forbidden, Forbidden::LeaveOut, "Leave them out");
            });
        }
    }

    /// In sight from the start, because it matters most.
    fn patients(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.label(RichText::new("Patients").strong());
        ui.checkbox(&mut self.deidentify, "De-identify the copies");
        if self.deidentify {
            ui.indent("deid", |ui| options(ui, &mut self.deid, &mut self.rois));
            effects_ui(ui, &self.deid, &self.rois);
        } else {
            warn(
                ui,
                "The copies name the patients. Whoever gets them can read that.",
            );
        }
    }

    fn contents(&self, ui: &mut Ui) {
        Frame::new()
            .fill(theme::WELL)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let chosen = match &self.chosen {
                    None => {
                        ui.colored_label(theme::DIM, "Reading the library");
                        return;
                    }
                    Some(Err(why)) => {
                        ui.colored_label(theme::ERROR, why);
                        return;
                    }
                    Some(Ok(chosen)) => chosen,
                };
                ui.label(RichText::new("What is exported").strong());
                let height = ui.text_style_height(&egui::TextStyle::Body);
                ScrollArea::vertical()
                    .id_salt("media-studies")
                    .max_height(140.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, height, chosen.studies.len(), |ui, visible| {
                        for n in visible {
                            let (name, files) = &chosen.studies[n];
                            let files = count(*files, "file", "files");
                            let text = format!("{}. {name}: {files}", n + 1);
                            ui.add(egui::Label::new(&text).truncate());
                        }
                    });
                if chosen.undecided > 0 {
                    let files = count(chosen.undecided, "file", "files");
                    let text = format!(
                        "{files} with the ID of one of these images but different content will \
                         not be included. Decide about them in the study list first."
                    );
                    warn(ui, &text);
                }
            });
    }

    fn place(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let example = "a folder outside the library";
            field(ui, "Folder", &mut self.folder, 440.0, example);
            self.choose(ui, "Choose a folder", Purpose::Folder);
        });
        ui.horizontal(|ui| {
            field(ui, "Name in this folder", &mut self.name, 440.0, "");
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.colored_label(theme::DIM, self.kind.ending());
            });
        });
        hint(
            ui,
            "Nothing is ever replaced. Files and folders in the export have numbers, not names.",
        );
        if !self.deidentify {
            return;
        }
        ui.checkbox(
            &mut self.link,
            "Also write a file that links the copies to the patients",
        );
        if self.link {
            warn(
                ui,
                "This file undoes the de-identification: anyone who has it can tell whose images \
                 these are. Keep it as safe as the originals, and never give it away with the \
                 copies.",
            );
            ui.horizontal(|ui| {
                let name = "File with the link";
                field(ui, name, &mut self.mapping, 440.0, "a new file");
                self.choose(ui, "Choose the file with the link", Purpose::Mapping);
            });
        }
    }

    fn choose(&self, ui: &mut Ui, name: &str, purpose: Purpose) {
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            let choose = button(ui, "Choose…", true);
            choose.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            if choose.clicked() {
                self.wants.set(Some(purpose));
                ui.ctx().request_repaint_of(ViewportId::ROOT);
            }
        });
    }

    fn room_ui(&self, ui: &mut Ui) {
        if self.folder.trim().is_empty() {
            return;
        }
        match &self.measuring.answer {
            None => {
                ui.colored_label(theme::DIM, "Finding out how much room is needed");
            }
            Some(Err(why)) => {
                ui.colored_label(theme::ERROR, why);
            }
            Some(Ok(room)) => {
                let text = format!(
                    "Needs up to {} while it is made. {} are free.",
                    size(room.needed),
                    size(room.free)
                );
                let fits = room.needed <= room.free;
                ui.colored_label(if fits { theme::TEXT } else { theme::ERROR }, text);
            }
        }
    }

    fn progress(&self, ui: &mut Ui) {
        let Some(running) = &self.running else {
            return;
        };
        let stopping = running.cancel.load(Ordering::Relaxed);
        ui.horizontal(|ui| {
            theme::progress(ui, 260.0, running.at.map(|p| part(&p)));
            ui.label(match running.at {
                _ if stopping => "Stopping".into(),
                None => "Reading the library".into(),
                Some(p) => match p.stage {
                    Stage::Preparing => "Finding out how much room is needed".into(),
                    Stage::Copying => format!("Copying and checking, {}", amount(&p)),
                    Stage::Packing => format!("Writing the file, {}", amount(&p)),
                    Stage::Checking => format!("Checking the file, {}", amount(&p)),
                },
            });
            if button(ui, "Cancel export", !stopping).clicked() {
                self.cancel();
            }
        });
        hint(
            ui,
            "This goes on when the tab is closed. The report is shown at the end.",
        );
    }

    fn result(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        let Some(outcome) = &self.outcome else {
            return;
        };
        let waits = outcome.finished.is_some() && !self.finished;
        let state = match () {
            _ if outcome.made.is_none() => {
                RichText::new("Nothing was exported.").color(theme::ERROR)
            }
            _ if waits && outcome.to_look_at() => {
                RichText::new("Not finished yet: files have to be looked at.").color(theme::WARN)
            }
            _ if waits => RichText::new("The export is not finished yet.").color(theme::WARN),
            _ if outcome.count(Remark::LeftOut) > 0 => {
                RichText::new("The export is finished, but not everything is in it.")
                    .color(theme::WARN)
            }
            _ => RichText::new("The export is finished.").color(theme::ACCENT),
        };
        ui.label(state.size(14.0));
        if let Some(why) = &outcome.stopped {
            ui.colored_label(theme::ERROR, why);
        }
        let path = match self.finished {
            true => outcome.finished.as_ref(),
            false => outcome.made.as_ref(),
        };
        if let Some(path) = path {
            ui.label(RichText::new(path.to_string_lossy()).monospace());
        }
        for (line, level) in outcome.lines() {
            ui.colored_label(color(level), line);
        }
        match &outcome.mapping {
            Some(Ok(())) => warn(
                ui,
                "The file that links the copies to the patients is written. Keep it as safe as \
                 the originals.",
            ),
            Some(Err(why)) => {
                let text =
                    format!("The file that links the copies to the patients is missing: {why}");
                ui.colored_label(theme::ERROR, text);
            }
            None => {}
        }
        if outcome.finished.is_some() {
            warn(
                ui,
                "Text that is burned into the pixels is not removed, and cannot be found \
                 reliably. Look at the images before you give them away.",
            );
        }
        if !outcome.items.is_empty() {
            list(ui, &outcome.items, cx);
        }
        if waits && outcome.to_look_at() {
            let text = "I have looked at these files, and know which were left out";
            ui.checkbox(&mut self.looked, text);
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        let text = outcome.text();
        let path = path.cloned();
        ui.horizontal_wrapped(|ui| {
            if waits && main_button(ui, "Finish the export", self.may_finish()).clicked() {
                self.finish(cx);
            }
            if let Some(path) = &path
                && button(ui, "Show in folder", !self.finishing).clicked()
            {
                self.show = show::folder_of(path);
                if self.show.is_none() {
                    self.wrong = Some("The export is not there any more.".into());
                }
            }
            let name = if self.copied {
                "Report copied"
            } else {
                "Copy report"
            };
            let copy = button(ui, name, true);
            if copy
                .on_hover_text("As text, without the names of patients")
                .clicked()
            {
                ui.ctx().copy_text(text);
                self.copied = true;
            }
            if button(ui, "Export again…", !self.finishing).clicked() {
                self.begin(cx);
            }
        });
    }
}

impl Measuring {
    fn forget(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.number += 1;
        (self.asked, self.answer) = (None, None);
    }
}

fn color(level: Level) -> egui::Color32 {
    match level {
        Level::Fine => theme::TEXT,
        Level::Warn => theme::WARN,
        Level::Bad => theme::ERROR,
    }
}

fn part(p: &Progress) -> f32 {
    (p.done as f64 / p.total.max(1) as f64).min(1.0) as f32
}

fn amount(p: &Progress) -> String {
    // The total is an estimate.
    format!("{} of {}", size(p.done.min(p.total)), size(p.total))
}

fn secret(ui: &mut Ui, name: &str, text: &mut String) {
    named(ui, name, |ui| {
        let edit = TextEdit::singleline(text)
            .id_salt(name)
            .password(true)
            .desired_width(180.0)
            .align(Align2::LEFT_CENTER)
            .min_size(vec2(0.0, theme::CONTROL));
        let field = ui.add(edit);
        field.on_hover_text(name);
    });
}

fn list(ui: &mut Ui, items: &[Item], cx: &FeatureContext) {
    hint(
        ui,
        "A double click opens the series in the library. The numbers are in the order of the \
         library, not the names of files in the export.",
    );
    let space = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    let columns = places(&ITEMS, ui.max_rect().left(), row_width(ui));
    header(ui, &ITEMS, &columns, None);
    let mut open = None;
    ScrollArea::vertical()
        .id_salt("media-items")
        .max_height(260.0)
        .auto_shrink([false, true])
        .show_rows(ui, theme::ROW, items.len(), |ui, visible| {
            for item in &items[visible] {
                let color = match item.remark {
                    Remark::LeftOut => theme::ERROR,
                    Remark::Look => theme::WARN,
                    Remark::Changed => theme::TEXT,
                    Remark::Listed | Remark::Duplicate => theme::DIM,
                };
                let cells = [(item.place(), theme::TEXT), (item.text(), color)];
                if row(ui, &ITEMS, &columns, &cells, false, Sense::click()).double_clicked() {
                    open = Some((item.source.study, item.source.series));
                }
            }
        });
    ui.spacing_mut().item_spacing.y = space;
    if let Some((study, series)) = open {
        cx.services.ask(Request::OpenStudy(study, Some(series)));
    }
}

/// Where the finished export is, for `--flow` and tests.
impl ExportPage {
    pub fn result_path(&self) -> Option<PathBuf> {
        let outcome = self.outcome.as_ref()?;
        match (&outcome.finished, self.finished) {
            (None, _) => outcome.made.clone(),
            (Some(path), true) => Some(path.clone()),
            (Some(_), false) => None,
        }
    }
}
