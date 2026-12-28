//! "Movie Export": the images of a series as a film, as they look in the viewer.
//!
//! The pictures are drawn by `viewer-film`, as those on paper are. Side letters and "Not for
//! diagnostic use" are in all of them. Patients are only named when somebody asks for it, each
//! time anew.

mod capture;
#[cfg(test)]
mod capture_tests;
mod files;
mod page;
#[cfg(test)]
mod tests;
mod work;

use crate::feature::{Command, Fate, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::handout::Copied;
use crate::roi::{Rois, Settings as RoiSettings, Sheet};
use crate::tasks::{Post, Tasks};
use crate::theme;
use eframe::egui::Ui;
use page::Step;
pub use page::{Extent, MoviePage, Pictures, Purpose, Shown};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::{SeriesId, StudyId};
pub use work::{DPI, Format, Names, Output, Size, Sizes, Target, Trouble, encoder, write};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Height {
    /// As many pixels as the image has on the screen.
    #[default]
    View,
    P720,
    P1080,
    /// Each image with its own pixels. Not for films.
    File,
}

/// The choices of the last film. Whether it names the patient is not among them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub format: Format,
    pub height: Height,
    pub text: bool,
    pub overlays: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Mp4,
            height: Height::View,
            text: true,
            overlays: true,
        }
    }
}

/// The choices of the last pictures that became DICOM images.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Captures {
    pub height: Height,
    /// Off at first, as every viewer writes its own texts over those in the pixels.
    pub text: bool,
    pub overlays: bool,
}

impl Default for Captures {
    fn default() -> Self {
        Self {
            height: Height::View,
            text: false,
            overlays: true,
        }
    }
}

/// Results of work on other threads, with the number of the tab.
pub struct Answer(u32, Step);

/// Asks for a file, or for a folder. The answer comes as [`Step::Picked`].
/// With the name that it begins with, or none for a folder.
type Dialog = fn(&Tasks, u32, Format, Option<String>, Post<Answer>) -> Result<(), String>;

pub struct Movie {
    pub pages: BTreeMap<u32, MoviePage>,
    pub last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    dialog: Dialog,
    /// Every thread that writes has a copy.
    writing: Arc<()>,
    /// The image that is to go to the clipboard. The last one counts.
    copying: Option<MoviePage>,
    pub copied: Option<Result<Copied, String>>,
    /// Those of the study that is asked for, if a viewer shows it.
    pub rois: Option<Sheet>,
}

impl Default for Movie {
    fn default() -> Self {
        Self {
            pages: BTreeMap::new(),
            last: 0,
            mail: None,
            dialog,
            writing: Arc::default(),
            copying: None,
            copied: None,
            rois: None,
        }
    }
}

fn dialog(
    tasks: &Tasks,
    tab: u32,
    format: Format,
    name: Option<String>,
    post: Post<Answer>,
) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one. The system asks before
    // a file is replaced.
    let dialog = rfd::AsyncFileDialog::new();
    let chosen: std::pin::Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>> = match name
    {
        Some(name) => Box::pin(
            dialog
                .set_title(match format {
                    Format::Mp4 => "Save the movie",
                    _ => "Save the image",
                })
                .add_filter(format.name(), &[format.extension()])
                .set_file_name(name)
                .save_file(),
        ),
        None => Box::pin(
            dialog
                .set_title("Where to make a folder for the images")
                .pick_folder(),
        ),
    };
    tasks.detached("movie-dialog", move |_| {
        let picked = pollster::block_on(chosen).map(|f| f.path().to_owned());
        post.send(Answer(tab, Step::Picked(picked)));
    })
}

/// A menu entry of the study list.
pub fn ask(study: StudyId, series: SeriesId) -> Request {
    let command = Command::Movie {
        study,
        series,
        shown: None,
    };
    Request::To(Kind::Movie, command)
}

/// The same for pictures: of a series, or of the whole study.
pub fn ask_images(study: StudyId, series: Option<SeriesId>, format: Format) -> Request {
    let command = Command::Images {
        study,
        series,
        shown: None,
        format,
    };
    Request::To(Kind::Movie, command)
}

/// Pictures with their ROIs as DICOM images in the study: the key images and those with ROIs.
pub fn ask_marked(study: StudyId, shown: Option<Box<Shown>>) -> Request {
    let command = Command::Capture {
        study,
        series: None,
        shown,
        which: (Extent::Study, Pictures::KeysAndRois),
        mark: false,
    };
    Request::To(Kind::Movie, command)
}

impl Movie {
    /// Before each frame: compares the films with the ROIs of the studies that are open.
    pub fn look_at_rois<'a>(
        &mut self,
        rois: impl Fn(StudyId) -> Option<&'a Rois>,
        settings: &RoiSettings,
    ) {
        for page in self.pages.values_mut() {
            let rois = rois(page.study).filter(|r| r.can_be_printed());
            page.look_at_rois(rois, settings);
        }
    }
}

impl Movie {
    /// The page is for pictures as files, and not for a film.
    pub fn is_for_files(&self, tab: u32) -> bool {
        self.pages.get(&tab).is_some_and(MoviePage::is_for_files)
    }
}

impl Feature for Movie {
    fn name(&self) -> &'static str {
        "Movie Export"
    }

    fn title(&self, tab: u32) -> String {
        match self.pages.get(&tab) {
            Some(page) => page.title.clone(),
            None => self.name().into(),
        }
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(Answer(tab, step)) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            let copying = self.copying.as_mut().filter(|p| p.number == tab);
            if let Some(page) = self.pages.get_mut(&tab).or(copying) {
                page.receive(step, cx);
            }
        }
        if let Some(page) = &mut self.copying {
            page.logic(cx);
            if let Some(copied) = page.copy(cx) {
                self.copied = Some(copied);
                self.copying = None;
            }
        }
        for (tab, page) in &mut self.pages {
            page.logic(cx);
            if let Some(pictures) = page.written_for_mail.take() {
                let command = Command::MailPictures(pictures);
                cx.services.ask(Request::To(Kind::Mail, command));
                cx.services
                    .ask(Request::Close(FeatureTab(Kind::Movie, *tab)));
            }
            if std::mem::take(&mut page.wants_file)
                && let Some((post, _)) = &self.mail
            {
                let (format, name) = (page.form.format, page.file_name());
                match (self.dialog)(cx.services.tasks, *tab, format, name, post.clone()) {
                    Ok(()) => page.picking = true,
                    Err(e) => page.wrong = Some(e),
                }
            }
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        let mark = matches!(command, Command::Capture { mark: true, .. });
        let copy = match &command {
            Command::Copy { named, .. } => Some(*named),
            _ => None,
        };
        let (command, for_mail) = match command {
            Command::ForMail(command) => (*command, true),
            command => (command, false),
        };
        let made = match &command {
            Command::Made(made) => Some(Arc::clone(made)),
            _ => None,
        };
        let (purpose, study, series, shown) = match command {
            Command::Made(made) => (Purpose::Images(Format::Jpeg), made.study, None, None),
            Command::Movie {
                study,
                series,
                shown,
            } => (Purpose::Movie, study, Some(series), shown),
            Command::Images {
                study,
                series,
                shown,
                format,
            } => (Purpose::Images(format), study, series, shown),
            Command::Capture {
                study,
                series,
                shown,
                which,
                ..
            } => (Purpose::Study(which.0, which.1), study, series, shown),
            Command::Copy {
                study,
                series,
                shown,
                ..
            } => (
                Purpose::Images(Format::Png),
                study,
                Some(series),
                Some(shown),
            ),
            _ => return,
        };
        let Some((post, _)) = &self.mail else {
            return;
        };
        self.last += 1;
        let post = post.clone();
        let writing = Arc::clone(&self.writing);
        let rois = self.rois.take();
        let shown = shown.map(|s| *s);
        let mut page = MoviePage::new(
            self.last, purpose, study, series, shown, rois, made, post, writing, cx,
        );
        (page.for_mail, page.mark) = (for_mail, mark);
        if let Some(named) = copy {
            page.for_copy = true;
            let form = &mut page.form;
            // As on the screen, and the name is among the texts.
            (form.patient, form.height) = (named, Height::View);
            form.text = named || cx.settings.viewer.annotations;
            form.overlays = cx.settings.viewer.overlays;
            self.copying = Some(page);
            return;
        }
        for (tab, old) in &self.pages {
            let tab = FeatureTab(Kind::Movie, *tab);
            match old.fate(&page) {
                Fate::Stays => {}
                Fate::IsTheOne => {
                    cx.services.ask(Request::Show(tab));
                    return;
                }
                Fate::Goes => cx.services.ask(Request::Close(tab)),
            }
        }
        self.pages.insert(self.last, page);
        let tab = FeatureTab(Kind::Movie, self.last);
        cx.services.ask(Request::Show(tab));
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        match self.pages.get_mut(&tab) {
            Some(page) => page.ui(ui, cx),
            None => theme::notice(ui, ui.max_rect(), "Nothing to export", "", theme::DIM),
        }
    }

    /// A film that is being written is given up.
    fn tab_closed(&mut self, tab: u32) {
        self.pages.remove(&tab);
    }

    fn status(&mut self, ui: &mut Ui, _: &mut FeatureContext) {
        for page in self.pages.values() {
            if let Some([done, all]) = page.progress() {
                ui.colored_label(theme::DIM, {
                    let what = if page.is_movie() { "Movie" } else { "Export" };
                    format!("{what}, {done} of {all} images")
                });
            }
        }
    }

    fn settled(&self) -> bool {
        self.copying.is_none() && self.pages.values().all(MoviePage::settled)
    }

    fn state(&self) -> String {
        let states = self.pages.values().map(MoviePage::state);
        states.collect::<Vec<_>>().join("; ")
    }

    fn begin_close(&mut self) {
        self.pages.values().for_each(MoviePage::cancel);
    }

    fn closing(&self) -> Option<&'static str> {
        (Arc::strong_count(&self.writing) > 1 + self.pages.len()).then_some("Stopping the export")
    }
}
