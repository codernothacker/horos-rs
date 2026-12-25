//! Export to a folder, disc image or zip file with a DICOMDIR, and the choice of what to import
//! from a disc or folder that has one. The work is in `viewer-media`.

mod dialogs;
pub mod export;
pub mod export_page;
pub mod import_page;
pub mod raw;
pub mod raw_page;
#[cfg(test)]
mod raw_tests;
mod show;
#[cfg(test)]
mod tests;

use crate::browser::Activity;
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::pacs::widgets::page;
use crate::shell;
use crate::tasks::{Message, Post};
use crate::theme;
use dialogs::Dialog;
pub use dialogs::Purpose;
use eframe::egui::Ui;
use export::What;
use export_page::ExportPage;
use import_page::ImportPage;
use raw_page::RawPage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use viewer_library::{SeriesId, StudyId};
use viewer_media::Dicomdir;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

/// Results of work on other threads, with the number of the tab.
pub enum Answer {
    /// What was found for the search with this number.
    Looked(u32, Looked),
    Read(u32, Result<Box<Dicomdir>, String>),
    Export(u32, export_page::Step),
    Raw(u32, raw_page::Step),
    Picked(u32, Purpose, Option<PathBuf>),
}

/// Chosen files and folders.
#[derive(Debug, Default, PartialEq)]
pub struct Looked {
    /// Without a DICOMDIR.
    plain: Vec<PathBuf>,
    dicomdirs: Vec<PathBuf>,
    /// Folders without one that have folders with one: these.
    above: Vec<(PathBuf, Vec<PathBuf>)>,
}

pub enum Page {
    Export(Box<ExportPage>),
    Import(Box<ImportPage>),
    Raw(Box<RawPage>),
    /// Of the program before it started itself again: why there is nothing.
    Gone(String),
}

pub struct Media {
    pub pages: BTreeMap<u32, Page>,
    /// Number of the newest tab.
    last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    /// Searches for a DICOMDIR, and how to stop them.
    looking: BTreeMap<u32, Arc<AtomicBool>>,
    looks: u32,
    /// Tabs that have been drawn and not closed.
    open: BTreeSet<u32>,
    /// Every thread that writes has a copy.
    writing: Arc<()>,
    picking: bool,
    dialog: Dialog,
    opener: shell::Opener,
}

impl Default for Media {
    fn default() -> Self {
        Self {
            pages: BTreeMap::new(),
            last: 0,
            mail: None,
            looking: BTreeMap::new(),
            looks: 0,
            open: BTreeSet::new(),
            writing: Arc::default(),
            picking: false,
            dialog: dialogs::dialog,
            opener: shell::open_folder,
        }
    }
}

fn show(tab: u32, cx: &FeatureContext) {
    let tab = FeatureTab(Kind::Media, tab);
    cx.services.ask(Request::Show(tab));
}

/// Looks for a DICOMDIR in each folder and in the folders directly in it. None when it was
/// stopped.
fn look_at(paths: Vec<PathBuf>, go_on: &mut dyn FnMut() -> bool) -> Option<Looked> {
    let mut out = Looked::default();
    // All of a disc may have been dropped, and not only its DICOMDIR.
    let of_disc = |p: &&PathBuf| Dicomdir::is_name_of(p) && p.is_file();
    let discs: BTreeSet<_> = paths.iter().filter(of_disc).cloned().collect();
    let folders: BTreeSet<_> = discs.iter().filter_map(|d| d.parent()).collect();
    out.dicomdirs.extend(discs.iter().cloned());
    for path in paths {
        if !go_on() {
            return None;
        }
        let known = path.parent().is_some_and(|p| folders.contains(p)) || folders.contains(&*path);
        if known {
            continue;
        }
        if !path.is_dir() {
            out.plain.push(path);
        } else if let Some(found) = Dicomdir::find(&path) {
            out.dicomdirs.push(found);
        } else {
            match Dicomdir::find_below(&path, go_on)? {
                below if below.is_empty() => out.plain.push(path),
                below => out.above.push((path, below)),
            }
        }
    }
    Some(out)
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

    fn open_raw(&mut self, what: What, cx: &FeatureContext) {
        let Some(post) = self.post().filter(|_| !what.is_empty()) else {
            return;
        };
        self.last += 1;
        let page = RawPage::new(self.last, what, post, Arc::clone(&self.writing), cx);
        self.pages.insert(self.last, Page::Raw(Box::new(page)));
        show(self.last, cx);
    }

    fn raws(&self) -> impl Iterator<Item = (&u32, &RawPage)> {
        self.pages.iter().filter_map(|(n, p)| match p {
            Page::Raw(page) => Some((n, &**page)),
            _ => None,
        })
    }

    /// Of all exports that run: the tab, and how much is done.
    fn running(&self) -> impl Iterator<Item = (u32, f32)> {
        let exports = self.exports().filter_map(|(n, p)| Some((*n, p.part()?)));
        let raws = self.raws().filter_map(|(n, p)| Some((*n, p.part()?)));
        exports.chain(raws)
    }

    /// Discs are slow, so not even the first look is on this thread.
    fn look(&mut self, paths: Vec<PathBuf>, cx: &FeatureContext) {
        let Some(post) = self.post().filter(|_| !paths.is_empty()) else {
            return;
        };
        self.looks += 1;
        let (number, again) = (self.looks, paths.clone());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let started = cx.services.tasks.detached("media-look", move |_| {
            let mut go_on = || !stopped.load(Ordering::Relaxed);
            if let Some(looked) = look_at(paths, &mut go_on) {
                post.send(Answer::Looked(number, looked));
            }
        });
        match started {
            Ok(()) => drop(self.looking.insert(number, stop)),
            Err(_) => cx.services.ask(Request::Import(again)),
        }
    }

    fn stop_looking(&mut self) {
        for stop in std::mem::take(&mut self.looking).into_values() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn open_import(&mut self, page: impl FnOnce(u32) -> ImportPage, cx: &FeatureContext) {
        self.last += 1;
        let page = page(self.last);
        self.pages.insert(self.last, Page::Import(Box::new(page)));
        show(self.last, cx);
    }

    fn read(&mut self, dicomdir: PathBuf, cx: &FeatureContext) {
        let Some(post) = self.post() else {
            return;
        };
        let folder = dicomdir.parent().map(Path::to_owned).unwrap_or_default();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        self.open_import(|number| ImportPage::new(number, folder, stop), cx);
        let number = self.last;
        let started = cx.services.tasks.detached("media-read", move |_| {
            let mut go_on = || !stopped.load(Ordering::Relaxed);
            let read = Dicomdir::open_while(&dicomdir, &mut go_on).map(Box::new);
            post.send(Answer::Read(number, read.map_err(|e| e.to_string())));
        });
        if let Err(e) = started
            && let Some(Page::Import(page)) = self.pages.get_mut(&number)
        {
            page.receive(Err(e));
        }
    }

    fn receive(&mut self, answer: Answer, cx: &mut FeatureContext) {
        match answer {
            Answer::Looked(number, looked) => {
                // It may have been stopped after its last question.
                if self.looking.remove(&number).is_none() {
                    return;
                }
                if !looked.plain.is_empty() {
                    cx.services.ask(Request::Import(looked.plain));
                }
                for (folder, below) in looked.above {
                    self.open_import(|number| ImportPage::above(number, folder, below), cx);
                }
                for dicomdir in looked.dicomdirs {
                    self.read(dicomdir, cx);
                }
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
            Answer::Raw(number, step) => {
                let Some(Page::Raw(page)) = self.pages.get_mut(&number) else {
                    return;
                };
                if page.receive(step) && !self.open.contains(&number) {
                    show(number, cx);
                }
            }
            Answer::Picked(number, purpose, path) => {
                self.picking = false;
                match (self.pages.get_mut(&number), path) {
                    (Some(Page::Export(page)), Some(path)) => page.picked(purpose, &path),
                    (Some(Page::Raw(page)), Some(path)) => page.picked(&path),
                    _ => {}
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
            let (folder, purpose) = match page {
                Page::Export(page) => (page.show.take(), page.wants.take()),
                Page::Raw(page) => (page.show.take(), page.wants.take()),
                _ => continue,
            };
            if let Some(folder) = folder {
                let open = self.opener;
                let started = cx.services.tasks.detached("media-show", move |bus| {
                    if let Err(e) = open(&folder, &mut || {}) {
                        bus.send(Message::Request(Request::Trouble(e)));
                    }
                });
                if let Err(e) = started {
                    cx.services.ask(Request::Trouble(e));
                }
            }
            if let Some(purpose) = purpose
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
            Command::Burn(studies) => {
                self.open_export(What::Studies(studies), cx);
                if let Some(Page::Export(page)) = self.pages.get_mut(&self.last) {
                    page.make_disc();
                }
            }
            Command::ExportSeries(series) => self.open_export(What::Series(series), cx),
            Command::ExportRaw(studies) => self.open_raw(What::Studies(studies), cx),
            Command::ExportSeriesRaw(series) => self.open_raw(What::Series(series), cx),
            Command::ReadMedia(paths) => self.look(paths, cx),
            _ => {}
        }
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        self.open.insert(tab);
        match self.pages.get_mut(&tab) {
            Some(Page::Export(page)) => page.ui(ui, cx),
            Some(Page::Import(page)) => page.ui(ui, cx),
            Some(Page::Raw(page)) => page.ui(ui, cx),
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
        let runs = match self.pages.get(&tab) {
            Some(Page::Export(page)) => page.is_running(),
            Some(Page::Raw(page)) => page.is_running(),
            _ => false,
        };
        if !runs {
            self.pages.remove(&tab);
        }
    }

    fn activity(&self) -> Vec<Activity> {
        let exports = self.running().map(|(number, part)| Activity {
            title: "Exporting".into(),
            detail: format!("{:.0} %", part * 100.0),
            part: Some(part),
            tab: Some(FeatureTab(Kind::Media, number)),
        });
        exports.collect()
    }

    fn status(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        if !self.looking.is_empty() {
            ui.colored_label(theme::DIM, "Looking for a DICOMDIR");
            if ui.button("Do not import").clicked() {
                self.stop_looking();
            }
        }
        for (number, part) in self.running() {
            let text = format!("Exporting, {:.0} %", part * 100.0);
            if ui.button(text).clicked() {
                show(number, cx);
            }
        }
    }

    fn settled(&self) -> bool {
        let fine = |page: &Page| match page {
            Page::Export(page) => page.settled(),
            Page::Import(page) => page.settled(),
            Page::Raw(page) => page.settled(),
            Page::Gone(_) => true,
        };
        self.looking.is_empty() && self.pages.values().all(fine)
    }

    fn begin_close(&mut self) {
        self.stop_looking();
        self.pages.retain(|_, p| !matches!(p, Page::Import(_)));
        for (_, page) in self.exports() {
            page.cancel();
        }
        for (_, page) in self.raws() {
            page.cancel();
        }
    }

    fn closing(&self) -> Option<&'static str> {
        (Arc::strong_count(&self.writing) > 1 + self.exports().count() + self.raws().count())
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
            Page::Raw(_) => json!({
                "tab": tab,
                "note": "The program has started itself again. Begin the export of raw data once more.",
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
