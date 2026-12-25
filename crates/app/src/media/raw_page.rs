//! The tab for an export of raw data.

use super::export::{What, check_name};
use super::raw::{Order, Outcome, Series, collect, run};
use super::{Answer, Purpose, show};
use crate::feature::FeatureContext;
use crate::pacs::widgets::{
    button, count, field, hint, main_button, page, page_look, part, title, warn,
};
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{self, RichText, ScrollArea, Ui, ViewportId};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_engine::CancelToken;

pub enum Step {
    Collected(Result<Vec<Series>, String>),
    /// Images that are done, and all.
    Progress(usize, usize),
    Done(Outcome),
}

struct Running {
    cancel: CancelToken,
    at: Option<[usize; 2]>,
}

pub struct RawPage {
    number: u32,
    post: Post<Answer>,
    writing: Arc<()>,
    pub what: What,
    chosen: Option<Result<Vec<Series>, String>>,
    pub folder: String,
    pub name: String,
    pub patient: bool,
    running: Option<Running>,
    pub outcome: Option<Outcome>,
    pub wrong: Option<String>,
    /// A dialog to open before the next frame.
    pub wants: Option<Purpose>,
    /// A folder to show.
    pub show: Option<PathBuf>,
}

impl RawPage {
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
            folder: String::new(),
            name: String::new(),
            patient: false,
            running: None,
            outcome: None,
            wrong: None,
            wants: None,
            show: None,
        };
        page.begin(cx);
        page
    }

    /// The choices once more.
    pub fn begin(&mut self, cx: &FeatureContext) {
        let time = chrono::Local::now().format("%Y-%m-%d %H.%M.%S");
        self.name = format!("Raw data {time}");
        (self.outcome, self.wrong, self.chosen) = (None, None, None);
        let (library, what) = (cx.services.library.clone(), self.what.clone());
        let post = self.answers();
        let started = cx.services.tasks.detached("raw-collect", move |_| {
            post(Step::Collected(collect(&library, &what)));
        });
        if let Err(e) = started {
            self.chosen = Some(Err(e));
        }
    }

    fn answers(&self) -> impl Fn(Step) + Send + 'static {
        let (post, number) = (self.post.clone(), self.number);
        move |step| post.send(Answer::Raw(number, step))
    }

    pub fn start(&mut self, cx: &FeatureContext) {
        let Some(Ok(chosen)) = &self.chosen else {
            return;
        };
        if self.running.is_some() || self.outcome.is_some() || chosen.is_empty() {
            return;
        }
        let order = Order {
            series: chosen.iter().map(|s| s.id).collect(),
            folder: self.folder.trim().into(),
            name: self.name.trim().to_owned(),
            patient: self.patient,
        };
        let wrong = match check_name(&order.name) {
            _ if self.folder.trim().is_empty() => Some("Choose a folder."),
            checked => checked.err(),
        };
        self.wrong = wrong.map(Into::into);
        if self.wrong.is_some() {
            return;
        }
        let cancel = CancelToken::default();
        let (stop, writing) = (cancel.clone(), Arc::clone(&self.writing));
        let (library, post) = (cx.services.library.clone(), self.answers());
        let started = cx.services.tasks.detached("raw-export", move |_| {
            let _writing = writing;
            let mut last: Option<Instant> = None;
            let outcome = run(&library, &order, &stop, |done, all| {
                if last.is_none_or(|l| l.elapsed() > Duration::from_millis(100)) {
                    last = Some(Instant::now());
                    post(Step::Progress(done, all));
                }
            });
            post(Step::Done(outcome));
        });
        match started {
            Ok(()) => self.running = Some(Running { cancel, at: None }),
            Err(e) => self.wrong = Some(e),
        }
    }

    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.cancel();
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// How much is done, while it runs.
    pub fn part(&self) -> Option<f32> {
        let [done, all] = self.running.as_ref()?.at.unwrap_or([0, 1]);
        Some(done as f32 / all.max(1) as f32)
    }

    pub fn settled(&self) -> bool {
        self.chosen.is_some() && self.running.is_none()
    }

    pub fn picked(&mut self, path: &Path) {
        self.folder = path.to_string_lossy().into_owned();
    }

    /// Returns whether the export has ended, so that the user has to see the report.
    pub fn receive(&mut self, step: Step) -> bool {
        match step {
            Step::Collected(chosen) => self.chosen = Some(chosen),
            Step::Progress(done, all) => {
                if let Some(running) = &mut self.running {
                    running.at = Some([done, all]);
                }
            }
            Step::Done(outcome) => {
                (self.running, self.outcome) = (None, Some(outcome));
                return true;
            }
        }
        false
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        page(ui, cx.own_window, |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, crate::look::GROUND);
            page_look(ui);
            ScrollArea::vertical()
                .id_salt("raw-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(20).show(ui, |ui| {
                        ui.set_max_width(760.0);
                        ui.heading("Export to Raw Data");
                        ui.add_space(8.0);
                        part().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.contents(ui);
                        });
                        ui.add_space(8.0);
                        part().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match (&self.running, &self.outcome) {
                                (Some(_), _) => self.progress(ui),
                                (_, Some(_)) => self.result(ui, cx),
                                _ => self.choices(ui, cx),
                            }
                        });
                    });
                });
        });
    }

    fn contents(&self, ui: &mut Ui) {
        title(ui, "What is exported");
        let series = match &self.chosen {
            None => {
                ui.colored_label(theme::DIM, "Reading the library");
                return;
            }
            Some(Err(why)) => {
                ui.colored_label(theme::ERROR, why);
                return;
            }
            Some(Ok(series)) => series,
        };
        if series.is_empty() {
            warn(ui, "There are no images.");
        }
        let height = ui.text_style_height(&egui::TextStyle::Body);
        ScrollArea::vertical()
            .id_salt("raw-series")
            .max_height(160.0)
            .auto_shrink([false, true])
            .show_rows(ui, height, series.len(), |ui, visible| {
                for n in visible {
                    let s = &series[n];
                    let images = count(s.images as usize, "image", "images");
                    let text = format!("Series {}: {}, {images}", n + 1, s.title);
                    ui.add(egui::Label::new(text).truncate());
                }
            });
    }

    fn choices(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        ui.label(
            "Each series becomes a file with nothing but the values of the pixels (.raw), and a \
             text beside it that says what is in it (.mhd): size, type, byte order, spacing and \
             orientation. \"Import Raw Data\" and programs such as 3D Slicer read both.",
        );
        hint(
            ui,
            "The values are those that the viewer shows, for example Hounsfield units. Where 16 \
             bits cannot hold them, they are written as floating point numbers.",
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let example = "a folder outside the library";
            let width = (ui.available_width() - 110.0).min(440.0);
            field(ui, "Folder", &mut self.folder, width, example);
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                if button(ui, "Choose…", true).clicked() {
                    self.wants = Some(Purpose::Folder);
                    ui.ctx().request_repaint_of(ViewportId::ROOT);
                }
            });
        });
        let width = ui.available_width().min(440.0);
        field(
            ui,
            "Name of the new folder in it",
            &mut self.name,
            width,
            "",
        );
        ui.add_space(4.0);
        let text = "Write name, ID, dates and descriptions into the text";
        ui.checkbox(&mut self.patient, text);
        warn(
            ui,
            match self.patient {
                true => "The text names the patients. Whoever gets the files can read that.",
                false => {
                    "The images themselves can still show who it is, for example a face or \
                     letters in the pixels."
                }
            },
        );
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        ui.add_space(6.0);
        let some = matches!(&self.chosen, Some(Ok(s)) if !s.is_empty());
        if main_button(ui, "Export raw data", some).clicked() {
            self.start(cx);
        }
    }

    fn progress(&self, ui: &mut Ui) {
        let Some(running) = &self.running else {
            return;
        };
        let stopping = running.cancel.is_cancelled();
        ui.horizontal(|ui| {
            theme::progress(ui, 260.0, self.part());
            ui.label(match running.at {
                _ if stopping => "Stopping".into(),
                None => "Reading the images".into(),
                Some([done, all]) => format!("{done} of {all} images"),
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
        let (text, color) = match outcome.made {
            None => ("Nothing was exported.", theme::ERROR),
            Some(_) if outcome.missing > 0 => (
                "The export is finished, but not every image is in it.",
                theme::WARN,
            ),
            Some(_) => ("The export is finished.", theme::ACCENT),
        };
        ui.label(RichText::new(text).size(14.0).color(color));
        if let Some(why) = &outcome.stopped {
            ui.colored_label(theme::ERROR, why);
        }
        if outcome.missing > 0 {
            let images = count(outcome.missing, "image", "images");
            warn(
                ui,
                &format!("{images} could not be read. No place in the files stands for them."),
            );
        }
        if let Some(path) = &outcome.made {
            ui.label(RichText::new(path.to_string_lossy()).monospace());
        }
        for file in outcome.files.iter().take(200) {
            ui.label(file);
        }
        let path = outcome.made.clone();
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(path) = &path
                && button(ui, "Show in folder", true).clicked()
            {
                self.show = show::folder_of(path);
            }
            if button(ui, "Export again…", true).clicked() {
                self.begin(cx);
            }
        });
    }
}
