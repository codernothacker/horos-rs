//! "Plugins": programs of others that compute something with images, with the four groups of
//! Horos. The plug-ins of Horos are bundles for macOS and cannot run on Windows. Ours are
//! WebAssembly modules that can do nothing but compute, see the crate `viewer-plugin`.
//!
//! - [`page`] is the "Plugins Manager": what is installed, and what each one may do;
//! - [`panel`] has the parameters and the results of one plug-in. It floats over the images, or
//!   is a tab when a plug-in works on a study that is not open;
//! - [`work`] is a run on other threads, and [`save`] makes a series of its images.

mod page;
mod panel;
mod save;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod together_tests;
mod work;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::look::search;
use crate::tasks::{Post, Services, Tasks};
use crate::theme;
use crate::viewer::{StudyView, ViewId};
use eframe::egui::{Button, Ui};
use page::Page;
pub use panel::Panel;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use viewer_library::{Library, StudyId};
use viewer_plugin::{Entry, Gives, Kind as Group, Package, Store, Values, WorksOn};

const MANAGER: u32 = 0;

/// What a menu shows of a plug-in that is switched on.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub hash: String,
    /// Name and version.
    pub title: String,
    pub hint: String,
    pub group: Group,
    /// It can run without open images.
    pub whole_study: bool,
}

/// One that is installed, or why it cannot be used.
#[derive(Clone)]
pub struct Item {
    pub entry: Entry,
    /// The user has agreed to it on this computer.
    pub agreed: bool,
    pub file: PathBuf,
    pub package: Result<Package, String>,
}

/// A change of the installed ones. One after the other, on another thread.
enum Change {
    Install(Vec<u8>, bool),
    Remove(String),
    Switch(String, bool),
    /// How the last run ended.
    Note(String, Option<String>),
}

/// The panel that work on another thread is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Place {
    View(u32),
    Tab(u32),
}

enum Answer {
    /// All is read or changed, and what went wrong. Without a store nothing can be installed.
    Store(Option<Box<Store>>, Result<(), String>),
    /// A file that the user has chosen, or none.
    File(Option<File>),
    Panel(Place, u64, Box<panel::Step>),
    /// Studies of panels, and one that is merged with them has changed.
    Images(Vec<StudyId>),
}

/// The bytes of a package, and what is in it, or why it is none.
type File = Result<Box<(Vec<u8>, Package)>, String>;

/// Asks for a file with a plug-in.
type Dialog = fn(&Tasks, Post<Answer>) -> Result<(), String>;
/// Asks where a table goes, and writes it there.
type SaveDialog = fn(&Tasks, String, Post<Answer>, Place, u64) -> Result<(), String>;

pub struct Plugins {
    /// `None` while another thread has it.
    store: Option<Box<Store>>,
    /// The store can not be used, or has not been read yet.
    ready: Option<Result<(), String>>,
    items: Arc<Vec<Item>>,
    offers: Arc<Vec<Offer>>,
    changes: VecDeque<Change>,
    page: Option<Page>,
    /// One for each window with images.
    floating: BTreeMap<u32, Panel>,
    tabs: BTreeMap<u32, Panel>,
    last: u32,
    /// So that a run that nobody waits for any more is not taken for another one.
    runs: u64,
    /// What was set the last time, for as long as the program runs.
    values: BTreeMap<String, Values>,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    dialog: Dialog,
    save_dialog: SaveDialog,
}

impl Default for Plugins {
    fn default() -> Self {
        Self {
            store: None,
            ready: None,
            items: Arc::default(),
            offers: Arc::default(),
            changes: VecDeque::new(),
            page: None,
            floating: BTreeMap::new(),
            tabs: BTreeMap::new(),
            last: MANAGER,
            runs: 0,
            values: BTreeMap::new(),
            mail: None,
            dialog,
            save_dialog,
        }
    }
}

fn dialog(tasks: &Tasks, post: Post<Answer>) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let file = rfd::AsyncFileDialog::new()
        .set_title("Install a plug-in")
        .add_filter("Plug-in", &["vplug", "zip"])
        .pick_file();
    tasks.detached("plugin-dialog", move |_| {
        let picked = pollster::block_on(file).map(|f| f.path().to_owned());
        post.send(Answer::File(picked.map(read)));
    })
}

fn read(path: PathBuf) -> File {
    let bytes = viewer_plugin::read_file(&path);
    let bytes = bytes.map_err(|e| format!("The file cannot be read: {}.", e.kind()))?;
    match Package::read(&bytes) {
        Ok(package) => Ok(Box::new((bytes, package))),
        Err(e) => Err(format!("The file was not installed: {e}.")),
    }
}

fn save_dialog(
    tasks: &Tasks,
    text: String,
    post: Post<Answer>,
    place: Place,
    run: u64,
) -> Result<(), String> {
    let file = rfd::AsyncFileDialog::new()
        .set_title("Save the table")
        .add_filter("Table", &["csv"])
        .set_file_name("Table.csv")
        .save_file();
    tasks.detached("plugin-table", move |_| {
        let Some(file) = pollster::block_on(file) else {
            return;
        };
        // With the mark that tells Excel which letters it has.
        let text = format!("\u{feff}{text}");
        let saved = crate::settings::write_whole(file.path(), text.as_bytes());
        let saved = saved.map_err(|e| format!("The table was not saved: {}.", e.kind()));
        post.send(Answer::Panel(
            place,
            run,
            Box::new(panel::Step::TableSaved(saved)),
        ));
    })
}

/// Opens the store and changes it.
fn change(store: &mut Store, change: Change) -> Result<(), String> {
    match change {
        Change::Install(bytes, patient) => {
            store.install(&bytes, patient, chrono::Utc::now().timestamp())
        }
        Change::Remove(hash) => store.remove(&hash),
        Change::Switch(hash, on) => store.change(&hash, |e| e.on = on),
        Change::Note(hash, error) => store.change(&hash, |e| e.error = error),
    }
    .map_err(|e| e.to_string())
}

/// The plug-ins of each group as in the menu "Plugins" of Horos. `view` has the images that
/// they are for.
pub fn entries(
    ui: &mut Ui,
    services: Services,
    offers: &[Offer],
    study: Option<StudyId>,
    view: Option<ViewId>,
) {
    for group in Group::ALL {
        search::sub(ui, group.name(), |ui| {
            let mut none = true;
            for offer in offers.iter().filter(|o| o.group == group) {
                none = false;
                let possible = study.is_some() && (view.is_some() || offer.whole_study);
                let button = ui.add_enabled(possible, Button::new(&offer.title));
                let button = button
                    .on_hover_text(&offer.hint)
                    .on_disabled_hover_text("It needs a window with images.");
                if button.clicked()
                    && let Some(study) = study
                {
                    let command = Command::RunPlugin {
                        hash: offer.hash.clone(),
                        study,
                        view,
                    };
                    services.ask(Request::To(Kind::Plugins, command));
                    ui.close();
                }
            }
            if none {
                ui.add_enabled(false, Button::new("No plug-in is switched on"));
            }
        });
    }
    ui.separator();
    if ui.button("Plugins Manager\u{2026}").clicked() {
        services.ask(Request::To(Kind::Plugins, Command::Open));
        ui.close();
    }
}

impl Plugins {
    pub fn offers(&self) -> Arc<Vec<Offer>> {
        Arc::clone(&self.offers)
    }

    fn forget(&mut self, studies: &[StudyId]) -> Vec<StudyId> {
        let panels = self.floating.values_mut().chain(self.tabs.values_mut());
        panels.filter_map(|p| p.images_changed(studies)).collect()
    }

    /// Other images, or other studies that are merged with these. What is merged is asked in the
    /// background, as the database can take long while much is imported.
    pub fn images_changed(&mut self, studies: &[StudyId], services: Services) {
        let mut others = self.forget(studies);
        let Some((post, _)) = self.mail.as_ref().filter(|_| !others.is_empty()) else {
            return;
        };
        let (post, library, studies) = (post.clone(), services.library.clone(), studies.to_vec());
        services.tasks.query(move |_| {
            let shown: HashSet<StudyId> = studies.iter().map(|s| library.shown_in(*s)).collect();
            others.retain(|s| shown.contains(&library.shown_in(*s)));
            if !others.is_empty() {
                post.send(Answer::Images(others));
            }
        });
    }

    fn read_store(&self, cx: &FeatureContext) {
        let Some((post, _)) = &self.mail else {
            return;
        };
        let (post, library) = (post.clone(), cx.services.library.clone());
        let started = cx.services.tasks.detached("plugins", move |_| {
            save::clean(&library);
            let store = decisions(&library).and_then(|decisions| {
                Store::open(&folder(&library), &decisions).map_err(|e| e.to_string())
            });
            let (store, result) = match store {
                Ok(store) => (Some(Box::new(store)), Ok(())),
                Err(e) => (None, Err(e)),
            };
            post.send(Answer::Store(store, result));
        });
        if let Err(e) = started {
            cx.services.ask(Request::Trouble(e));
        }
    }

    fn change_next(&mut self, cx: &FeatureContext) {
        let (Some((post, _)), Some(_)) = (&self.mail, &self.store) else {
            return;
        };
        let Some(next) = self.changes.pop_front() else {
            return;
        };
        let Some(mut store) = self.store.take() else {
            return;
        };
        let post = post.clone();
        let started = cx.services.tasks.detached("plugins", move |_| {
            let result = change(&mut store, next);
            post.send(Answer::Store(Some(store), result));
        });
        if let Err(e) = started {
            cx.services.ask(Request::Trouble(e));
            // The store went down with the thread.
            self.read_store(cx);
        }
    }

    fn take_store(&mut self, store: Option<Box<Store>>, result: Result<(), String>) {
        if let Some(store) = &store {
            let item = |p: &viewer_plugin::Installed| Item {
                entry: p.entry.clone(),
                agreed: p.agreed,
                file: store.file(&p.entry.hash),
                package: p.package.clone(),
            };
            let mut items: Vec<Item> = store.plugins.iter().map(item).collect();
            items.sort_by_key(|i| {
                let group = i.package.as_ref().ok().map(|p| p.manifest.kind);
                (group, i.entry.title.to_lowercase())
            });
            let offer = |i: &Item| {
                let manifest = &i.package.as_ref().ok()?.manifest;
                let view = [Gives::Images, Gives::Rois];
                i.entry.on.then(|| Offer {
                    hash: i.entry.hash.clone(),
                    title: manifest.title(),
                    hint: manifest.description.clone(),
                    group: manifest.kind,
                    whole_study: manifest.works_on == WorksOn::Study
                        && !view.into_iter().any(|v| manifest.gives(v)),
                })
            };
            self.offers = Arc::new(items.iter().filter_map(offer).collect());
            self.items = Arc::new(items);
        }
        let known = |hash: &str| self.offers.iter().any(|o| o.hash == hash);
        for panel in self.floating.values_mut().chain(self.tabs.values_mut()) {
            if !known(panel.hash()) {
                panel.end();
            }
        }
        if let Some(page) = &mut self.page {
            page.changed(result.clone());
        }
        if self.ready.is_none() || store.is_none() {
            self.ready = Some(result);
        }
        self.store = store;
    }

    fn panel(&mut self, place: Place) -> Option<&mut Panel> {
        match place {
            Place::View(id) => self.floating.get_mut(&id),
            Place::Tab(tab) => self.tabs.get_mut(&tab),
        }
    }

    fn run(&mut self, hash: &str, study: StudyId, view: Option<ViewId>, cx: &mut FeatureContext) {
        let item = self.items.iter().find(|i| i.entry.hash == hash);
        let Some((item, Ok(package))) = item.map(|i| (i, &i.package)) else {
            let text = "This plug-in is not installed any more.";
            return cx.services.ask(Request::Trouble(text.into()));
        };
        let values = self.values.get(hash).cloned();
        let values = values.unwrap_or_else(|| package.manifest.defaults());
        let place = match view {
            Some(view) => Place::View(view.0),
            None => Place::Tab(self.last + 1),
        };
        self.runs += 1;
        let panel = Panel::new(place, self.runs, item, package, study, values);
        match place {
            Place::View(id) => {
                if let Some(mut old) = self.floating.insert(id, panel) {
                    self.runs = self.runs.max(old.stop());
                }
            }
            Place::Tab(tab) => {
                self.last = tab;
                self.tabs.insert(tab, panel);
                let tab = FeatureTab(Kind::Plugins, tab);
                cx.services.ask(Request::Show(tab));
            }
        }
    }

    /// The windows with images that have a panel.
    pub fn views(&self) -> Vec<ViewId> {
        self.floating.keys().copied().map(ViewId).collect()
    }

    /// The window with images is closed.
    pub fn view_gone(&mut self, id: ViewId) {
        if let Some(mut panel) = self.floating.remove(&id.0) {
            panel.stop();
        }
    }

    /// Before each frame: what a panel needs of its images, and what it has for them.
    pub fn with_view(&mut self, view: &mut StudyView, services: Services) {
        let id = view.id.0;
        let (Some(panel), Some((post, _))) = (self.floating.get_mut(&id), &self.mail) else {
            return;
        };
        if panel.has_ended() {
            panel.stop();
            view.set_preview(None);
            self.floating.remove(&id);
            return;
        }
        panel.follow(view, services, post);
    }

    /// The panel above the images of a window. After them, so that it gets the mouse first.
    pub fn float(&mut self, ui: &Ui, view: ViewId, cx: &mut FeatureContext) {
        if let Some(panel) = self.floating.get_mut(&view.0) {
            panel.float(ui, cx);
        }
    }

    /// Without the dialog, for tests and `--flow`.
    pub fn choose(&mut self, path: PathBuf) {
        if let Some(page) = &mut self.page {
            page.file(Some(read(path)));
        }
    }

    /// As the button that agrees to the installation.
    pub fn agree(&mut self, patient: bool) {
        if let Some(page) = &mut self.page {
            page.install(Some(patient));
        }
    }

    /// The last tab with a plug-in, or the panel of a window with images.
    pub fn at_work(&mut self, view: Option<ViewId>) -> Option<&mut Panel> {
        match view {
            Some(view) => self.floating.get_mut(&view.0),
            None => self.tabs.values_mut().last(),
        }
    }

    pub fn installed(&self) -> &[Item] {
        &self.items
    }
}

fn folder(library: &Library) -> PathBuf {
    library.root().join("plugins")
}

/// Set for a program that a script drives, such as `--flow`.
static UNATTENDED: AtomicBool = AtomicBool::new(false);

/// What the script agrees to must not count for the user of this computer.
pub fn unattended() {
    UNATTENDED.store(true, Ordering::Relaxed);
}

/// What the user has agreed to. Not in the library, which others can bring or write into.
fn decisions(library: &Library) -> Result<PathBuf, String> {
    if cfg!(test) || UNATTENDED.load(Ordering::Relaxed) {
        return Ok(library.root().join("viewer-plugins-of-a-script.json"));
    }
    Ok(crate::settings::computer_folder()?.join("viewer-plugins.json"))
}

impl Feature for Plugins {
    fn name(&self) -> &'static str {
        "Plugins"
    }

    fn title(&self, tab: u32) -> String {
        match self.tabs.get(&tab) {
            Some(panel) => panel.title(),
            None => "Plugins Manager".into(),
        }
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
        self.read_store(cx);
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(answer) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            match answer {
                Answer::Store(store, result) => self.take_store(store, result),
                Answer::File(file) => {
                    if let Some(page) = &mut self.page {
                        page.file(file);
                    }
                }
                Answer::Images(studies) => {
                    self.forget(&studies);
                }
                Answer::Panel(place, run, step) => {
                    let note = self
                        .panel(place)
                        .filter(|p| p.waits_for(run))
                        .and_then(|p| p.receive(*step, cx.services));
                    if let Some((hash, error)) = note {
                        self.changes.push_back(Change::Note(hash, error));
                    }
                }
            }
        }
        if let Some((post, _)) = &self.mail {
            for panel in self.tabs.values_mut() {
                panel.follow_study(cx.services, post);
            }
            for panel in self.floating.values_mut().chain(self.tabs.values_mut()) {
                if let Some(text) = panel.wants_file.take() {
                    let (place, run) = (panel.place(), panel.run_number());
                    let asked =
                        (self.save_dialog)(cx.services.tasks, text, post.clone(), place, run);
                    if let Err(e) = asked {
                        panel.table_said = Some(Err(e));
                    }
                }
                self.values
                    .insert(panel.hash().to_owned(), panel.values().clone());
            }
            if let Some(page) = &mut self.page {
                if let Some(path) = page.wants_look.take() {
                    let post = post.clone();
                    let read = move |_: &_| post.send(Answer::File(Some(read(path))));
                    match cx.services.tasks.detached("plugins", read) {
                        Ok(()) => page.choosing = true,
                        Err(e) => page.said = Some(Err(e)),
                    }
                }
                if std::mem::take(&mut page.wants_file) {
                    match (self.dialog)(cx.services.tasks, post.clone()) {
                        Ok(()) => page.choosing = true,
                        Err(e) => page.said = Some(Err(e)),
                    }
                }
                self.changes.extend(page.changes.drain(..));
            }
        }
        // A tab of a plug-in that was removed.
        for (tab, _) in self.tabs.iter().filter(|p| p.1.has_ended()) {
            let tab = FeatureTab(Kind::Plugins, *tab);
            cx.services.ask(Request::Close(tab));
        }
        self.change_next(cx);
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        match command {
            Command::Open => {
                self.page.get_or_insert_default();
                let tab = FeatureTab(Kind::Plugins, MANAGER);
                cx.services.ask(Request::Show(tab));
            }
            Command::RunPlugin { hash, study, view } => self.run(&hash, study, view, cx),
            _ => {}
        }
    }

    fn imported(&mut self, studies: &[StudyId], cx: &mut FeatureContext) {
        self.images_changed(studies, cx.services);
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if tab == MANAGER
            && let Some(page) = &mut self.page
        {
            return page.ui(ui, &self.items, self.ready.as_ref(), cx.own_window);
        }
        match self.tabs.get_mut(&tab) {
            Some(panel) => panel.page(ui, cx),
            None => theme::notice(ui, ui.max_rect(), "Nothing to show", "", theme::DIM),
        }
    }

    fn tab_closed(&mut self, tab: u32) {
        if tab == MANAGER {
            self.page = None;
        } else if let Some(mut panel) = self.tabs.remove(&tab) {
            panel.stop();
        }
    }

    fn settled(&self) -> bool {
        let mut panels = self.floating.values().chain(self.tabs.values());
        (self.mail.is_none() || self.ready.is_some())
            && self.changes.is_empty()
            && (self.store.is_some() || matches!(self.ready, None | Some(Err(_))))
            && panels.all(Panel::settled)
    }

    fn state(&self) -> String {
        let panels = self.floating.values().chain(self.tabs.values());
        let panels: Vec<String> = panels.map(Panel::state).collect();
        format!("{} installed; {}", self.items.len(), panels.join("; "))
    }

    fn begin_close(&mut self) {
        for panel in self.floating.values_mut().chain(self.tabs.values_mut()) {
            panel.stop();
        }
    }

    fn closing(&self) -> Option<&'static str> {
        save::is_taking().then_some("saving the images of a plug-in")
    }

    fn save(&self) -> Value {
        // A panel begins with a study, and one that has been left is not begun again.
        json!({ "manager": self.page.is_some() })
    }

    fn restore(&mut self, saved: &Value, _: &mut FeatureContext) {
        if saved["manager"] == json!(true) {
            self.page.get_or_insert_default();
        }
    }
}
