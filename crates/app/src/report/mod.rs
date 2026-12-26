//! Reports: a document that the user writes in a program of their own, and the PDF of it that
//! goes into the library. The rules for both are in `viewer-report`.
//!
//! In the library folder, `reports` has the drafts and `report-work` files that are needed for
//! a moment only. The latter is emptied at the start and at the end.

mod dates;
mod page;
pub mod pages;
mod states;
#[cfg(test)]
mod tests;
pub mod work;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::pacs::widgets;
use crate::shell;
use crate::tasks::{Post, Services, Tasks, lock};
use crate::theme;
use eframe::egui::Ui;
use page::Reports;
pub use page::{ReportPage, Step};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub use states::States;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, Weak};
use viewer_library::{Library, StudyId};
use viewer_report::{Draft, Drafts, Finished, Kept, Office, Shared, State, Watch};
use work::{Origin, Prepared, Wish};

const DRAFTS: &str = "reports";
/// In the library. Emptied at the start and at the end.
pub const WORK: &str = "report-work";
/// Of the picture of a page, dots.
pub const WIDTH: u32 = 1240;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub measurements: bool,
    pub key_images: bool,
    /// Names of ROIs and texts on the key images.
    pub names: bool,
    /// Ours when there is none.
    pub template: Option<PathBuf>,
    /// Those that can be chosen.
    pub templates: Vec<PathBuf>,
    /// The button of a study with one draft opens this draft, and not only the page.
    pub direct: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            measurements: true,
            key_images: true,
            names: false,
            template: None,
            templates: Vec::new(),
            direct: true,
        }
    }
}

/// What the screens show of a draft.
#[derive(Clone, Debug)]
pub struct Info {
    pub id: String,
    pub study: String,
    pub document: PathBuf,
    pub created: u64,
    pub kept: Vec<Kept>,
    pub finished: Vec<Finished>,
    /// Something is in no finished version.
    pub open: bool,
    pub state: State,
}

impl Info {
    fn of(draft: &Draft, state: State) -> Self {
        Self {
            id: draft.id().to_owned(),
            study: draft.subject().study_instance_uid.clone(),
            document: draft.document(),
            created: draft.created(),
            kept: draft.kept().to_vec(),
            finished: draft.finished().to_vec(),
            open: draft.is_open(),
            state,
        }
    }
}

/// What the user can ask for in a tab.
#[derive(Clone, Debug, PartialEq)]
pub enum Wanted {
    New {
        replaces: Vec<String>,
    },
    Edit(String),
    GoBack {
        draft: String,
        copy: u32,
        is_closed: bool,
    },
    Discard(String),
    /// A PDF from LibreOffice.
    Convert {
        draft: String,
        is_closed: bool,
    },
    /// A PDF that the user picks.
    Pick {
        draft: String,
        is_closed: bool,
    },
    Template,
    Page(usize),
    /// The PDF that is looked at, in the program for such files.
    ShowPdf,
    /// A finished report.
    Open(PathBuf),
    Finish,
    SaveSettings,
}

/// Results of work on other threads.
pub enum Answer {
    /// At the start.
    Drafts(Loaded),
    Draft(Box<Info>),
    /// Another state of the same draft was made without the watch.
    Changed(Box<Info>),
    Created(u32, Result<(Box<Draft>, Vec<String>), String>),
    Discarded(u32, String, Result<(), String>),
    /// Windows asks for a program for the document.
    Asked(u32),
    /// Something that ends without more than an error.
    Done(u32, Result<(), String>),
    Template(Option<PathBuf>),
    Page(u32, Step),
    Finished(Vec<(StudyId, u32, bool)>),
    /// Something was imported for the studies of these pages.
    Imported(Vec<u32>),
}

/// Asks for a file with this ending. None when the user has cancelled.
pub type Dialog =
    fn(&Tasks, &'static str, Box<dyn FnOnce(Option<PathBuf>) + Send>) -> Result<(), String>;

/// The folder for files that are needed for a moment. The last thread that works, or the end
/// of the program, removes it. What another program still shows goes at the next start.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Known {
    shared: Shared,
    info: Info,
}

pub struct Report {
    pub pages: BTreeMap<u32, ReportPage>,
    /// Number of the newest tab.
    last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    drafts: BTreeMap<String, Known>,
    /// Drafts whose files cannot be read.
    bad: usize,
    loaded: bool,
    watch: Option<Watch>,
    pub states: States,
    /// Every thread that works has a copy. `None` before the start and after the end.
    folder: Option<Arc<Folder>>,
    working: Weak<Folder>,
    /// For the start of the program that edits or shows a file.
    pub opener: shell::Opener,
    pub office: fn() -> Option<Office>,
    pub dialog: Dialog,
    /// Reports are written to the library one at a time.
    one: Arc<Mutex<()>>,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            pages: BTreeMap::new(),
            last: 0,
            mail: None,
            drafts: BTreeMap::new(),
            bad: 0,
            loaded: false,
            watch: None,
            states: States::default(),
            folder: None,
            working: Weak::new(),
            opener: shell::open_file,
            office: Office::find,
            dialog,
            one: Arc::default(),
        }
    }
}

fn dialog(
    tasks: &Tasks,
    ending: &'static str,
    done: Box<dyn FnOnce(Option<PathBuf>) + Send>,
) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let file = rfd::AsyncFileDialog::new()
        .add_filter(ending.to_uppercase(), &[ending])
        .pick_file();
    tasks.detached("report-dialog", move |_| {
        done(pollster::block_on(file).map(|f| f.path().to_owned()));
    })
}

/// What was there at the start.
pub struct Loaded {
    drafts: Vec<Draft>,
    /// How many cannot be read.
    bad: usize,
    /// The library has got reports that were waiting.
    taken: bool,
}

/// At the start: all drafts, with what was saved while the program did not run, and finished
/// reports that the library does not have yet.
fn load(library: &Library, drafts: &Drafts, folder: &Path) -> Loaded {
    // What another start has left, such as a PDF that was open in another program.
    let _ = std::fs::remove_dir_all(folder);
    let Ok(mut listed) = drafts.list() else {
        return Loaded {
            drafts: Vec::new(),
            bad: 1,
            taken: false,
        };
    };
    let mut taken = false;
    for draft in &mut listed.drafts {
        let waiting = draft.finished().iter().filter(|f| f.waits.is_some());
        let waiting: Vec<String> = waiting.map(|f| f.uid.clone()).collect();
        for uid in waiting {
            // It is tried again at the next start.
            taken |= work::take_in(library, draft, &uid, folder).is_ok();
        }
    }
    Loaded {
        drafts: listed.drafts,
        bad: listed.bad.len(),
        taken,
    }
}

impl Report {
    fn post(&self) -> Option<Post<Answer>> {
        self.mail.as_ref().map(|m| m.0.clone())
    }

    /// Runs on another thread, and the end of the program waits for it.
    fn run(
        &self,
        services: Services,
        work: impl FnOnce(&Library, &Post<Answer>, &Path) + Send + 'static,
    ) {
        let (Some(post), Some(folder)) = (self.post(), self.folder.clone()) else {
            return;
        };
        let library = services.library.clone();
        let started = services.tasks.detached("report", move |_| {
            work(&library, &post, &folder.0);
            drop(library);
            drop(folder);
        });
        if let Err(e) = started {
            services.ask(Request::Trouble(e));
        }
    }

    /// The drafts of a study, the newest first.
    pub fn of_study(&self, uid: Option<&str>) -> Vec<Info> {
        let all = self.drafts.values().map(|k| &k.info);
        let mut found: Vec<Info> = all.filter(|i| Some(&*i.study) == uid).cloned().collect();
        found.sort_by(|a, b| (b.created, &b.id).cmp(&(a.created, &a.id)));
        found
    }

    fn learn(&mut self, info: Info) {
        if let Some(known) = self.drafts.get_mut(&info.id) {
            known.info = info;
        }
        self.tell_states();
    }

    fn tell_states(&mut self) {
        let open = self.drafts.values().filter(|k| k.info.open);
        self.states.drafts = open.map(|k| k.info.study.clone()).collect();
    }

    fn add(&mut self, draft: Draft) {
        let Some(watch) = &self.watch else {
            return;
        };
        let info = Info::of(&draft, State::Changing);
        let id = info.id.clone();
        let shared = watch.add(draft);
        self.drafts.insert(id, Known { shared, info });
    }

    fn open_tab(&mut self, tab: u32, study: StudyId, services: Services) {
        self.last = self.last.max(tab);
        self.pages.insert(tab, ReportPage::new(study));
        self.read(tab, services);
    }

    /// The study and its finished reports.
    fn read(&mut self, tab: u32, services: Services) {
        let Some(page) = self.pages.get_mut(&tab) else {
            return;
        };
        page.reading += 1;
        let study = page.study;
        self.run(services, move |library, post, _| {
            let read = || -> Result<Reports, String> {
                let row = library.study(study).map_err(|e| e.to_string())?;
                let (versions, unreadable) = work::versions(library, study)?;
                Ok(Reports {
                    row: row.map(Box::new),
                    versions,
                    unreadable,
                })
            };
            post.send(Answer::Page(tab, Step::Read(read())));
        });
    }

    fn shared(&self, id: &str) -> Option<Shared> {
        let known = self.drafts.get(id)?;
        if let Some(watch) = &self.watch {
            watch.wake(&known.shared);
        }
        Some(known.shared.clone())
    }

    fn prepare(
        &mut self,
        tab: u32,
        id: &str,
        is_closed: bool,
        file: Option<PathBuf>,
        services: Services,
    ) {
        let Some(shared) = self.shared(id) else {
            return;
        };
        let office = (self.office)();
        let Some(page) = self.pages.get_mut(&tab) else {
            return;
        };
        let cancel = page.begin(id, file.is_some());
        let study = page.study;
        self.run(services, move |library, post, folder| {
            let origin = match (&file, &office) {
                (Some(file), _) => Ok(Origin::File(file)),
                (None, Some(office)) => Ok(Origin::Office(office, folder)),
                (None, None) => Err("LibreOffice is not installed.".to_owned()),
            };
            let prepared =
                origin.and_then(|o| work::prepare(library, study, &shared, is_closed, o, &cancel));
            tell(&shared, post);
            // The same file again when the user says that the document is closed.
            let asked = matches!(prepared, Ok(Prepared::AskClosed));
            let file = file.filter(|_| asked);
            post.send(Answer::Page(tab, Step::Prepared(cancel, prepared, file)));
        });
    }

    fn draw(&mut self, tab: u32, number: usize, services: Services) {
        let Some(pdf) = self.pages.get(&tab).and_then(ReportPage::pdf) else {
            return;
        };
        self.run(services, move |_, post, _| {
            let drawn = pages::draw(&pdf, number, WIDTH);
            post.send(Answer::Page(tab, Step::Drawn(pdf, drawn)));
        });
    }

    /// Opens a file with the program that the user has for it.
    fn start_program(
        &self,
        tab: u32,
        services: Services,
        file: impl FnOnce(&Path) -> Result<PathBuf, String> + Send + 'static,
    ) {
        let open = self.opener;
        self.run(services, move |_, post, folder| {
            let done = file(folder).and_then(|f| open(&f, &mut || post.send(Answer::Asked(tab))));
            post.send(Answer::Done(tab, done));
        });
    }

    fn pick(
        &mut self,
        ending: &'static str,
        cx: &FeatureContext,
        answer: impl FnOnce(Option<PathBuf>) -> Answer + Send + 'static,
    ) {
        let Some(post) = self.post() else {
            return;
        };
        let done = Box::new(move |path| post.send(answer(path)));
        if let Err(e) = (self.dialog)(cx.services.tasks, ending, done) {
            cx.services.ask(Request::Trouble(e));
        }
    }

    pub fn want(&mut self, tab: u32, wanted: Wanted, cx: &mut FeatureContext) {
        let services = cx.services;
        let Some(page) = self.pages.get_mut(&tab) else {
            return;
        };
        page.error = None;
        page.asked = false;
        let study = page.study;
        match wanted {
            Wanted::New { replaces } => {
                if std::mem::replace(&mut page.creating, true) {
                    return;
                }
                page.notes.clear();
                let settings = &cx.settings.report;
                let wish = Wish {
                    study,
                    measurements: settings.measurements,
                    key_images: settings.key_images,
                    names: settings.names,
                    template: settings.template.clone(),
                    replaces,
                    fonts: services.tasks.bus.ctx().fonts(|f| f.definitions().clone()),
                };
                let drafts = Drafts::new(services.library.root().join(DRAFTS));
                self.run(services, move |library, post, _| {
                    let made = work::new_report(library, &drafts, wish);
                    let made = made.map(|(draft, notes)| (Box::new(draft), notes));
                    post.send(Answer::Created(tab, made));
                });
            }
            Wanted::Edit(id) => {
                let Some(shared) = self.shared(&id) else {
                    return;
                };
                self.start_program(tab, services, move |_| {
                    let document = shared.lock().document();
                    match document.is_file() {
                        true => Ok(document),
                        false => Err("The document is not there. Go back to a saved state.".into()),
                    }
                });
            }
            Wanted::GoBack {
                draft,
                copy,
                is_closed,
            } => {
                let Some(shared) = self.shared(&draft) else {
                    return;
                };
                self.run(services, move |_, post, _| {
                    let done = shared.lock().go_back(copy, is_closed);
                    tell(&shared, post);
                    let answer = match done {
                        Err(viewer_report::DraftError::PerhapsOpen) => {
                            Answer::Page(tab, Step::AskGoBack(draft, copy))
                        }
                        done => Answer::Done(tab, done.map_err(|e| format!("Not done: {e}."))),
                    };
                    post.send(answer);
                });
            }
            Wanted::Discard(id) => {
                let Some(shared) = self.shared(&id) else {
                    return;
                };
                self.run(services, move |_, post, _| {
                    let done = shared.lock().discard();
                    let done = done.map(drop).map_err(|e| format!("Not discarded: {e}."));
                    post.send(Answer::Discarded(tab, id, done));
                });
            }
            Wanted::Convert { draft, is_closed } => {
                self.prepare(tab, &draft, is_closed, None, services);
            }
            Wanted::Pick { draft, is_closed } => match page.picked.take() {
                Some(file) if is_closed => {
                    self.prepare(tab, &draft, true, Some(file), services);
                }
                _ => self.pick("pdf", cx, move |path| {
                    Answer::Page(tab, Step::Picked(draft, is_closed, path))
                }),
            },
            Wanted::Template => self.pick("odt", cx, Answer::Template),
            Wanted::Page(number) => self.draw(tab, number, services),
            Wanted::ShowPdf => {
                let Some(pdf) = page.pdf() else {
                    return;
                };
                page.was_shown();
                self.start_program(tab, services, move |f| work::write_to_look(&pdf, f));
            }
            Wanted::Open(path) => {
                self.start_program(tab, services, move |f| work::copy_to_look(&path, f));
            }
            Wanted::Finish => {
                let Some((id, mut ready, title)) = page.write() else {
                    return;
                };
                let Some(shared) = self.shared(&id) else {
                    return;
                };
                let one = Arc::clone(&self.one);
                self.run(services, move |library, post, folder| {
                    let done = {
                        let _one = lock(&one);
                        work::finish_report(library, study, &shared, &mut ready, &title, folder)
                    };
                    tell(&shared, post);
                    post.send(Answer::Page(tab, Step::Finished(done, ready)));
                });
            }
            Wanted::SaveSettings => services.ask(Request::SaveSettings),
        }
    }

    fn receive(&mut self, answer: Answer, cx: &mut FeatureContext) {
        let services = cx.services;
        match answer {
            Answer::Drafts(Loaded { drafts, bad, taken }) => {
                (self.loaded, self.bad) = (true, bad);
                if taken {
                    // A tab may have read the library before.
                    services.ask(Request::LibraryChanged);
                    for tab in self.pages.keys().copied().collect::<Vec<_>>() {
                        self.read(tab, services);
                    }
                }
                for draft in drafts {
                    self.add(draft);
                }
                self.tell_states();
            }
            Answer::Draft(info) => self.learn(*info),
            Answer::Changed(info) => {
                // The watch knows better in which state the document is.
                let state = self.drafts.get(&info.id).map(|k| k.info.state.clone());
                let state = state.unwrap_or(State::Changing);
                self.learn(Info { state, ..*info });
            }
            Answer::Created(tab, made) => {
                let page = self.pages.get_mut(&tab);
                let made = match (made, page) {
                    (Ok((draft, notes)), page) => {
                        if let Some(page) = page {
                            page.creating = false;
                            page.notes = notes;
                        }
                        Some(draft)
                    }
                    (Err(e), Some(page)) => {
                        page.creating = false;
                        page.error = Some(e);
                        None
                    }
                    (Err(e), None) => {
                        services.ask(Request::Trouble(e));
                        None
                    }
                };
                if let Some(draft) = made {
                    self.add(*draft);
                    self.tell_states();
                }
            }
            Answer::Discarded(tab, id, done) => match done {
                Ok(()) => {
                    if let (Some(known), Some(watch)) = (self.drafts.remove(&id), &self.watch) {
                        watch.remove(&known.shared);
                    }
                    self.tell_states();
                }
                Err(e) => self.trouble(tab, e, services),
            },
            Answer::Asked(tab) => {
                if let Some(page) = self.pages.get_mut(&tab) {
                    page.asked = true;
                }
            }
            Answer::Done(tab, done) => {
                if let Err(e) = done {
                    self.trouble(tab, e, services);
                }
            }
            Answer::Template(path) => {
                if let Some(path) = path {
                    let settings = &mut cx.settings.report;
                    settings.templates.retain(|t| *t != path);
                    settings.templates.push(path.clone());
                    settings.template = Some(path);
                    services.ask(Request::SaveSettings);
                }
            }
            Answer::Page(tab, step) => {
                if let Step::Finished(Ok(_), _) = &step
                    && let Some(page) = self.pages.get(&tab)
                {
                    self.states.finished(page.study);
                    services.ask(Request::LibraryChanged);
                    services.ask(Request::ImagesArrived(page.study));
                    self.read(tab, services);
                }
                if let Step::Picked(draft, is_closed, Some(path)) = step {
                    self.prepare(tab, &draft, is_closed, Some(path), services);
                    return;
                }
                let Some(page) = self.pages.get_mut(&tab) else {
                    // The tab is closed, but this must be known.
                    if let Step::Finished(done, _) = step {
                        services.ask(Request::LibraryChanged);
                        if let Err(e) = done {
                            services.ask(Request::Trouble(e));
                        }
                    }
                    return;
                };
                if page.receive(step, services.tasks.bus.ctx()) {
                    self.draw(tab, 0, services);
                }
            }
            Answer::Finished(found) => {
                for (study, images, finished) in found {
                    self.states.learn(study, images, finished);
                }
            }
            Answer::Imported(tabs) => {
                for tab in tabs {
                    self.read(tab, services);
                }
            }
        }
    }

    fn trouble(&mut self, tab: u32, text: String, services: Services) {
        match self.pages.get_mut(&tab) {
            Some(page) => page.error = Some(text),
            None => services.ask(Request::Trouble(text)),
        }
    }
}

/// The new state of a draft, after work that the watch does not know of.
fn tell(shared: &Shared, post: &Post<Answer>) {
    let info = Info::of(&shared.lock(), State::Changing);
    post.send(Answer::Changed(Box::new(info)));
}

impl Feature for Report {
    fn name(&self) -> &'static str {
        "Reports"
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
        let folder = Arc::new(Folder(cx.services.library.root().join(WORK)));
        self.working = Arc::downgrade(&folder);
        self.folder = Some(folder);
        if let Some(post) = self.post() {
            let started = Watch::start(move |draft, state| {
                post.send(Answer::Draft(Box::new(Info::of(draft, state))));
            });
            match started {
                Ok(watch) => self.watch = Some(watch),
                Err(e) => {
                    let text = format!("Reports cannot be watched: {}", e.kind());
                    cx.services.ask(Request::Trouble(text));
                }
            }
        }
        self.run(cx.services, move |library, post, folder| {
            let drafts = Drafts::new(library.root().join(DRAFTS));
            post.send(Answer::Drafts(load(library, &drafts, folder)));
        });
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(answer) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            self.receive(answer, cx);
        }
        let unknown = self.states.take_unknown();
        if !unknown.is_empty()
            && let Some(post) = self.post()
        {
            let library = cx.services.library.clone();
            cx.services.tasks.query(move |_| {
                let found = unknown.into_iter();
                let found = found.map(|(s, n)| (s, n, work::has_finished(&library, s)));
                post.send(Answer::Finished(found.collect()));
            });
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        if let Command::Reports(study) = command {
            let known = self.pages.iter().find(|(_, p)| p.study == study);
            let tab = known.map(|(tab, _)| *tab);
            let tab = tab.unwrap_or_else(|| {
                self.open_tab(self.last + 1, study, cx.services);
                self.last
            });
            if let Some(page) = self.pages.get_mut(&tab) {
                page.direct = cx.settings.report.direct;
            }
            cx.services
                .ask(Request::Show(FeatureTab(Kind::Report, tab)));
        }
    }

    fn imported(&mut self, studies: &[StudyId], cx: &mut FeatureContext) {
        if self.pages.is_empty() {
            return;
        }
        // Not here: while much is imported, the database can take seconds to answer.
        let pages: Vec<(u32, StudyId)> = self.pages.iter().map(|(t, p)| (*t, p.study)).collect();
        let studies = studies.to_vec();
        self.run(cx.services, move |library, post, _| {
            let shown: Vec<StudyId> = studies.iter().map(|s| library.shown_in(*s)).collect();
            let of = |study| studies.contains(study) || shown.contains(study);
            let tabs: Vec<u32> = pages.iter().filter(|p| of(&p.1)).map(|p| p.0).collect();
            if !tabs.is_empty() {
                post.send(Answer::Imported(tabs));
            }
        });
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        let uid = self.pages.get(&tab).and_then(ReportPage::uid);
        let drafts = self.of_study(uid.as_deref());
        let (loaded, bad) = (self.loaded, self.bad);
        let has_office = (self.office)().is_some();
        let mut wanted = Vec::new();
        widgets::page(ui, cx.own_window, |ui| match self.pages.get_mut(&tab) {
            Some(page) => {
                let more = page::More {
                    drafts: &drafts,
                    loaded,
                    bad,
                    has_office,
                    settings: &mut cx.settings.report,
                };
                wanted = page.ui(ui, more);
            }
            None => theme::notice(ui, ui.max_rect(), "Nothing to show here", "", theme::DIM),
        });
        // Not until it is known that there is no other one.
        if let Some(page) = self.pages.get_mut(&tab)
            && loaded
            && page.uid().is_some()
            && std::mem::take(&mut page.direct)
            && let [draft] = drafts.as_slice()
            && draft.open
            && matches!(
                &draft.state,
                State::Changing | State::Kept(Kept { whole: true, .. })
            )
        {
            wanted.push(Wanted::Edit(draft.id.clone()));
        }
        for wanted in wanted {
            self.want(tab, wanted, cx);
        }
    }

    /// What is written for the library goes on.
    fn tab_closed(&mut self, tab: u32) {
        if let Some(page) = self.pages.remove(&tab) {
            page.cancel();
        }
    }

    fn settled(&self) -> bool {
        self.loaded && self.pages.values().all(ReportPage::settled)
    }

    fn state(&self) -> String {
        let steps = self.pages.values().map(ReportPage::state);
        steps.collect::<Vec<_>>().join(", ")
    }

    fn error(&self) -> Option<String> {
        self.pages.values().find_map(|p| p.error.clone())
    }

    fn begin_close(&mut self) {
        for page in self.pages.values() {
            page.cancel();
        }
        if let Some(watch) = &mut self.watch {
            watch.end();
        }
        self.folder = None;
    }

    fn closing(&self) -> Option<&'static str> {
        let watching = self.watch.as_ref().is_some_and(|w| !w.has_ended());
        (watching || self.working.strong_count() > 0).then_some("Keeping the reports")
    }

    fn save(&self) -> Value {
        let pages = self.pages.iter();
        pages
            .map(|(tab, page)| json!({ "tab": tab, "study": page.study.0 }))
            .collect()
    }

    fn restore(&mut self, saved: &Value, cx: &mut FeatureContext) {
        for page in saved.as_array().into_iter().flatten() {
            let tab = page["tab"].as_u64().and_then(|n| u32::try_from(n).ok());
            if let (Some(tab), Some(study)) = (tab, page["study"].as_i64()) {
                self.open_tab(tab, StudyId(study), cx.services);
            }
        }
    }
}
