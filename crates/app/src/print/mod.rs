//! Film layout and printing. The pages are made in `viewer-film`; here are the choices, the
//! preview, and the way to the printer or into a PDF.
//!
//! Nothing is printed that was not shown in the preview, and only after a click on the button
//! that says so.

pub mod collect;
pub mod dicom;
#[cfg(test)]
mod dicom_tests;
pub mod editor;
pub mod page;
pub mod printer;
mod printers;
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub mod windows;
mod work;

use crate::browser::Activity;
use crate::feature::{Command, Fate, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::made::Made;
use crate::roi::{Rois, Settings as RoiSettings, Sheet};
use crate::tasks::{Post, Tasks};
use crate::theme;
use crate::viewer::SavedView;
pub use collect::{Collected, Order, Place, What, collect};
use editor::CertificateFile;
use eframe::egui::Ui;
use page::{PrintPage, Step};
pub use page::{typesetter, with_rois};
use printer::{Printer, Printing};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::{SeriesId, StudyId};
pub use work::Images;

/// As they were for the last pages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub rows: u32,
    pub columns: u32,
    pub landscape: bool,
    pub true_size: bool,
    /// Text in the corners.
    pub text: bool,
    pub overlays: bool,
    /// Name of a size for files. A printer has its own.
    pub paper: String,
    /// DICOM printers, each with a name of its own.
    pub dicom_printers: Vec<viewer_dicom_print::Printer>,
    /// The one that was chosen last, if it was one of them.
    pub dicom: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            rows: 5,
            columns: 4,
            landscape: false,
            true_size: false,
            text: true,
            overlays: true,
            paper: "A4".into(),
            dicom_printers: Vec::new(),
            dicom: None,
        }
    }
}

/// Results of work on other threads, with the number of the tab.
pub struct Answer(pub u32, pub Step);

/// Asks for the name of a PDF. The answer comes as [`Step::Picked`].
pub type Dialog = fn(&Tasks, u32, Post<Answer>) -> Result<(), String>;

pub struct Print {
    pub pages: BTreeMap<u32, PrintPage>,
    /// Number of the newest tab.
    pub last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    /// None where only files can be written.
    pub printing: Option<Arc<dyn Printing>>,
    /// The one that was used last.
    printer: Option<Printer>,
    pub dialog: Dialog,
    /// Every thread that prints has a copy.
    writing: Arc<()>,
    closed: BTreeSet<u32>,
    /// The page for the film printers.
    pub printers: printers::Printers,
    /// Those of the study that is about to be printed, if a viewer shows it.
    pub rois: Option<Sheet>,
}

impl Default for Print {
    fn default() -> Self {
        #[cfg(windows)]
        let printing: Option<Arc<dyn Printing>> = Some(Arc::new(windows::Windows));
        #[cfg(not(windows))]
        let printing = None;
        Self {
            pages: BTreeMap::new(),
            last: 0,
            mail: None,
            printing,
            printer: None,
            dialog,
            writing: Arc::default(),
            closed: BTreeSet::new(),
            printers: Default::default(),
            rois: None,
        }
    }
}

/// The tab with the film printers. No page of a print has this number.
pub const PRINTERS: u32 = u32::MAX;

fn dialog(tasks: &Tasks, tab: u32, post: Post<Answer>) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let file = rfd::AsyncFileDialog::new()
        .set_title("Save the pages as PDF")
        .add_filter("PDF", &["pdf"])
        .set_file_name("Images.pdf")
        .save_file();
    tasks.detached("print-dialog", move |_| {
        let picked = pollster::block_on(file).map(|f| f.path().to_owned());
        post.send(Answer(tab, Step::Picked(picked)));
    })
}

fn choose_certificate(
    tasks: &Tasks,
    tab: u32,
    file: CertificateFile,
    post: Post<Answer>,
) -> Result<(), String> {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("File in the PEM format")
        .pick_file();
    tasks.detached("print-dialog", move |_| {
        if let Some(picked) = pollster::block_on(dialog) {
            post.send(Answer(
                tab,
                Step::Certificate(file, picked.path().to_owned()),
            ));
        }
    })
}

impl Print {
    /// For a test that has waited too long.
    #[cfg(test)]
    pub fn waits_for(&self) -> String {
        let pages = self.pages.iter();
        let all = pages.map(|(tab, p)| format!("print {tab}: {}", p.waits_for()));
        all.collect::<Vec<_>>().join("; ")
    }

    /// Before each frame, and before anything that waits is printed: compares the pages with
    /// the ROIs of the studies that are open.
    pub fn look_at_rois<'a>(
        &mut self,
        rois: impl Fn(StudyId) -> Option<&'a Rois>,
        settings: &RoiSettings,
    ) {
        for (tab, page) in &mut self.pages {
            if !self.closed.contains(tab) {
                let rois = rois(page.study).filter(|r| r.can_be_printed());
                page.look_at_rois(rois, settings);
            }
        }
    }

    /// The page for pictures of a window for volumes. Only their tab holds them, so there is no
    /// such page any more after the next start.
    fn open_made(&mut self, made: Arc<Made>, cx: &FeatureContext) {
        let tab = self.last + 1;
        self.rois = None;
        self.open(tab, made.study, None, cx);
        if let Some(page) = self.pages.get_mut(&tab) {
            page.take_made(made);
        }
        cx.services.ask(Request::Show(FeatureTab(Kind::Print, tab)));
    }

    fn open(&mut self, tab: u32, study: StudyId, shown: Option<SavedView>, cx: &FeatureContext) {
        let Some(post) = self.mail.as_ref().map(|m| m.0.clone()) else {
            return;
        };
        self.last = self.last.max(tab);
        let page = PrintPage::new(
            tab,
            study,
            shown,
            post,
            Arc::clone(&self.writing),
            self.printing.clone(),
            self.printer.clone(),
            self.rois.take(),
            cx,
        );
        self.pages.insert(tab, page);
    }
}

impl Feature for Print {
    fn name(&self) -> &'static str {
        "Print"
    }

    fn title(&self, tab: u32) -> String {
        if tab == PRINTERS {
            return "Film printers".into();
        }
        let page = self.pages.get(&tab);
        page.map_or(self.name().into(), |p| p.title.clone())
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(Answer(tab, step)) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            if tab == PRINTERS {
                self.printers.receive(step);
                continue;
            }
            if let Step::Chosen(Ok(Some(printer))) = &step {
                self.printer = Some(printer.clone());
            }
            if let Some(page) = self.pages.get_mut(&tab) {
                page.receive(step, cx);
            }
        }
        if let (Some(file), Some((post, _))) = (self.printers.wants_certificate.take(), &self.mail)
        {
            let asked = choose_certificate(cx.services.tasks, PRINTERS, file, post.clone());
            if let Some(editor) = &mut self.printers.editor {
                editor.wrong = asked.err();
            }
        }
        let gone = |tab: &u32, page: &PrintPage| self.closed.contains(tab) && !page.is_running();
        self.pages.retain(|tab, page| !gone(tab, page));
        for (tab, page) in &mut self.pages {
            if self.closed.contains(tab) {
                continue;
            }
            page.logic(cx);
            if let (Some(file), Some((post, _))) = (page.wants_certificate.take(), &self.mail) {
                let asked = choose_certificate(cx.services.tasks, *tab, file, post.clone());
                page.wrong = asked.err();
            }
            if std::mem::take(&mut page.wants_file)
                && let Some((post, _)) = &self.mail
            {
                match (self.dialog)(cx.services.tasks, *tab, post.clone()) {
                    Ok(()) => page.picking = true,
                    Err(e) => page.wrong = Some(e),
                }
            }
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        let (study, shown, is_made) = match &command {
            Command::Made(made) => (made.study, None, true),
            Command::Print { study, shown } => (*study, shown.as_deref(), false),
            _ => return,
        };
        for (tab, old) in &self.pages {
            if self.closed.contains(tab) {
                continue;
            }
            let tab = FeatureTab(Kind::Print, *tab);
            match old.fate(study, shown, is_made) {
                Fate::Stays => {}
                Fate::IsTheOne => {
                    self.rois = None;
                    cx.services.ask(Request::Show(tab));
                    return;
                }
                Fate::Goes => cx.services.ask(Request::Close(tab)),
            }
        }
        if let Command::Made(made) = command {
            self.open_made(made, cx);
            return;
        }
        if let Command::Print { study, shown } = command {
            let tab = self.last + 1;
            self.open(tab, study, shown.map(|s| *s), cx);
            cx.services.ask(Request::Show(FeatureTab(Kind::Print, tab)));
        }
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if tab == PRINTERS {
            let post = self.mail.as_ref().map(|m| &m.0);
            return self.printers.ui(ui, post, cx);
        }
        match self.pages.get_mut(&tab) {
            Some(page) => page.ui(ui, cx),
            None => theme::notice(ui, ui.max_rect(), "Nothing to print", "", theme::DIM),
        }
    }

    /// What is being printed goes on.
    fn tab_closed(&mut self, tab: u32) {
        if let Some(page) = self.pages.get_mut(&tab) {
            page.hide();
            self.closed.insert(tab);
        }
    }

    fn activity(&self) -> Vec<Activity> {
        let running = self.pages.iter().filter_map(|(tab, page)| {
            let [done, pages] = page.progress()?;
            Some(Activity {
                title: "Printing".into(),
                detail: format!("{done} of {pages} pages"),
                part: Some(done as f32 / pages.max(1) as f32),
                tab: Some(FeatureTab(Kind::Print, *tab)),
            })
        });
        running.collect()
    }

    fn status(&mut self, ui: &mut Ui, _: &mut FeatureContext) {
        for page in self.pages.values() {
            if let Some([done, pages]) = page.progress() {
                ui.colored_label(theme::DIM, format!("Printing, {done} of {pages} pages"));
            }
        }
    }

    fn has_status(&self) -> bool {
        self.pages.values().any(|p| p.progress().is_some())
    }

    fn settled(&self) -> bool {
        let open = self
            .pages
            .iter()
            .filter(|(tab, _)| !self.closed.contains(tab));
        self.printers.settled() && open.into_iter().all(|(_, page)| page.settled())
    }

    fn begin_close(&mut self) {
        self.pages.values().for_each(PrintPage::cancel);
    }

    fn closing(&self) -> Option<&'static str> {
        (Arc::strong_count(&self.writing) > 1 + self.pages.len()).then_some("Stopping the printing")
    }

    fn save(&self) -> Value {
        let open = self
            .pages
            .iter()
            .filter(|(tab, page)| !self.closed.contains(tab) && page.made.is_none());
        let pages = open.map(|(tab, page)| {
            let (what, series) = match page.what {
                What::Shown => ("shown", None),
                What::Image => ("image", None),
                What::KeyImages | What::KeyImagesOfPatient => ("keys", None),
                What::AllSeries => ("all", None),
                What::Series(id) => ("series", Some(id.0)),
            };
            json!({
                "tab": tab,
                "study": page.study.0,
                "shown": page.shown,
                "what": what,
                "series": series,
                "every": page.every,
                "patient": page.patient,
                "rois": page.rois,
            })
        });
        Value::Array(pages.collect())
    }

    fn restore(&mut self, saved: &Value, cx: &mut FeatureContext) {
        for value in saved.as_array().into_iter().flatten() {
            let tab = value["tab"].as_u64().and_then(|n| u32::try_from(n).ok());
            let (Some(tab), Some(study)) = (tab, value["study"].as_i64()) else {
                continue;
            };
            let shown = Option::<SavedView>::deserialize(&value["shown"]);
            let mut shown = shown.unwrap_or_default();
            if let Some(view) = &mut shown {
                view.follow_order(cx.services.library);
            }
            self.open(tab, StudyId(study), shown, cx);
            let Some(page) = self.pages.get_mut(&tab) else {
                continue;
            };
            let what = match (value["what"].as_str(), value["series"].as_i64()) {
                (Some("shown"), _) if page.shown.is_some() => What::Shown,
                (Some("image"), _) if page.shown.is_some() => What::Image,
                (Some("keys"), _) => What::KeyImages,
                (Some("series"), Some(id)) => What::Series(SeriesId(id)),
                _ => What::AllSeries,
            };
            page.choose(what, cx);
            page.keep();
            page.every = value["every"]
                .as_u64()
                .map_or(1, |n| n.clamp(1, 1000) as usize);
            page.rois = value["rois"].as_bool().unwrap_or(page.rois);
            // Hidden stays hidden.
            page.patient &= value["patient"].as_bool().unwrap_or(false);
        }
    }
}
