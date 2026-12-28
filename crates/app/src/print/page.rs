//! The tab: what to print and how, the pages as they will be, and the button.

use super::collect::{Collected, Order, What, collect, has_parts};
use super::dicom;
use super::editor::{CertificateFile, Editor, Wish};
use super::printer::{Note, Output, PdfFile, PerSheet, Printer, Printing, SIZES, sheet};
use super::work::{Images, preview, print};
use super::{Answer, Settings};
use crate::browser::series_title;
use crate::feature::{Fate, FeatureContext, Request, titled};
use crate::films;
use crate::made::Made;
use crate::pacs::widgets::{
    Answered, button, count, hint, main_button, named, page, page_look, part, question, title, warn,
};
use crate::roi::{Drawing, InLibrary, Rois, Settings as RoiSettings, Sheet, is_roi_series};
use crate::tasks::Post;
use crate::theme;
use crate::viewer::SavedView;
use eframe::egui::text::FontDefinitions;
use eframe::egui::{
    self, Color32, ColorImage, ComboBox, DragValue, Frame, Label, Margin, RadioButton, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
    ViewportId, WidgetInfo, pos2, vec2,
};
use egui_system_font_provider::SystemFontProvider;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_dicom_print::{About, Color, Printer as DicomPrinter, about};
use viewer_engine::{CancelToken, Grid, Identity};
use viewer_film::{Error, Film, Layout, Paper, Picture, Scale, Scaling, Typesetter, Unseen};
use viewer_library::{FilesHeld, SeriesRow, StudyId};

/// More pages than this are printed only after a question.
pub const MANY: usize = 50;
/// Dots per inch of an enlarged page on the screen.
const LARGE: f64 = 200.0;
/// The colour of drawings in the viewer.
const OVERLAY: [u8; 3] = [0xff, 0xd8, 0x4a];

/// Results of other threads for one tab.
pub enum Step {
    Series(Result<Vec<SeriesRow>, String>),
    /// Of the images, how many are read and how many there are.
    Collecting(u32, usize, usize),
    /// With the ROIs of the study.
    Collected(u32, Result<Collected, String>, Result<Arc<Sheet>, String>),
    /// Whether the library still has the ROIs that these images were read with.
    Looked(u32, Result<InLibrary, String>),
    /// What of the ROIs is missing on the pages of a film.
    Checked(u32, Unseen),
    /// The usual printer.
    Usual(Result<Option<Printer>, String>),
    Chosen(Result<Option<Printer>, String>),
    Turned(Result<Printer, String>),
    Preview(Drawn, Result<ColorImage, Error>),
    /// The file for a PDF.
    Picked(Option<PathBuf>),
    /// Pages that are done.
    Progress(usize),
    /// What the printer has said about the job.
    Notes(Vec<Note>),
    /// The answer of a DICOM printer to a question, with its number.
    Asked(u32, Result<About, String>),
    Certificate(CertificateFile, PathBuf),
    Done(Report),
}

/// Which film, by its number, which page, and dots per inch.
pub type Drawn = (u32, usize, u32);

/// What became of the pages.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Printed {
        pages: usize,
        /// Images that could not be read.
        missing: usize,
        file: Option<PathBuf>,
    },
    Stopped,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Printer,
    Pdf,
}

struct Collecting {
    number: u32,
    cancel: CancelToken,
    done: usize,
    total: usize,
}

struct Running {
    cancel: CancelToken,
    done: usize,
    pages: usize,
}

/// What the pages depend on, besides the images.
#[derive(Clone, PartialEq)]
struct Form {
    images: u32,
    paper: Paper,
    layout: Layout,
    rois: bool,
    /// The printer has no colours.
    grey: bool,
}

pub struct PrintPage {
    number: u32,
    /// Of the tab.
    pub title: String,
    /// Something was chosen here that is on no paper yet.
    touched: bool,
    post: Post<Answer>,
    writing: Arc<()>,
    pub printing: Option<Arc<dyn Printing>>,
    images: Arc<Images>,
    fonts: FontDefinitions,
    pub study: StudyId,
    /// The images are read as long as the tab is open.
    _held: FilesHeld,
    pub shown: Option<SavedView>,
    /// Pictures of a window for volumes, and nothing else is printed.
    pub made: Option<Arc<Made>>,
    series: Option<Result<Vec<SeriesRow>, String>>,

    // The choices.
    pub what: What,
    pub every: usize,
    pub same_part: bool,
    pub patient: bool,
    /// With measurements.
    pub rois: bool,
    pub form: Settings,
    /// Of the system, or a DICOM printer.
    pub printer: Option<Printer>,
    /// The one of the system, also while a DICOM printer is chosen.
    system: Option<Printer>,
    /// The settings of a DICOM printer are in the column.
    pub editor: Option<Editor>,
    checks: u32,
    pub wants_certificate: Option<CertificateFile>,
    smooth: bool,
    shutter: bool,

    collecting: Option<Collecting>,
    /// What the images were collected for.
    asked: Option<Order>,
    orders: u32,
    collected: Option<Result<Collected, String>>,
    /// None until they are read.
    sheet: Option<Result<Arc<Sheet>, String>>,
    /// ROIs that are others now than on the pages.
    changed: usize,
    /// The study is open, so its ROIs there count and not those of the library.
    in_viewer: bool,
    /// The present ROIs are wanted.
    renew: bool,
    looking: bool,
    looked: Instant,
    film: Option<(Form, Result<Arc<Film>, String>)>,
    films: u32,
    /// What is missing of the ROIs, and in which film.
    checked: Option<(u32, Unseen)>,
    /// The page on the screen, from 0.
    pub page: usize,
    pub large: bool,
    drawing: Option<(Drawn, CancelToken)>,
    drawn: Option<(Drawn, TextureHandle)>,
    not_drawn: Option<(Drawn, String)>,
    /// The printer is asked for something.
    waiting: bool,
    /// Its driver does not turn the paper.
    stuck: Option<bool>,
    /// The question about many pages.
    pub asking: Option<Target>,
    /// A file is wanted before the next frame.
    pub wants_file: bool,
    /// The dialog for it is open.
    pub picking: bool,
    running: Option<Running>,
    pub report: Option<Report>,
    pub notes: Vec<Note>,
    pub wrong: Option<String>,
}

impl PrintPage {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        number: u32,
        study: StudyId,
        shown: Option<SavedView>,
        post: Post<Answer>,
        writing: Arc<()>,
        printing: Option<Arc<dyn Printing>>,
        printer: Option<Printer>,
        sheet: Option<Sheet>,
        cx: &FeatureContext,
    ) -> Self {
        let some =
            |v: &SavedView| v.study() == Some(study) && v.pictures().iter().any(Option::is_some);
        let shown = shown.filter(some);
        let viewer = &cx.settings.viewer;
        let mut page = Self {
            _held: cx.services.library.hold_files(),
            number,
            title: titled("Print", cx.services.library, study),
            touched: false,
            post,
            writing,
            printing,
            images: Arc::default(),
            fonts: FontDefinitions::default(),
            study,
            series: None,
            what: match shown {
                Some(_) => What::Shown,
                None => What::AllSeries,
            },
            shown,
            made: None,
            every: 1,
            same_part: true,
            patient: !viewer.hide_identity,
            rois: sheet.as_ref().map_or(viewer.rois.shown, |s| s.shown),
            form: cx.settings.print.clone(),
            system: printer.clone(),
            printer,
            editor: None,
            checks: 0,
            wants_certificate: None,
            smooth: viewer.smooth,
            shutter: viewer.shutter,
            collecting: None,
            asked: None,
            orders: 0,
            collected: None,
            sheet: sheet.map(|s| Ok(Arc::new(s))),
            changed: 0,
            in_viewer: false,
            renew: false,
            looking: false,
            looked: Instant::now(),
            film: None,
            films: 0,
            checked: None,
            page: 0,
            large: false,
            drawing: None,
            drawn: None,
            not_drawn: None,
            waiting: false,
            stuck: None,
            asking: None,
            wants_file: false,
            picking: false,
            running: None,
            report: None,
            notes: Vec::new(),
            wrong: None,
        };
        page.suggest(cx);
        let print = &cx.settings.print;
        let mut known = print.dicom_printers.iter();
        if let Some(last) = known.find(|p| Some(&p.name) == print.dicom.as_ref()) {
            page.use_dicom(last.clone());
        }
        let library = cx.services.library.clone();
        page.work(cx, "print-series", move || {
            let mut rows = library.series(study).map_err(|e| e.to_string());
            if let Ok(rows) = &mut rows {
                rows.retain(|r| !is_roi_series(r));
            }
            Step::Series(rows)
        });
        if page.system.is_none() {
            page.ask_printer(cx, |printing, _| Step::Usual(printing.usual()));
        }
        page
    }

    /// Prints these pictures instead of images of the study.
    pub fn take_made(&mut self, made: Arc<Made>) {
        [self.form.rows, self.form.columns] = made.grid();
        self.form.landscape = self.form.columns > self.form.rows;
        // Those of the window are measurements, and they are drawn like ROIs.
        self.rois = true;
        self.what = What::Shown;
        self.made = Some(made);
    }

    /// Runs on another thread and answers this tab.
    fn work(
        &mut self,
        cx: &FeatureContext,
        name: &str,
        job: impl FnOnce() -> Step + Send + 'static,
    ) {
        let (post, number) = (self.post.clone(), self.number);
        let started = cx.services.tasks.detached(name, move |_| {
            post.send(Answer(number, job()));
        });
        if let Err(e) = started {
            self.wrong = Some(e);
        }
    }

    fn ask_printer(
        &mut self,
        cx: &FeatureContext,
        job: impl FnOnce(&dyn Printing, Option<&Printer>) -> Step + Send + 'static,
    ) {
        let Some(printing) = self.printing.clone().filter(|_| !self.waiting) else {
            return;
        };
        self.waiting = true;
        let printer = self.system.clone();
        self.work(cx, "print-setup", move || job(&*printing, printer.as_ref()));
    }

    /// Rows and columns that suit what is printed.
    fn suggest(&mut self, cx: &FeatureContext) {
        [self.form.rows, self.form.columns] = match (&self.shown, self.what) {
            (Some(view), What::Shown) => {
                let [rows, columns] = view.grid();
                let pictures = view.pictures();
                let images = pictures.iter().flatten().map(|p| p.images);
                let most = |i| images.clone().map(|n| n[i]).max().unwrap_or(1);
                let [rows, columns] = [rows * most(0), columns * most(1)];
                self.form.landscape = columns > rows;
                [rows, columns]
            }
            (_, What::Image) => [1, 1],
            _ => [cx.settings.print.rows, cx.settings.print.columns],
        };
    }

    /// Before each frame, with the ROIs of the study if it is open.
    pub fn look_at_rois(&mut self, rois: Option<&Rois>, settings: &RoiSettings) {
        self.in_viewer = rois.is_some();
        if std::mem::take(&mut self.renew) {
            // From the library when the study is not open.
            let now = rois.and_then(|r| r.for_paper(settings));
            self.sheet = now.map(|s| Ok(Arc::new(s)));
            self.changed = 0;
            // Nothing that is on its way belongs to the new pages.
            if let Some(old) = self.collecting.take() {
                old.cancel.cancel();
            }
            self.orders += 1;
            (self.asked, self.collected) = (None, None);
        }
        if let (Some(rois), Some(Ok(sheet))) = (rois, &mut self.sheet) {
            self.changed = rois.changed_since(sheet, settings);
        }
    }

    /// Asks the library from time to time, for as long as somebody looks at the pages.
    fn look_into_library(&mut self, cx: &FeatureContext) {
        const PAUSE: Duration = Duration::from_secs(2);
        let Some(Ok(sheet)) = &self.sheet else {
            return;
        };
        if self.looking || self.collecting.is_some() || self.is_running() {
            return;
        }
        let ctx = cx.services.tasks.bus.ctx();
        ctx.request_repaint_after(PAUSE);
        if self.looked.elapsed() < PAUSE {
            return;
        }
        (self.looking, self.looked) = (true, Instant::now());
        let look = look(sheet, self.study, self.in_viewer, cx);
        let number = self.orders;
        self.work(cx, "print-look", move || Step::Looked(number, look()));
    }

    /// ROIs that have changed since the pages were made. Nothing is printed then.
    #[cfg(test)]
    pub fn changed(&self) -> usize {
        self.changed
    }

    // Commands, used by the widgets, the tests and `--flow`.

    /// Makes the pages again, with the ROIs as they are now.
    pub fn renew(&mut self) {
        self.renew = true;
        self.asking = None;
    }

    pub fn choose(&mut self, what: What, cx: &FeatureContext) {
        if self.what != what {
            self.what = what;
            self.page = 0;
            self.suggest(cx);
        }
    }

    /// The dialog of the system.
    pub fn choose_printer(&mut self, cx: &FeatureContext) {
        self.wrong = None;
        self.ask_printer(cx, |printing, now| Step::Chosen(printing.choose(now)));
    }

    /// Takes a DICOM printer. It is not asked.
    fn use_dicom(&mut self, settings: DicomPrinter) {
        match dicom::printer(Arc::new(settings), self.form.landscape) {
            Ok(printer) => self.printer = Some(printer),
            Err(e) => {
                self.printer = self.system.clone();
                self.wrong = Some(e);
            }
        }
    }

    fn dicom(&self) -> Option<&dicom::Sheet> {
        self.printer.as_ref()?.dicom.as_ref()
    }

    /// Changes to a DICOM printer by its name, or back to that of the system or to files.
    pub fn choose_dicom(&mut self, name: Option<&str>, cx: &mut FeatureContext) {
        (self.wrong, self.report, self.asking) = (None, None, None);
        self.notes.clear();
        let print = &mut cx.settings.print;
        let mut all = print.dicom_printers.iter();
        let found = all.find(|p| Some(p.name.as_str()) == name).cloned();
        print.dicom = found.as_ref().map(|p| p.name.clone());
        match found {
            Some(settings) => self.use_dicom(settings),
            None => self.printer = self.system.clone(),
        }
        cx.services.ask(Request::SaveSettings);
    }

    /// Shows the settings of a DICOM printer, or empty ones for a new one.
    pub fn edit(&mut self, printer: Option<&DicomPrinter>) {
        self.checks += 1;
        self.editor = Some(Editor::new(printer, self.checks));
    }

    /// Asks the DICOM printer in the editor how it is. It prints nothing.
    pub fn check_printer(&mut self, cx: &FeatureContext) {
        let others = &cx.settings.print.dicom_printers;
        let Some(editor) = &mut self.editor else {
            return;
        };
        let printer = match editor.read(others) {
            Ok(printer) => printer,
            Err(e) => {
                editor.wrong = Some(e);
                return;
            }
        };
        let cancel = CancelToken::default();
        self.checks += 1;
        (editor.wrong, editor.checked) = (None, None);
        (editor.checks, editor.checking) = (self.checks, Some(cancel.clone()));
        let number = self.checks;
        self.work(cx, "print-check-printer", move || {
            let answer = about(&printer, dicom::stop(&cancel));
            Step::Asked(number, answer.map_err(|e| e.to_string()))
        });
    }

    /// Keeps what is in the editor, and takes that printer.
    pub fn save_printer(&mut self, cx: &mut FeatureContext) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let all = &mut cx.settings.print.dicom_printers;
        let printer = match editor.read(all) {
            Ok(printer) => printer,
            Err(e) => {
                editor.wrong = Some(e);
                return;
            }
        };
        let old = editor.old.take();
        let name = printer.name.clone();
        match all.iter_mut().find(|p| Some(&p.name) == old.as_ref()) {
            Some(place) => *place = printer,
            None => all.push(printer),
        }
        self.editor = None;
        self.choose_dicom(Some(&name), cx);
    }

    fn remove_printer(&mut self, cx: &mut FeatureContext) {
        let old = self.editor.take().and_then(|mut e| e.old.take());
        let all = &mut cx.settings.print.dicom_printers;
        all.retain(|p| Some(&p.name) != old.as_ref());
        self.choose_dicom(None, cx);
    }

    /// Settings of a DICOM printer can change in another tab, and its film is turned here.
    fn follow_dicom(&mut self, cx: &FeatureContext) {
        let Some(sheet) = self.dicom().filter(|_| !self.is_running()) else {
            return;
        };
        let mut all = cx.settings.print.dicom_printers.iter();
        match all.find(|p| p.name == sheet.settings.name) {
            Some(now) if *now == *sheet.settings && sheet.landscape == self.form.landscape => {}
            Some(now) => self.use_dicom(now.clone()),
            None => self.printer = self.system.clone(),
        }
    }

    /// The system has answered.
    fn system_is(&mut self, printer: Option<Printer>) {
        self.waiting = false;
        if self.dicom().is_none() {
            self.printer = printer.clone();
        }
        self.system = printer;
    }

    /// Prints what the preview shows, or first asks about many pages or for a file.
    pub fn start(&mut self, to: Target, cx: &mut FeatureContext) {
        self.asking = None;
        if self.ready(to) {
            match self.pages() > MANY {
                true => self.asking = Some(to),
                false => self.go(to, cx),
            }
        }
    }

    /// After the question.
    pub fn go(&mut self, to: Target, cx: &mut FeatureContext) {
        self.asking = None;
        if !self.ready(to) {
            return;
        }
        (self.wrong, self.report) = (None, None);
        self.notes.clear();
        // For the next time. What a view had is not a habit.
        let [rows, columns] = match self.what {
            What::Shown | What::Image => {
                let old = &cx.settings.print;
                [old.rows, old.columns]
            }
            _ => [self.form.rows, self.form.columns],
        };
        cx.settings.print = Settings {
            rows,
            columns,
            // They may have changed in another tab.
            dicom_printers: std::mem::take(&mut cx.settings.print.dicom_printers),
            dicom: cx.settings.print.dicom.take(),
            ..self.form.clone()
        };
        cx.services.ask(Request::SaveSettings);
        match to {
            Target::Pdf => self.wants_file = true,
            Target::Printer => {
                let Some(printer) = self.printer.clone() else {
                    return;
                };
                if let Some(sheet) = printer.dicom.clone() {
                    let exact = self.true_size();
                    let open = move |stop: &CancelToken| dicom::open(&printer, &sheet, exact, stop);
                    return self.run(cx, None, open);
                }
                let Some(printing) = self.printing.clone() else {
                    return;
                };
                self.run(cx, None, move |_| {
                    let output = printing.open(&printer)?;
                    if output.surface() != printer.surface {
                        return Err("The printer has other paper than before. Choose it again, \
                                    and look at the preview."
                            .into());
                    }
                    Ok(output)
                });
            }
        }
    }

    /// The PDF without the dialog for its name.
    pub fn save_to(&mut self, mut path: PathBuf, cx: &FeatureContext) {
        if path.extension().is_none() {
            path.set_extension("pdf");
            // The dialog has asked about the other name only.
            if path.exists() {
                self.wrong = Some("There is a file with this name already.".into());
                return;
            }
        }
        if !self.ready(Target::Pdf) {
            self.wrong = Some("The pages have changed. Look at them, and save again.".into());
            return;
        }
        let Some(film) = self.film().cloned() else {
            return;
        };
        let file = path.clone();
        self.run(cx, Some(path), move |_| {
            let made = PdfFile::create(&file, film.paper());
            Ok(Box::new(made.map_err(|e| e.to_string())?))
        });
    }

    fn run(
        &mut self,
        cx: &FeatureContext,
        file: Option<PathBuf>,
        open: impl FnOnce(&CancelToken) -> Result<Box<dyn Output>, String> + Send + 'static,
    ) {
        let Some(film) = self.film().cloned() else {
            return;
        };
        let cancel = CancelToken::default();
        let (stop, writing) = (cancel.clone(), Arc::clone(&self.writing));
        let (post, number) = (self.post.clone(), self.number);
        let fonts = self.fonts.clone();
        let pages = film.pages();
        let sheet = self.sheet.as_ref().and_then(|s| s.as_ref().ok());
        let look = sheet.map(|s| look(s, self.study, self.in_viewer, cx));
        let images = self.orders;
        let is_dicom = file.is_none() && self.dicom().is_some();
        let started = cx.services.tasks.detached("print", move |_| {
            let _writing = writing;
            let all = || -> Result<usize, String> {
                // They may have changed since the last look.
                if let Some(look) = look {
                    let found = look().map_err(|e| {
                        format!("nothing was printed, because the ROIs cannot be read now: {e}")
                    })?;
                    let changed = matches!(found, InLibrary::Changed(_));
                    post.send(Answer(number, Step::Looked(images, Ok(found))));
                    if changed {
                        return Err("nothing was printed, because ROIs have changed.".into());
                    }
                }
                let output = open(&stop)?;
                let mut texts = typesetter(fonts);
                // Nothing that is printed comes from the memory of the preview.
                let source = films::source();
                let progress = |done| post.send(Answer(number, Step::Progress(done)));
                let done = print(&film, &source, output, &mut texts, &stop, progress);
                let (missing, notes) = done.map_err(|e| match e {
                    // It says all by itself.
                    Error::Output(why) if is_dicom => why,
                    e => e.to_string(),
                })?;
                post.send(Answer(number, Step::Notes(notes)));
                Ok(missing)
            };
            let report = match all() {
                Ok(missing) => Report::Printed {
                    pages,
                    missing,
                    file,
                },
                Err(e)
                    if stop.is_cancelled()
                        || e == Error::Cancelled.to_string()
                        || e == "Cancelled." =>
                {
                    Report::Stopped
                }
                Err(e) => Report::Failed(e),
            };
            post.send(Answer(number, Step::Done(report)));
        });
        match started {
            Ok(()) => {
                self.running = Some(Running {
                    cancel,
                    done: 0,
                    pages,
                });
            }
            Err(e) => self.wrong = Some(e),
        }
    }

    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.cancel();
        }
    }

    /// The tab is gone: nobody looks at its pages any more.
    pub fn hide(&mut self) {
        if let Some((_, cancel)) = &self.drawing {
            cancel.cancel();
        }
        if let Some(collecting) = &self.collecting {
            collecting.cancel.cancel();
        }
        self.images = Arc::default();
        self.drawn = None;
    }

    // State

    pub fn film(&self) -> Option<&Arc<Film>> {
        self.film.as_ref()?.1.as_ref().ok()
    }

    pub fn pages(&self) -> usize {
        self.film().map_or(0, |f| f.pages())
    }

    /// Why there are no pages.
    pub fn trouble(&self) -> Option<&str> {
        match (&self.collected, &self.film) {
            (Some(Err(e)), _) | (_, Some((_, Err(e)))) => Some(e),
            _ => self.not_drawn.as_ref().map(|n| n.1.as_str()),
        }
    }

    /// What becomes of its place when another page is asked for.
    pub fn fate(&self, study: StudyId, shown: Option<&SavedView>, made: bool) -> Fate {
        let of_study = self.study == study && self.made.is_none() && !made;
        let busy = self.running.is_some() || self.picking || self.waiting || self.asking.is_some();
        let is_done = matches!(self.report, Some(Report::Printed { .. }));
        match () {
            _ if busy || self.editor.is_some() => Fate::Stays,
            _ if self.touched && of_study && self.shown.as_ref() == shown => Fate::IsTheOne,
            _ if self.touched => Fate::Stays,
            _ if is_done || of_study => Fate::Goes,
            _ => Fate::Stays,
        }
    }

    /// Its choices are those of the user.
    pub fn keep(&mut self) {
        self.touched = true;
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Pages that are done, and all.
    pub fn progress(&self) -> Option<[usize; 2]> {
        self.running.as_ref().map(|r| [r.done, r.pages])
    }

    /// The film is that of the choices, and a page of it is on the screen.
    fn is_seen(&self) -> bool {
        let same = self.film.as_ref().is_some_and(|f| f.0 == self.wanted());
        let of_order = self.asked.as_ref() == Some(&self.order()) && self.collecting.is_none();
        let seen = self.drawn.as_ref().is_some_and(|d| d.0.0 == self.films);
        let checked = self.checked.is_some_and(|c| c.0 == self.films);
        same && of_order && seen && checked && self.film().is_some()
    }

    pub fn ready(&self, to: Target) -> bool {
        let there = match to {
            Target::Pdf => true,
            Target::Printer => self.printer.is_some() && self.refused().is_none(),
        };
        there
            && self.changed == 0
            && !self.renew
            && self.is_seen()
            && !self.is_running()
            && !self.waiting
            && !self.picking
            && self.editor.is_none()
    }

    /// What the user has to know about the ROIs before anything is printed.
    pub fn about_rois(&self) -> Vec<String> {
        let sheet = match &self.sheet {
            Some(Ok(sheet)) => sheet,
            Some(Err(why)) if self.rois => {
                return vec![format!(
                    "The ROIs of the study cannot be read, so none is printed: {why}"
                )];
            }
            _ => return Vec::new(),
        };
        let rois = |n: usize| count(n, "ROI", "ROIs");
        let are = |n: usize| count(n, "ROI is", "ROIs are");
        if !self.rois {
            let all = sheet.len() + sheet.left_out;
            let off = || format!("{} not printed, because that is switched off.", are(all));
            return (all > 0).then(off).into_iter().collect();
        }
        let mut out = Vec::new();
        let mut say = |n: usize, text: &dyn Fn(usize) -> String| {
            if n > 0 {
                out.push(text(n));
            }
        };
        say(sheet.left_out, &|n| {
            format!("{} not printed, because no image can show them.", are(n))
        });
        if let Some(Ok(collected)) = &self.collected {
            say(collected.elsewhere, &|n| {
                format!("{} on images that are not printed.", are(n))
            });
            let printed = || collected.drawings.iter().flat_map(|d| d.iter());
            if !self.patient {
                let names = printed().filter(|d| d.has_name() && !d.is_text).count();
                say(names, &|n| format!("{} printed without the name.", are(n)));
                say(printed().filter(|d| d.is_text).count(), &|n| {
                    let texts = count(n, "text ROI is", "text ROIs are");
                    format!("{texts} not printed, because the text may name the patient.")
                });
            }
            if !sheet.values {
                say(printed().count(), &|n| {
                    format!(
                        "{} printed without values, which are switched off in the viewer.",
                        are(n)
                    )
                });
            }
        }
        if let Some((_, unseen)) = self.checked.filter(|c| c.0 == self.films) {
            say(unseen.outside, &|n| {
                format!("{} outside the part of the image that is printed.", are(n))
            });
            say(unseen.no_room, &|n| {
                format!(
                    "The text of {} has no room on the image and is not printed. Choose fewer rows or \
                     columns.",
                    rois(n)
                )
            });
        }
        out.extend(sheet.notes.iter().cloned());
        out
    }

    /// What the user has chosen, where there is one.
    fn true_size(&self) -> bool {
        self.form.true_size && self.made.as_ref().is_none_or(|m| m.has_scale)
    }

    /// Why the printer cannot be used like this.
    fn refused(&self) -> Option<String> {
        if self.dicom().is_some() && !self.patient {
            return Some(
                "Every film names its patient. Switch on \"Name, ID and date of birth\", or save \
                 the pages as PDF."
                    .into(),
            );
        }
        let printer = self.printer.as_ref().filter(|_| self.true_size())?;
        if let PerSheet::Known(pages @ 2..) = printer.per_sheet {
            return Some(format!(
                "The printer puts {pages} pages on each sheet, which makes them smaller. Images \
                 in true size need one page per sheet: choose the printer again and change it \
                 there."
            ));
        }
        let percent = printer.percent?;
        Some(format!(
            "The printer is set to {percent} %. Images in true size need 100 %: choose the \
             printer again and change it there."
        ))
    }

    /// Whether the images are in true size is only seen on the paper.
    fn is_doubtful(&self) -> bool {
        let unknown = |p: &Printer| p.per_sheet == PerSheet::Unknown;
        self.true_size() && self.printer.as_ref().is_some_and(unknown)
    }

    pub fn settled(&self) -> bool {
        if self.asked.as_ref() != Some(&self.order()) || self.collecting.is_some() {
            return false;
        }
        let done = self.is_seen() || self.trouble().is_some();
        let page = self.drawn.as_ref().is_none_or(|d| d.0.1 == self.page);
        let asks = self.editor.as_ref().is_some_and(|e| e.checking.is_some());
        done && page
            && !asks
            && !self.renew
            && self.drawing.is_none()
            && !self.waiting
            && !self.is_running()
    }

    /// What is not done yet, for a test that has waited too long.
    #[cfg(test)]
    pub fn waits_for(&self) -> String {
        let asked = self.asked.as_ref() == Some(&self.order());
        let collecting = self
            .collecting
            .as_ref()
            .map(|c| (c.number, c.done, c.total));
        let film = self
            .film
            .as_ref()
            .map(|f| (f.0 == self.wanted(), f.1.is_ok()));
        format!(
            "page {}: order {} asked {asked}, collecting {collecting:?}, collected {:?}, film {} \
             (as wanted, whole) {film:?}, drawing {:?}, drawn {:?}, checked {:?}, renew {}, \
             printer awaited {}, running {}, trouble {:?}",
            self.page,
            self.orders,
            self.collected.as_ref().map(Result::is_ok),
            self.films,
            self.drawing.as_ref().map(|d| d.0),
            self.drawn.as_ref().map(|d| d.0),
            self.checked.map(|c| c.0),
            self.renew,
            self.waiting,
            self.is_running(),
            self.trouble(),
        )
    }

    fn order(&self) -> Order {
        Order {
            study: self.study,
            shown: self.shown.clone(),
            what: self.what,
            every: match self.what {
                What::Series(_) | What::AllSeries => self.every,
                _ => 1,
            },
            same_part: self.same_part,
            shutter: self.shutter,
            smooth: self.smooth,
            made: self.made.clone(),
        }
    }

    fn wanted(&self) -> Form {
        let form = &self.form;
        let settings = self.dicom().map(|d| &d.settings);
        Form {
            images: self.orders,
            paper: match &self.printer {
                Some(printer) => printer.paper,
                None => sheet(&form.paper, form.landscape),
            },
            layout: Layout {
                grid: Grid::new(form.rows, form.columns),
                scaling: match self.true_size() {
                    true => Scaling::TrueSize,
                    false => Scaling::Fit,
                },
                identity: match self.patient {
                    true => Identity::Show,
                    false => Identity::Hide,
                },
                text: form.text,
                overlays: form.overlays.then_some(OVERLAY),
                black: settings.is_some_and(|s| !s.medium.is_paper()),
                ..Layout::default()
            },
            rois: self.rois,
            grey: settings.is_some_and(|s| s.color == Color::Grey),
        }
    }

    // Work

    /// Before each frame.
    pub fn logic(&mut self, cx: &FeatureContext) {
        let order = self.order();
        if self.asked.as_ref() != Some(&order) {
            self.collect(order, cx);
        }
        self.follow_dicom(cx);
        let system = self.printer.as_ref().filter(|p| p.dicom.is_none());
        let turned = system.map(|p| p.paper.is_landscape());
        let landscape = self.form.landscape;
        if turned.is_some_and(|t| t != landscape) && self.stuck != Some(landscape) {
            self.ask_printer(cx, move |printing, now| {
                let none = || Err("There is no printer.".to_owned());
                Step::Turned(now.map_or_else(none, |p| printing.turned(p, landscape)))
            });
        }
        let form = self.wanted();
        if let Some(Ok(collected)) = &self.collected
            && self.film.as_ref().is_none_or(|f| f.0 != form)
        {
            let pictures = with_rois(collected, form.rois, self.patient);
            let film = Film::new(form.paper, form.layout.clone(), pictures);
            let film = film.map(Arc::new).map_err(|e| match e {
                Error::Empty => "There are no images to print.".into(),
                Error::NoRoom => {
                    "The paper is too small for so many images. Choose fewer rows or columns."
                        .into()
                }
                e => e.to_string(),
            });
            self.film = Some((form, film));
            self.films += 1;
            self.not_drawn = None;
            self.asking = None;
            self.page = self.page.min(self.pages().saturating_sub(1));
            self.check(cx);
        }
    }

    fn collect(&mut self, order: Order, cx: &FeatureContext) {
        if let Some(old) = self.collecting.take() {
            old.cancel.cancel();
        }
        self.orders += 1;
        self.asked = Some(order.clone());
        // Never a film of the old images under the number of the new ones.
        self.collected = None;
        let (number, cancel) = (self.orders, CancelToken::default());
        self.collecting = Some(Collecting {
            number,
            cancel: cancel.clone(),
            done: 0,
            total: 0,
        });
        let (library, images) = (cx.services.library.clone(), Arc::clone(&self.images));
        let (post, tab) = (self.post.clone(), self.number);
        let sheet = self.sheet.clone().and_then(Result::ok);
        let settings = cx.settings.viewer.rois.clone();
        self.work(cx, "print-images", move || {
            let read = || Sheet::read(&library, order.study, &settings).map(Arc::new);
            let sheet = match order.made {
                Some(_) => Ok(Arc::default()),
                None => sheet.map_or_else(read, Ok),
            };
            let rois = sheet.as_deref().ok();
            let mut last = Instant::now();
            let mut progress = |done, total| {
                if last.elapsed() > Duration::from_millis(100) {
                    last = Instant::now();
                    post.send(Answer(tab, Step::Collecting(number, done, total)));
                }
            };
            let all = collect(&library, &*images, &order, rois, &cancel, &mut progress);
            Step::Collected(number, all, sheet)
        });
    }

    /// Looks for ROIs that are not on the pages as they should be.
    fn check(&mut self, cx: &FeatureContext) {
        let Some(film) = self.film().cloned() else {
            return;
        };
        let (number, fonts) = (self.films, self.fonts.clone());
        self.work(cx, "print-check", move || {
            let mut texts = typesetter(fonts);
            let mut all = Unseen::default();
            for page in 0..film.pages() {
                all += film.unseen(page, &mut texts);
            }
            Step::Checked(number, all)
        });
    }

    pub fn receive(&mut self, step: Step, cx: &FeatureContext) {
        match step {
            Step::Series(series) => self.series = Some(series),
            Step::Collecting(number, done, total) => {
                if let Some(c) = self.collecting.as_mut().filter(|c| c.number == number) {
                    (c.done, c.total) = (done, total);
                }
            }
            Step::Collected(number, collected, sheet) => {
                if self.collecting.take_if(|c| c.number == number).is_some() {
                    // The ROIs of the study are on its images and not on those of a window.
                    self.sheet = self.made.is_none().then_some(sheet);
                    if collected.is_err() {
                        self.film = None;
                    }
                    self.collected = Some(collected);
                }
            }
            Step::Looked(images, found) => {
                self.looking = false;
                if self.in_viewer {
                    // It compares by itself as soon as it has read them.
                    if let Ok(InLibrary::Changed(_)) = found {
                        cx.services.ask(Request::StudyChanged(self.study));
                    }
                } else if images == self.orders {
                    match found {
                        Ok(InLibrary::Same) => self.changed = 0,
                        Ok(InLibrary::Equal(sheet)) => {
                            (self.sheet, self.changed) = (Some(Ok(sheet)), 0);
                        }
                        Ok(InLibrary::Changed(n)) => self.changed = n,
                        // The look before printing tells.
                        Err(_) => {}
                    }
                }
            }
            // Two may be under way, and the one of the older pages may end last.
            Step::Checked(film, _) if film != self.films => {}
            Step::Checked(film, unseen) => self.checked = Some((film, unseen)),
            Step::Usual(printer) => {
                self.waiting = false;
                match printer {
                    Ok(printer) => self.system_is(printer),
                    // It is not the user's wish, so it is no trouble either.
                    Err(e) => self.wrong = Some(format!("The usual printer cannot be used. {e}")),
                }
            }
            Step::Chosen(Ok(Some(printer))) => {
                self.stuck = None;
                if self.dicom().is_none() {
                    self.form.landscape = printer.paper.is_landscape();
                }
                self.system_is(Some(printer));
            }
            Step::Chosen(Ok(None)) => self.waiting = false,
            // It is turned when it is needed again.
            Step::Turned(_) if self.dicom().is_some() => self.waiting = false,
            Step::Turned(Ok(printer)) => {
                if printer.paper.is_landscape() != self.form.landscape {
                    self.stuck = Some(self.form.landscape);
                    self.form.landscape = printer.paper.is_landscape();
                    self.wrong = Some("This printer does not turn its paper.".into());
                }
                self.system_is(Some(printer));
            }
            Step::Chosen(Err(e)) => (self.waiting, self.wrong) = (false, Some(e)),
            Step::Turned(Err(e)) => {
                (self.waiting, self.wrong) = (false, Some(e));
                self.stuck = Some(self.form.landscape);
                if let Some(printer) = &self.printer {
                    self.form.landscape = printer.paper.is_landscape();
                }
            }
            Step::Preview(of, image) => {
                self.drawing = None;
                match image {
                    // Of a film that is not wanted any more.
                    _ if of.0 != self.films => {}
                    Ok(image) => {
                        let ctx = cx.services.tasks.bus.ctx();
                        let name = format!("print-{}", self.number);
                        let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
                        self.drawn = Some((of, texture));
                    }
                    Err(Error::Cancelled) => {}
                    Err(e) => self.not_drawn = Some((of, e.to_string())),
                }
            }
            Step::Picked(path) => {
                self.picking = false;
                if let Some(path) = path {
                    self.save_to(path, cx);
                }
            }
            Step::Progress(done) => {
                if let Some(running) = &mut self.running {
                    running.done = done;
                }
            }
            Step::Notes(notes) => self.notes = notes,
            Step::Asked(number, answer) => {
                if let Some(editor) = self.editor.as_mut().filter(|e| e.checks == number) {
                    (editor.checking, editor.checked) = (None, Some(answer));
                }
            }
            Step::Certificate(file, path) => {
                if let Some(editor) = &mut self.editor {
                    editor.picked(file, path);
                }
            }
            Step::Done(report) => {
                self.running = None;
                self.touched &= !matches!(report, Report::Printed { .. });
                self.report = Some(report);
            }
        }
    }

    /// Draws the page that is looked at, one at a time.
    fn draw(&mut self, dpi: f64, cx: &FeatureContext) {
        let Some(film) = self.film().cloned() else {
            return;
        };
        let of = (self.films, self.page, dpi.round().clamp(20.0, 400.0) as u32);
        let failed = self.not_drawn.as_ref().is_some_and(|n| n.0 == of);
        if failed || self.drawn.as_ref().is_some_and(|d| d.0 == of) {
            return;
        }
        if let Some((now, cancel)) = &self.drawing {
            if *now != of {
                cancel.cancel();
            }
            return;
        }
        let cancel = CancelToken::default();
        self.drawing = Some((of, cancel.clone()));
        let (images, fonts) = (Arc::clone(&self.images), self.fonts.clone());
        let grey = self.film.as_ref().is_some_and(|f| f.0.grey);
        self.work(cx, "print-preview", move || {
            let mut texts = typesetter(fonts);
            let dpi = f64::from(of.2);
            let image = preview(&film, of.1, dpi, grey, &*images, &mut texts, &cancel);
            Step::Preview(of, image)
        });
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        self.fonts = ui.ctx().fonts(|f| f.definitions().clone());
        page(ui, cx.own_window, |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, crate::look::GROUND);
            page_look(ui);
            egui::Panel::left(egui::Id::unique(("print-choices", self.number)))
                .frame(
                    part()
                        .inner_margin(Margin::symmetric(12, 10))
                        .outer_margin(8),
                )
                .exact_size(362.0)
                .resizable(false)
                .show_separator_line(false)
                .show(ui, |ui| {
                    egui::Panel::bottom(egui::Id::unique(("print-go", self.number)))
                        .frame(Frame::new().inner_margin(Margin::symmetric(0, 8)))
                        .show_separator_line(false)
                        .show(ui, |ui| match self.editor {
                            Some(_) => self.editor_go_ui(ui, cx),
                            None => self.go_ui(ui, cx),
                        });
                    ScrollArea::vertical()
                        .id_salt("print-choices")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if let Some(editor) = &mut self.editor {
                                if let Wish::Pick(file) = editor.ui(ui) {
                                    self.wants_certificate = Some(file);
                                    ui.ctx().request_repaint_of(ViewportId::ROOT);
                                }
                                return;
                            }
                            let before = self.choices();
                            self.what_ui(ui, cx);
                            ui.add_space(10.0);
                            self.form_ui(ui, cx);
                            self.touched |= before != self.choices();
                        });
                });
            Frame::new().show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                self.pages_ui(ui, cx);
            });
        });
    }

    fn choices(&self) -> (What, [usize; 4], Settings) {
        let on = [self.same_part, self.patient, self.rois].map(usize::from);
        let numbers = [self.every, on[0], on[1], on[2]];
        (self.what, numbers, self.form.clone())
    }

    fn what_ui(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        title(ui, "What to print");
        if let Some(made) = &self.made {
            ui.label(&made.title);
            hint(
                ui,
                "Computed images, as they were in the window. They say so on the paper.",
            );
            self.notes_ui(ui);
            return;
        }
        let mut what = self.what;
        let rows = match &self.series {
            Some(Ok(rows)) => rows.as_slice(),
            _ => &[],
        };
        if self.shown.is_some() {
            ui.radio_value(&mut what, What::Shown, "What was on the screen");
            ui.radio_value(&mut what, What::Image, "Only the image of the active tile");
        }
        let keys: u32 = rows.iter().map(|s| s.key_image_count).sum();
        ui.add_enabled_ui(keys > 0, |ui| {
            ui.radio_value(&mut what, What::KeyImages, format!("Key images ({keys})"));
        });
        ui.radio_value(&mut what, What::AllSeries, "All series");
        let with_images = || rows.iter().filter(|s| s.frame_count > 0);
        if let Some(first) = with_images().next() {
            let on = matches!(what, What::Series(_));
            if ui.radio(on, "One series").clicked() && !on {
                what = What::Series(first.id);
            }
        }
        if let What::Series(now) = &mut what {
            let name =
                |s: &SeriesRow| format!("{} {}, {}", s.modality, series_title(s), s.frame_count);
            let text = with_images().find(|s| s.id == *now).map(name);
            ComboBox::from_id_salt(("print-series", self.number))
                .width(ui.available_width())
                .truncate()
                .selected_text(text.unwrap_or_default())
                .show_ui(ui, |ui| {
                    for s in with_images() {
                        ui.selectable_value(now, s.id, name(s));
                    }
                });
        }
        if matches!(what, What::Series(_) | What::AllSeries) {
            ui.horizontal(|ui| {
                ui.label("One of every");
                let field = DragValue::new(&mut self.every)
                    .range(1..=1000)
                    .speed(0.1)
                    .update_while_editing(false);
                let field = ui.add(field);
                field.on_hover_text("1 prints every image, 5 the first and every fifth after it");
                ui.label(match self.every {
                    1 => "image: all of them",
                    _ => "images",
                });
            });
        }
        if self.shown.as_ref().is_some_and(has_parts) {
            ui.checkbox(&mut self.same_part, "Same enlarged part as on the screen");
        }
        if what != self.what {
            self.choose(what, cx);
        }
        if let Some(Ok(c)) = &self.collected
            && c.unreadable > 0
        {
            let files = count(c.unreadable, "image is", "images are");
            warn(
                ui,
                &format!("{files} not printed, because the file cannot be read."),
            );
        }
        self.notes_ui(ui);
        if let Some(Err(e)) = &self.series {
            ui.colored_label(theme::ERROR, e);
        }
    }

    fn notes_ui(&self, ui: &mut Ui) {
        if let Some(Ok(c)) = &self.collected {
            for note in &c.notes {
                warn(ui, note);
            }
        }
    }

    fn form_ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        title(ui, "Pages");
        let form = &mut self.form;
        ui.horizontal(|ui| {
            for (name, value) in [("Rows", &mut form.rows), ("Columns", &mut form.columns)] {
                named(ui, name, |ui| {
                    let field = DragValue::new(value)
                        .range(1..=12)
                        .speed(0.05)
                        .update_while_editing(false);
                    let field = ui.add_sized([64.0, theme::CONTROL], field);
                    field.on_hover_text(name);
                });
            }
            ui.add_space(8.0);
            named(ui, "Direction", |ui| {
                ui.add_enabled_ui(!self.waiting, |ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut form.landscape, false, "Upright");
                        ui.selectable_value(&mut form.landscape, true, "Across");
                    });
                });
            });
        });
        match &self.printer {
            Some(printer) => {
                let [w, h] = printer.paper.size;
                let what = match &printer.dicom {
                    Some(d) if !d.settings.medium.is_paper() => "Film",
                    _ => "Paper",
                };
                hint(ui, &format!("{what} of the printer: {w:.0} x {h:.0} mm"));
            }
            None => named(ui, "Paper", |ui| {
                ComboBox::from_id_salt(("print-paper", self.number))
                    .selected_text(&form.paper)
                    .show_ui(ui, |ui| {
                        for (name, _) in SIZES {
                            ui.selectable_value(&mut form.paper, name.into(), name);
                        }
                    });
            }),
        }
        if self.made.as_ref().is_some_and(|m| !m.has_scale) {
            // The choice of the user stays as it is for other images.
            ui.add(RadioButton::new(true, "As large as there is room"));
            ui.add_enabled(false, RadioButton::new(false, "True size"));
            hint(
                ui,
                "There is no true size, because there is no single scale in this picture.",
            );
        } else {
            ui.radio_value(&mut form.true_size, false, "As large as there is room");
            ui.radio_value(&mut form.true_size, true, "True size");
        }
        if self.true_size() {
            hint(
                ui,
                "1 mm on paper is 1 mm in the patient, where the size of the pixels is known. \
                 Each page has a line of 50 mm: measure it after printing.",
            );
        }
        let unknown = self.film.as_ref().and_then(|f| f.1.as_ref().ok());
        let unknown = unknown.map_or(0, |film| {
            let scales = (0..film.pages()).flat_map(|p| film.scales(p));
            scales.filter(|s| *s == Scale::Unknown).count()
        });
        if unknown > 0 {
            let images = count(unknown, "image is", "images are");
            warn(
                ui,
                &format!("{images} not in true size, because the size of the pixels is unknown."),
            );
        }
        ui.add_space(4.0);
        ui.checkbox(&mut self.form.text, "Text in the corners of the images");
        match &self.made {
            None => {
                ui.checkbox(
                    &mut self.form.overlays,
                    "Drawings that come with the images",
                );
                ui.checkbox(&mut self.rois, "ROIs and measurements");
            }
            Some(made) if made.is_measured => {
                ui.checkbox(&mut self.rois, "Measurements");
            }
            Some(_) => {}
        }
        ui.checkbox(&mut self.patient, "Name, ID and date of birth");
        if !self.patient {
            hint(
                ui,
                "Descriptions, dates and the images themselves can still tell who it is. Look at \
                 the pages.",
            );
        }
        ui.add_space(6.0);
        title(ui, "Printer");
        self.printer_ui(ui, cx);
    }

    fn printer_ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        let all = &cx.settings.print.dicom_printers;
        let system = match (&self.system, &self.printing) {
            (_, None) => "None: only as PDF",
            (Some(printer), _) => printer.name.as_str(),
            (None, _) if self.waiting => "Asking for the usual printer",
            _ => "No printer is chosen",
        };
        let now = self.dicom().map(|d| Arc::clone(&d.settings));
        if !all.is_empty() {
            let mut chosen = now.as_ref().map(|n| n.name.as_str());
            let before = chosen;
            ui.add_enabled_ui(!self.waiting && !self.is_running(), |ui| {
                ComboBox::from_id_salt(("print-printer", self.number))
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(chosen.unwrap_or(system))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut chosen, None, system);
                        for p in all {
                            let text = format!("{} (DICOM)", p.name);
                            ui.selectable_value(&mut chosen, Some(&p.name), text);
                        }
                    });
            });
            if chosen != before {
                let chosen = chosen.map(str::to_owned);
                self.choose_dicom(chosen.as_deref(), cx);
                return;
            }
        } else if self.printing.is_some() {
            ui.add(egui::Label::new(system).truncate());
        }
        if let Some(now) = now {
            let copies = match now.copies {
                1 => String::new(),
                n => format!(", {n} copies"),
            };
            let kind = format!("{}, {}{copies}", now.medium.text(), now.color.text());
            hint(ui, &kind);
            if now.color == Color::Grey {
                hint(ui, "Colours become grey, here and on the film.");
            }
            ui.horizontal(|ui| {
                if button(ui, "Change…", !self.is_running()).clicked() {
                    self.edit(Some(&now));
                }
                if button(ui, "Add DICOM printer…", !self.is_running()).clicked() {
                    self.edit(None);
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if self.printing.is_some()
                && button(ui, "Choose printer and paper…", !self.waiting).clicked()
            {
                self.choose_printer(cx);
            }
            if button(ui, "Add DICOM printer…", !self.is_running()).clicked() {
                self.edit(None);
            }
        });
        if self.printing.is_some() {
            hint(
                ui,
                "Copies and both sides are set there. Nothing is printed yet.",
            );
        }
    }

    /// The buttons for the settings of a DICOM printer.
    fn editor_go_ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.removes {
            if editor.removes_ui(ui) {
                self.remove_printer(cx);
            }
            return;
        }
        if let Some(why) = &editor.wrong {
            ui.colored_label(theme::ERROR, why);
        }
        let (free, old) = (editor.checking.is_none(), editor.old.is_some());
        ui.horizontal_wrapped(|ui| {
            if main_button(ui, "Save", true).clicked() {
                self.save_printer(cx);
            } else if button(ui, "Cancel", true).clicked() {
                self.editor = None;
            } else if button(ui, "Check connection", free).clicked() {
                self.check_printer(cx);
            } else if old
                && button(ui, "Remove…", true).clicked()
                && let Some(editor) = &mut self.editor
            {
                editor.removes = true;
            }
        });
    }

    fn go_ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        ui.spacing_mut().item_spacing.y = 6.0;
        self.look_into_library(cx);
        if let Some(running) = &self.running {
            let part = running.done as f32 / running.pages.max(1) as f32;
            theme::progress(ui, 300.0, Some(part));
            let stopping = running.cancel.is_cancelled();
            ui.horizontal(|ui| {
                ui.label(match stopping {
                    true => "Stopping".into(),
                    // A DICOM printer tells what becomes of them.
                    false if running.done == running.pages => "Waiting for the printer".into(),
                    false => format!("{} of {} pages", running.done, running.pages),
                });
                if button(ui, "Cancel", !stopping).clicked() {
                    self.cancel();
                }
            });
            return;
        }
        match &self.report {
            Some(Report::Printed {
                pages,
                missing,
                file,
            }) => {
                let pages = count(*pages, "page", "pages");
                let text = match file {
                    Some(_) => format!("Saved: {pages}."),
                    None => format!("Sent to the printer: {pages}."),
                };
                ui.colored_label(theme::ACCENT, text);
                if let Some(file) = file {
                    ui.label(RichText::new(file.to_string_lossy()).monospace());
                }
                if *missing > 0 {
                    let images = count(*missing, "image", "images");
                    warn(
                        ui,
                        &format!("{images} could not be read. Their places on the pages say so."),
                    );
                }
                for note in &self.notes {
                    match note.warns {
                        true => warn(ui, &note.text),
                        false => hint(ui, &note.text),
                    }
                }
            }
            Some(Report::Stopped) => warn(
                ui,
                "Stopped. A printer may still finish pages that it has got already.",
            ),
            Some(Report::Failed(why)) => {
                ui.colored_label(theme::ERROR, format!("Not printed completely: {why}"));
            }
            None => {}
        }
        if self.changed > 0 {
            let rois = count(self.changed, "ROI has", "ROIs have");
            ui.colored_label(
                theme::ERROR,
                format!("{rois} changed since these pages were made. They cannot be printed."),
            );
            if button(ui, "Take the present ROIs", !self.renew).clicked() {
                self.renew();
                ui.ctx().request_repaint_of(ViewportId::ROOT);
            }
        }
        for about in self.about_rois() {
            warn(ui, &about);
        }
        if self.is_doubtful() {
            warn(
                ui,
                "This printer does not say how many pages it puts on a sheet. More than one, or \
                 any other scaling, makes the images smaller: measure the line of 50 mm on the \
                 paper.",
            );
        }
        if let Some(why) = self.refused().or_else(|| self.wrong.clone()) {
            ui.colored_label(theme::ERROR, why);
        }
        let pages = count(self.pages(), "page", "pages");
        if let Some(to) = self.asking {
            let yes = match to {
                Target::Printer => format!("Print {pages}"),
                Target::Pdf => format!("Save {pages}"),
            };
            match question(ui, &format!("This makes {pages}."), &yes) {
                Answered::Yes => self.go(to, cx),
                Answered::No => self.asking = None,
                Answered::NotYet => {}
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let printer = self.printing.is_some() || self.printer.is_some();
            if printer {
                let text = match self.pages() {
                    0 => "Print".into(),
                    _ => format!("Print {pages}"),
                };
                if main_button(ui, &text, self.ready(Target::Printer)).clicked() {
                    self.start(Target::Printer, cx);
                }
            }
            let ready = self.ready(Target::Pdf);
            let save = match printer {
                true => button(ui, "Save as PDF…", ready),
                false => main_button(ui, "Save as PDF…", ready),
            };
            if save.clicked() {
                self.start(Target::Pdf, cx);
                ui.ctx().request_repaint_of(ViewportId::ROOT);
            }
        });
    }

    fn pages_ui(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        let pages = self.pages();
        if cx.keys && !ui.ctx().egui_wants_keyboard_input() {
            let pressed = |key| ui.input(|i| i.key_pressed(key));
            if pressed(egui::Key::PageDown) {
                self.page = (self.page + 1).min(pages.saturating_sub(1));
            }
            if pressed(egui::Key::PageUp) {
                self.page = self.page.saturating_sub(1);
            }
        }
        let whole = ui.available_rect_before_wrap();
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.set_min_height(theme::CONTROL + 8.0);
            if button(ui, "Back", self.page > 0).clicked() {
                self.page -= 1;
            }
            let text = match pages {
                0 => "No pages".into(),
                n => format!("Page {} of {n}", self.page + 1),
            };
            ui.label(text);
            if button(ui, "Next", self.page + 1 < pages).clicked() {
                self.page += 1;
            }
            ui.checkbox(&mut self.large, "Enlarge");
            let busy = match &self.collecting {
                Some(c) => format!("Reading images, {} of {}", c.done, c.total),
                None if self.drawing.is_some() => "Drawing the page".into(),
                None => String::new(),
            };
            // Never a second line, see below.
            ui.add(Label::new(RichText::new(busy).color(theme::DIM)).truncate());
        });
        // What the row above says while the page is drawn must not change the size of the page, or
        // it would be drawn again and again.
        let area = whole.with_min_y(ui.cursor().top());
        let Some(paper) = self.film().map(|f| *f.paper()) else {
            match self.trouble() {
                Some(why) => theme::notice(ui, area, why, "", theme::WARN),
                None => theme::notice(ui, area, "Reading images", "", theme::DIM),
            }
            return;
        };
        let inches = paper.size.map(|mm| mm / 25.4);
        let scale = f64::from(ui.pixels_per_point());
        let room = area.shrink(10.0).size() * scale as f32;
        let fit = (f64::from(room.x) / inches[0]).min(f64::from(room.y) / inches[1]);
        let dpi = if self.large { fit.max(LARGE) } else { fit };
        self.draw(dpi, cx);
        let size = vec2(
            (inches[0] * dpi / scale) as f32,
            (inches[1] * dpi / scale) as f32,
        );
        if !self.large {
            let place = Rect::from_center_size(area.center(), size);
            self.sheet_ui(ui, place);
            return;
        }
        ScrollArea::both()
            .id_salt("print-sheet")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (place, _) = ui.allocate_exact_size(size + Vec2::splat(20.0), Sense::hover());
                self.sheet_ui(ui, place.shrink(10.0));
            });
    }

    /// The paper with its page. An older picture of the same page stays until the new one is
    /// there, but never that of another page or with other choices.
    fn sheet_ui(&self, ui: &Ui, place: Rect) {
        let name = format!("Preview of page {} of {}", self.page + 1, self.pages());
        let sheet = ui.interact(place, ui.scope_id().with("sheet"), Sense::hover());
        sheet.widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, &name));
        let fits = |d: &&(Drawn, TextureHandle)| (d.0.0, d.0.1) == (self.films, self.page);
        match self.drawn.as_ref().filter(fits) {
            Some((_, texture)) => {
                let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(texture.id(), place, all, Color32::WHITE);
            }
            None => {
                ui.painter().rect_filled(place, 0.0, theme::PANEL);
                let trouble = self.not_drawn.as_ref().map(|n| n.1.as_str());
                let (text, color) = match trouble {
                    Some(why) => (why, theme::ERROR),
                    None => ("Drawing the page", theme::DIM),
                };
                theme::notice(ui, place, text, "", color);
            }
        }
        let line = Stroke::new(1.0, theme::LINE);
        ui.painter()
            .rect_stroke(place, 0.0, line, StrokeKind::Outside);
    }
}

/// A look into the library, for another thread.
fn look(
    sheet: &Arc<Sheet>,
    study: StudyId,
    in_viewer: bool,
    cx: &FeatureContext,
) -> impl FnOnce() -> Result<InLibrary, String> + Send + use<> {
    let (sheet, library) = (Arc::clone(sheet), cx.services.library.clone());
    let settings = cx.settings.viewer.rois.clone();
    move || sheet.look(&library, study, &settings, in_viewer)
}

/// The pictures with those of their ROIs that are wanted.
pub fn with_rois(collected: &Collected, rois: bool, names: bool) -> Vec<Picture> {
    let mut pictures = collected.pictures.clone();
    for (picture, drawings) in pictures.iter_mut().zip(&collected.drawings) {
        if rois {
            picture.marks = drawings.iter().filter_map(|d| d.marks(names)).collect();
            let withheld = |d: &&Drawing| !names && (d.is_text || d.has_name());
            picture.withheld = drawings.iter().filter(withheld).count();
        }
    }
    pictures
}

/// With the fonts of the program, and those of the system for names in other scripts.
pub fn typesetter(fonts: FontDefinitions) -> Typesetter {
    Typesetter::new(fonts, vec![Arc::new(SystemFontProvider::new())])
}
