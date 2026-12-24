//! Export to a folder, disc image or zip file with a DICOMDIR, and the choice of what to import
//! from a disc or folder that has one. The work is in `viewer-media`.

mod dialogs;
pub mod export;
pub mod export_page;
pub mod import_page;
#[cfg(test)]
mod tests;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::pacs::widgets::page;
use crate::tasks::Post;
use crate::theme;
use dialogs::Dialog;
pub use dialogs::Purpose;
use eframe::egui::Ui;
use export::What;
use export_page::ExportPage;
use import_page::ImportPage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::{SeriesId, StudyId};
use viewer_media::Dicomdir;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

/// Results of work on other threads, with the number of the tab.
pub enum Answer {
    /// The folder has no DICOMDIR.
    Plain(u32, PathBuf),
    /// It has one, which is being read.
    Found(u32, PathBuf),
    Read(u32, Result<Box<Dicomdir>, String>),
    Export(u32, export_page::Step),
    Picked(u32, Purpose, Option<PathBuf>),
}

pub enum Page {
    Export(Box<ExportPage>),
    Import(Box<ImportPage>),
    /// Of the program before it started itself again: why there is nothing.
    Gone(String),
}

pub struct Media {
    pub pages: BTreeMap<u32, Page>,
    /// Number of the newest tab.
    last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    /// Folders in which a DICOMDIR is looked for.
    looking: BTreeSet<u32>,
    /// Tabs that have been drawn and not closed.
    open: BTreeSet<u32>,
    /// Every thread that writes has a copy.
    writing: Arc<()>,
    picking: bool,
    dialog: Dialog,
}

impl Default for Media {
    fn default() -> Self {
        Self {
            pages: BTreeMap::new(),
            last: 0,
            mail: None,
            looking: BTreeSet::new(),
            open: BTreeSet::new(),
            writing: Arc::default(),
            picking: false,
            dialog: dialogs::dialog,
        }
    }
}

fn show(tab: u32, cx: &FeatureContext) {
    let tab = FeatureTab(Kind::Media, tab);
    cx.services.ask(Request::Show(tab));
}

/// The DICOMDIR, when this is one or a folder with one.
fn dicomdir(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return Dicomdir::find(path);
    }
    let found = Dicomdir::find(path.parent()?)?;
    (found.file_name() == path.file_name()).then_some(found)
}

impl Media {
    fn post(&self) -> Option<Post<Answer>> {
        self.mail.as_ref().map(|m| m.0.clone())
    }

    fn open_export(&mut self, what: What, cx: &FeatureContext) {
        let Some(post) = self.post().filter(|_| !what.is_empty()) else {
            return;
        };
        self.last += 1;
        let page = ExportPage::new(self.last, what, post, Arc::clone(&self.writing), cx);
        self.pages.insert(self.last, Page::Export(Box::new(page)));
        show(self.last, cx);
    }

    /// Discs are slow, so not even the first look is on this thread.
    fn look(&mut self, path: PathBuf, cx: &FeatureContext) {
        let Some(post) = self.post() else {
            return;
        };
        self.last += 1;
        let (number, again) = (self.last, path.clone());
        let started = cx.services.tasks.detached("media-read", move |_| {
            let Some(found) = dicomdir(&path) else {
                post.send(Answer::Plain(number, path));
                return;
            };
            let folder = found.parent().map(Path::to_owned).unwrap_or_default();
            post.send(Answer::Found(number, folder));
            let read = Dicomdir::open(&found).map(Box::new);
            post.send(Answer::Read(number, read.map_err(|e| e.to_string())));
        });
        match started {
            Ok(()) => drop(self.looking.insert(number)),
            Err(_) => cx.services.ask(Request::Import(vec![again])),
        }
    }

    fn receive(&mut self, answer: Answer, cx: &mut FeatureContext) {
        match answer {
            Answer::Plain(number, path) => {
                self.looking.remove(&number);
                cx.services.ask(Request::Import(vec![path]));
            }
            Answer::Found(number, folder) => {
                self.looking.remove(&number);
                let page = ImportPage::new(number, folder);
                self.pages.insert(number, Page::Import(Box::new(page)));
                show(number, cx);
            }
            Answer::Read(number, read) => {
                if let Some(Page::Import(page)) = self.pages.get_mut(&number) {
                    page.receive(read.map(|d| *d));
                }
            }
            Answer::Export(number, step) => {
                let Some(Page::Export(page)) = self.pages.get_mut(&number) else {
                    return;
                };
                // Whatever was left out must be seen, also when the tab was closed.
                if page.receive(step, cx) && !self.open.contains(&number) {
                    show(number, cx);
                }
            }
            Answer::Picked(number, purpose, path) => {
                self.picking = false;
                if let (Some(Page::Export(page)), Some(path)) = (self.pages.get_mut(&number), path)
                {
                    page.picked(purpose, &path);
                }
            }
        }
    }

    fn exports(&self) -> impl Iterator<Item = (&u32, &ExportPage)> {
        self.pages.iter().filter_map(|(n, p)| match p {
            Page::Export(page) => Some((n, &**page)),
            _ => None,
        })
    }
}

impl Feature for Media {
    fn name(&self) -> &'static str {
        "Discs and export"
    }

    fn title(&self, tab: u32) -> String {
        match self.pages.get(&tab) {
            Some(Page::Import(_)) => "Import from disc or folder",
            _ => "Export",
        }
        .into()
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(answer) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            self.receive(answer, cx);
        }
        let Some(post) = self.post() else {
            return;
        };
        for (number, page) in &mut self.pages {
            let Page::Export(page) = page else {
                continue;
            };
            if let Some(purpose) = page.wants.take()
                && !std::mem::replace(&mut self.picking, true)
                && let Err(e) = (self.dialog)(cx.services.tasks, purpose, *number, post.clone())
            {
                self.picking = false;
                cx.services.ask(Request::Trouble(e));
            }
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        match command {
            Command::Export(studies) => self.open_export(What::Studies(studies), cx),
            Command::ExportSeries(series) => self.open_export(What::Series(series), cx),
            Command::ReadMedia(path) => self.look(path, cx),
            _ => {}
        }
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        self.open.insert(tab);
        match self.pages.get_mut(&tab) {
            Some(Page::Export(page)) => page.ui(ui, cx),
            Some(Page::Import(page)) => page.ui(ui, cx),
            other => {
                let why = match other {
                    Some(Page::Gone(why)) => why.as_str(),
                    _ => "",
                };
                page(ui, cx.own_window, |ui| {
                    theme::notice(ui, ui.max_rect(), "Nothing to show here", why, theme::DIM);
                });
            }
        }
    }

    /// An export goes on, and shows its report at the end.
    fn tab_closed(&mut self, tab: u32) {
        self.open.remove(&tab);
        if !matches!(self.pages.get(&tab), Some(Page::Export(p)) if p.is_running()) {
            self.pages.remove(&tab);
        }
    }

    fn status(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        if !self.looking.is_empty() {
            ui.colored_label(theme::DIM, "Looking at the folder");
        }
        for (number, page) in self.exports() {
            if let Some(part) = page.part() {
                let text = format!("Exporting, {:.0} %", part * 100.0);
                if ui.button(text).clicked() {
                    show(*number, cx);
                }
            }
        }
    }

    fn settled(&self) -> bool {
        let fine = |page: &Page| match page {
            Page::Export(page) => page.settled(),
            Page::Import(page) => page.settled(),
            Page::Gone(_) => true,
        };
        self.looking.is_empty() && self.pages.values().all(fine)
    }

    fn begin_close(&mut self) {
        for (_, page) in self.exports() {
            page.cancel();
        }
    }

    fn closing(&self) -> Option<&'static str> {
        (Arc::strong_count(&self.writing) > 1 + self.exports().count())
            .then_some("Stopping the export")
    }

    /// Neither passwords nor paths, which may name patients.
    fn save(&self) -> Value {
        let pages = self.pages.iter().map(|(tab, page)| match page {
            Page::Export(page) => {
                let (studies, series): (Vec<i64>, Vec<i64>) = match &page.what {
                    What::Studies(ids) => (ids.iter().map(|i| i.0).collect(), Vec::new()),
                    What::Series(ids) => (Vec::new(), ids.iter().map(|i| i.0).collect()),
                };
                json!({ "tab": tab, "studies": studies, "series": series, "note": page.for_later() })
            }
            Page::Import(_) => json!({
                "tab": tab,
                "note": "The program has started itself again. Choose the disc or folder once more.",
            }),
            Page::Gone(why) => json!({ "tab": tab, "note": why }),
        });
        Value::Array(pages.collect())
    }

    fn restore(&mut self, saved: &Value, cx: &mut FeatureContext) {
        let ids = |v: &Value| Vec::<i64>::deserialize(v).unwrap_or_default();
        for page in saved.as_array().into_iter().flatten() {
            let tab = page["tab"].as_u64().and_then(|n| u32::try_from(n).ok());
            let (Some(tab), Some(post)) = (tab, self.post()) else {
                continue;
            };
            self.last = self.last.max(tab);
            let note = page["note"].as_str().map(str::to_owned);
            let studies: Vec<_> = ids(&page["studies"]).into_iter().map(StudyId).collect();
            let series: Vec<_> = ids(&page["series"]).into_iter().map(SeriesId).collect();
            let what = match studies.is_empty() {
                true => What::Series(series),
                false => What::Studies(studies),
            };
            let page = if what.is_empty() {
                Page::Gone(note.unwrap_or_default())
            } else {
                let writing = Arc::clone(&self.writing);
                let mut page = ExportPage::new(tab, what, post, writing, cx);
                page.note = note;
                Page::Export(Box::new(page))
            };
            self.pages.insert(tab, page);
        }
    }
}
