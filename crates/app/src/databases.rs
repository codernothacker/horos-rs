//! The databases that the user has: a list, and the way from one to another.
//!
//! One is open at a time. The next one is opened, and held, before anything of the first one
//! ends, so a drive that is missing or a database that somebody else uses changes nothing. Then
//! the whole [`crate::app::App`] ends as at the end of the program and a new one begins: every
//! listener, transfer, import and page has the library that it was made with, and none of them
//! can write into another one.
//!
//! The list only names folders. Nothing here deletes or moves a file of a database.

use crate::settings::{self, Settings, write_whole};
use crate::tasks::{Post, Tasks};
use crate::theme;
use eframe::egui::{
    self, Align, Button, Color32, Frame, Id, Key, Layout, Modal, Modifiers, RichText, ScrollArea,
    Stroke, TextEdit, Ui, vec2,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;
use viewer_library::{Error, Library};

const FILE: &str = "viewer-databases.json";
/// Somebody who holds the library may just be ending.
const WAIT: Duration = Duration::from_secs(5);
/// Of a name, in letters.
const LONGEST: usize = 60;
const MOST: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub folder: PathBuf,
    /// Given by the user. Without it, the name of the folder.
    #[serde(default)]
    pub name: String,
}

impl Known {
    pub fn name(&self) -> String {
        match self.name.trim() {
            "" => name_of(&self.folder),
            name => name.into(),
        }
    }
}

fn name_of(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The one way in which a folder is written here, so that two of them can be compared without a
/// look at the disk. One that is not there stays as it is.
pub fn plain(folder: &Path) -> PathBuf {
    let found = folder.canonicalize();
    let found = found.or_else(|_| std::path::absolute(folder));
    without_prefix(found.unwrap_or_else(|_| folder.into()))
}

/// Windows resolves names to a form that starts with `\\?\` and that nobody can read well.
fn without_prefix(folder: PathBuf) -> PathBuf {
    match folder.to_str().and_then(|f| f.strip_prefix(r"\\?\")) {
        // `\\?\UNC\` and names of volumes need it. So do the longest paths.
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') && rest.len() < 240 => rest.into(),
        _ => folder,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    pub known: Vec<Known>,
    /// The program begins with it, unless the command line names another one.
    pub last: Option<PathBuf>,
}

/// Why there is no list although there is a file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    /// Of the disk, or the rights. Nobody may write over it then.
    Unreadable,
    Damaged,
}

impl List {
    /// Empty when there is no file.
    pub fn load(file: &Path) -> Result<Self, Fault> {
        match std::fs::read(file) {
            Ok(text) => serde_json::from_slice(&text).map_err(|_| Fault::Damaged),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(Fault::Unreadable),
        }
    }

    fn save(&self, file: &Path) -> std::io::Result<()> {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        write_whole(file, &serde_json::to_vec_pretty(self)?)
    }

    fn at(&self, folder: &Path) -> Option<usize> {
        self.known.iter().position(|k| k.folder == folder)
    }

    pub fn name(&self, folder: &Path) -> String {
        let known = self.at(folder).map(|i| self.known[i].name());
        known.unwrap_or_else(|| name_of(folder))
    }

    pub fn add(&mut self, folder: &Path) {
        if self.at(folder).is_none() && self.known.len() < MOST {
            self.known.push(Known {
                folder: folder.into(),
                name: String::new(),
            });
        }
    }

    /// The folder and all that is in it stay as they are.
    pub fn remove(&mut self, folder: &Path) {
        if let Some(at) = self.at(folder) {
            self.known.remove(at);
        }
        if self.last.as_ref().is_some_and(|l| *l == folder) {
            self.last = None;
        }
    }
}

/// Gives a damaged list another name beside its place, and returns that.
fn put_aside(file: &Path) -> std::io::Result<String> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    for n in 1..1000 {
        let name = format!("{stem}-damaged-{n}.json");
        let to = file.with_file_name(&name);
        if !to.exists() {
            std::fs::rename(file, to)?;
            return Ok(name);
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// None for windows that a script drives, which must not change this computer.
pub fn file(unattended: bool) -> Option<PathBuf> {
    let folder = settings::computer_folder().ok()?;
    (!unattended).then(|| folder.join(FILE))
}

/// What a folder that the user has chosen is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Database,
    /// Nothing is in it, so that a new database can be made.
    Empty,
}

/// Why a folder cannot be used, for the user.
pub fn look_at(folder: &Path) -> Result<Place, String> {
    if is_on_another_computer(folder) {
        return Err(ELSEWHERE.into());
    }
    let entries = std::fs::read_dir(folder);
    let entries = entries.map_err(|e| format!("The folder cannot be read: {}.", e.kind()))?;
    if Library::is_in(folder) {
        return Ok(Place::Database);
    }
    if folder.ancestors().skip(1).any(Library::is_in) {
        return Err("This folder is a part of a database. Choose the folder above it.".into());
    }
    let mut others = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == "Database.sql" {
            let text = "This is a database of Horos or OsiriX. It is not opened directly: use \
                        File, Take over a Horos database.";
            return Err(text.into());
        }
        // The system writes such files on its own.
        let own = [".DS_Store", "desktop.ini", "Thumbs.db"];
        others += usize::from(!own.iter().any(|o| name == *o));
    }
    match others {
        0 => Ok(Place::Empty),
        _ => Err(
            "There is no database in this folder, but there are other files. For a new database, \
             choose an empty folder or make one."
                .into(),
        ),
    }
}

#[cfg(windows)]
fn is_on_another_computer(folder: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    /// As in `WinBase.h`.
    const REMOTE: u32 = 4;
    let Some(Component::Prefix(prefix)) = folder.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            let root = std::ffi::OsString::from(format!("{}:\\", letter as char));
            let root: Vec<u16> = root.encode_wide().chain([0]).collect();
            // SAFETY: a path that ends with a zero.
            unsafe { GetDriveTypeW(root.as_ptr()) == REMOTE }
        }
        _ => false,
    }
}

#[cfg(not(windows))]
fn is_on_another_computer(_: &Path) -> bool {
    false
}

const ELSEWHERE: &str = "This folder is on another computer. A database has to be on a disk of \
                         this one, or it can be damaged. To see studies of another computer, use \
                         Network, Shared Libraries.";

/// Why a database of the list cannot be opened, before anything there is touched. The list can
/// be older than what it names: a letter is another drive now, or the folder is gone. Then
/// nothing is made: a new and empty one would look as if all studies were gone.
pub fn refusal(folder: &Path) -> Option<String> {
    if is_on_another_computer(folder) {
        return Some(ELSEWHERE.into());
    }
    if Library::is_in(folder) {
        return None;
    }
    Some(match folder.exists() {
        true => "There is no database in its folder any more. Nothing was changed.".into(),
        false => "Its folder is not there. If it is on another drive, connect that and try \
                  again."
            .into(),
    })
}

/// Why it does not open, for the user.
fn explain(e: &Error) -> String {
    match e {
        Error::InUse => "Another copy of the viewer has this database open, or this one is still \
                         ending work for it. Close the other one, or try again in a moment."
            .into(),
        Error::NewerVersion { .. } => {
            "This database was made by a newer version of the viewer, and this version cannot \
             open it. Nothing was changed in it."
                .into()
        }
        Error::NoRoomForCopy { .. } | Error::NoCopy(_) => format!(
            "The database was not upgraded: {e}. Nothing was changed. Make room on its disk and \
             try again."
        ),
        e => format!("The database cannot be opened: {e}."),
    }
}

/// Opens it, so that nobody else can. `new` makes one in an empty folder, with the look of the
/// program as it is now.
fn take(folder: &Path, new: Option<Box<Settings>>) -> Result<Library, String> {
    match &new {
        None => refusal(folder).map_or(Ok(()), Err)?,
        Some(_) if look_at(folder)? != Place::Empty => {
            return Err("There is something in this folder now. Look at it again.".into());
        }
        Some(_) => {}
    }
    let library = Library::open_within(folder, WAIT).map_err(|e| explain(&e))?;
    if let Some(settings) = new {
        // Without them it begins with the usual ones.
        let _ = settings.for_new_library().save(library.root());
    }
    Ok(library)
}

/// The next database, held for the application.
pub struct Next {
    pub folder: PathBuf,
    pub library: Library,
}

enum Answer {
    Picked(Option<PathBuf>),
    Looked(PathBuf, Result<Place, String>),
    /// With the number of the question, as the user may have given up meanwhile.
    Taken(u64, PathBuf, Result<Library, String>),
}

enum Stage {
    List,
    /// For the dialog of the system.
    Picking,
    Opening(PathBuf),
    AskNew(PathBuf),
    /// All that ends when it is opened, and what is wrong with it.
    AskOpen(Next, Option<String>),
}

struct Page {
    stage: Stage,
    trouble: Option<String>,
    /// Being typed, for this folder.
    renaming: Option<(PathBuf, String)>,
}

/// What the user wants in the window.
enum Wish {
    Close,
    Add,
    Open(PathBuf),
    New(PathBuf),
    Rename(PathBuf),
    Named(PathBuf, String),
    Remove(PathBuf),
    Back,
    Go,
}

type FolderDialog = fn(&Tasks, Box<dyn FnOnce(Option<PathBuf>) + Send>) -> Result<(), String>;

/// What is the same for all databases.
pub struct Kept {
    file: Option<PathBuf>,
    list: List,
    usual: Option<PathBuf>,
    dialog: FolderDialog,
}

pub struct Databases {
    /// None: the list lasts until the end of the program.
    file: Option<PathBuf>,
    pub list: List,
    /// Of the library that is open.
    current: PathBuf,
    /// The one that the program makes at its first start. It is always in the list.
    usual: Option<PathBuf>,
    page: Option<Page>,
    mail: (Post<Answer>, Receiver<Answer>),
    ticket: u64,
    /// Asks for a folder. Another one in tests.
    pub dialog: FolderDialog,
}

impl Databases {
    pub fn new(tasks: &Tasks, current: PathBuf) -> Self {
        Self {
            file: None,
            list: List::default(),
            current: plain(&current),
            usual: None,
            page: None,
            mail: tasks.bus.mailbox(),
            ticket: 0,
            dialog: folder_dialog,
        }
    }

    /// With the folder where the program makes a database at its first start.
    pub fn use_file(&mut self, file: Option<PathBuf>, usual: Option<PathBuf>) {
        self.file = file;
        self.read();
        let usual = usual.map(|f| plain(&f));
        self.usual = usual.filter(|f| Library::is_in(f));
    }

    /// Another copy of the program may have changed the list. A damaged one is kept under
    /// another name, and the user is told where, as only a person can make sense of it.
    fn read(&mut self) {
        let Some(file) = &self.file else {
            return;
        };
        let text = match List::load(file) {
            Ok(list) => {
                self.list = list;
                return;
            }
            Err(Fault::Damaged) => match put_aside(file) {
                Ok(name) => {
                    let folder = file.parent().unwrap_or(file).display();
                    format!(
                        "The list of databases was damaged. A new one is begun, and the old one \
                         is kept as \"{name}\" in {folder}. No database was changed: add those \
                         that are missing again."
                    )
                }
                Err(_) => {
                    self.file = None;
                    "The list of databases is damaged. It is left as it is, so changes here last \
                     only until the program ends. No database was changed."
                        .into()
                }
            },
            Err(Fault::Unreadable) => {
                self.file = None;
                "The list of databases cannot be read. It is left as it is, so changes here last \
                 only until the program ends."
                    .into()
            }
        };
        self.show();
        self.set(Stage::List, Some(text));
    }

    /// For [`Databases::go_on`].
    pub fn keep(&mut self) -> Kept {
        Kept {
            file: self.file.take(),
            list: std::mem::take(&mut self.list),
            usual: self.usual.take(),
            dialog: self.dialog,
        }
    }

    /// The user went from `before` to the one that is open now. It is the first one the next
    /// time.
    pub fn go_on(&mut self, kept: Kept, before: &Path) {
        (self.file, self.list) = (kept.file, kept.list);
        (self.usual, self.dialog) = (kept.usual, kept.dialog);
        let (before, current) = (plain(before), self.current.clone());
        self.change(|list| {
            list.add(&before);
            list.add(&current);
            list.last = Some(current);
        });
    }

    /// Of the one that is open.
    pub fn name(&self) -> String {
        self.list.name(&self.current)
    }

    /// All but the one that is open: folders and names.
    pub fn others(&self) -> Vec<Known> {
        let mut all = self.with_usual();
        all.retain(|k| k.folder != self.current);
        all
    }

    /// The one in the usual place is always there, when it was ever used.
    fn with_usual(&self) -> Vec<Known> {
        let mut list = self.list.clone();
        if let Some(usual) = &self.usual {
            list.add(usual);
        }
        list.add(&self.current);
        list.known
    }

    /// Another program may have changed the list meanwhile.
    fn change(&mut self, work: impl FnOnce(&mut List)) {
        self.read();
        work(&mut self.list);
        if let Some(file) = &self.file
            && let Err(e) = self.list.save(file)
            && let Some(page) = &mut self.page
        {
            page.trouble = Some(format!("The list could not be saved: {}.", e.kind()));
        }
    }

    /// Writes the list as it is.
    pub fn save(&mut self) {
        let list = self.list.clone();
        self.change(|kept| *kept = list);
    }

    pub fn show(&mut self) {
        self.page.get_or_insert(Page {
            stage: Stage::List,
            trouble: None,
            renaming: None,
        });
    }

    pub fn is_shown(&self) -> bool {
        self.page.is_some()
    }

    /// Nothing is on its way.
    pub fn is_settled(&self) -> bool {
        let stage = self.page.as_ref().map(|p| &p.stage);
        !matches!(stage, Some(Stage::Opening(_) | Stage::Picking))
    }

    pub fn trouble(&self) -> Option<&str> {
        self.page.as_ref()?.trouble.as_deref()
    }

    /// A question of the window waits for the user.
    pub fn asks(&self) -> bool {
        let stage = self.page.as_ref().map(|p| &p.stage);
        matches!(stage, Some(Stage::AskOpen(..) | Stage::AskNew(_)))
    }

    pub fn begin_rename(&mut self, folder: PathBuf) {
        self.show();
        let name = self.list.name(&folder);
        if let Some(page) = &mut self.page {
            page.trouble = None;
            page.renaming = Some((folder, name));
        }
    }

    /// The folder in which a new database can be made, when that is the question.
    pub fn asks_new(&self) -> Option<PathBuf> {
        match &self.page.as_ref()?.stage {
            Stage::AskNew(folder) => Some(folder.clone()),
            _ => None,
        }
    }

    fn set(&mut self, stage: Stage, trouble: Option<String>) {
        if let Some(page) = &mut self.page {
            (page.stage, page.trouble) = (stage, trouble);
        }
    }

    /// Opens one of the list, and asks before the one that is open now ends.
    pub fn open(&mut self, folder: PathBuf, new: Option<Box<Settings>>, tasks: &Tasks) {
        self.show();
        self.ticket += 1;
        let (post, ticket) = (self.mail.0.clone(), self.ticket);
        self.set(Stage::Opening(folder.clone()), None);
        let started = tasks.detached("database-open", move |_| {
            let taken = take(&folder, new);
            post.send(Answer::Taken(ticket, folder, taken));
        });
        if let Err(e) = started {
            self.set(Stage::List, Some(e));
        }
    }

    /// Looks at a folder that is to be added.
    pub fn add(&mut self, folder: PathBuf, tasks: &Tasks) {
        self.show();
        let post = self.mail.0.clone();
        self.set(Stage::Picking, None);
        let started = tasks.detached("database-look", move |_| {
            let folder = plain(&folder);
            let place = look_at(&folder);
            post.send(Answer::Looked(folder, place));
        });
        if let Err(e) = started {
            self.set(Stage::List, Some(e));
        }
    }

    pub fn logic(&mut self, tasks: &Tasks) {
        while let Ok(answer) = self.mail.1.try_recv() {
            match answer {
                Answer::Picked(None) => self.set(Stage::List, None),
                Answer::Picked(Some(folder)) => self.add(folder, tasks),
                Answer::Looked(_, Err(why)) => self.set(Stage::List, Some(why)),
                Answer::Looked(folder, Ok(Place::Empty)) => self.set(Stage::AskNew(folder), None),
                Answer::Looked(folder, Ok(Place::Database)) => {
                    self.change(|list| list.add(&folder));
                    self.set(Stage::List, None);
                }
                Answer::Taken(ticket, folder, taken) => {
                    let wanted = ticket == self.ticket && self.page.is_some();
                    if !wanted {
                        // It is given back.
                        continue;
                    }
                    match taken {
                        Ok(library) => {
                            let loss = library.loss().map(|l| l.to_string());
                            let next = Next { folder, library };
                            self.set(Stage::AskOpen(next, loss), None);
                        }
                        Err(why) => {
                            let why =
                                format!("\"{}\" was not opened. {why}", self.list.name(&folder));
                            self.set(Stage::List, Some(why));
                        }
                    }
                }
            }
        }
    }

    /// As with the button "Open it". None when nothing waits for that.
    pub fn agree(&mut self) -> Option<Next> {
        match self.page.take()?.stage {
            Stage::AskOpen(next, _) => Some(next),
            _ => None,
        }
    }

    /// Draws the window. `ends` is what goes on in the open database. Returns the next one when
    /// the user has agreed.
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        ends: &[String],
        settings: &Settings,
        tasks: &Tasks,
    ) -> Option<Next> {
        self.page.as_ref()?;
        let all = self.with_usual();
        let current = self.current.clone();
        let usual = self.usual.clone();
        let page = self.page.as_mut()?;
        let screen = ctx.content_rect().size();
        let modal = Modal::new(Id::unique("databases"))
            .backdrop_color(Color32::from_black_alpha(130))
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .stroke(Stroke::new(1.0, theme::LINE))
                    .corner_radius(theme::RADIUS)
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.set_width(640_f32.min(screen.x - 56.0));
                ui.set_max_height(screen.y - 56.0);
                page.ui(ui, &all, &current, usual.as_deref(), ends)
            });
        let escape = modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let wish = modal.inner.or_else(|| {
            escape.then_some(match (&page.stage, &page.renaming) {
                (Stage::List, None) => Wish::Close,
                _ => Wish::Back,
            })
        })?;
        match wish {
            Wish::Close => {
                self.page = None;
                self.ticket += 1;
            }
            Wish::Back => {
                page.renaming = None;
                self.ticket += 1;
                self.set(Stage::List, None);
            }
            Wish::Add => {
                self.set(Stage::Picking, None);
                let post = self.mail.0.clone();
                let answer = Box::new(move |folder| post.send(Answer::Picked(folder)));
                if let Err(e) = (self.dialog)(tasks, answer) {
                    self.set(Stage::List, Some(e));
                }
            }
            Wish::Open(folder) => self.open(folder, None, tasks),
            Wish::New(folder) => self.open(folder, Some(Box::new(settings.clone())), tasks),
            Wish::Rename(folder) => self.begin_rename(folder),
            Wish::Named(folder, name) => {
                page.renaming = None;
                page.trouble = None;
                let name: String = name.trim().chars().take(LONGEST).collect();
                self.change(|list| {
                    list.add(&folder);
                    if let Some(at) = list.at(&folder) {
                        list.known[at].name = name;
                    }
                });
            }
            Wish::Remove(folder) => {
                page.trouble = None;
                self.change(|list| list.remove(&folder));
            }
            Wish::Go => return self.agree(),
        }
        ctx.request_repaint();
        None
    }
}

/// Of these widths, and as high as the other controls.
fn button(ui: &mut Ui, text: &str, on: bool) -> bool {
    let button = Button::new(text).min_size(vec2(84.0, theme::CONTROL));
    ui.add_enabled(on, button).clicked()
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(17.0));
    ui.add_space(6.0);
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(theme::DIM)).wrap());
}

impl Page {
    fn ui(
        &mut self,
        ui: &mut Ui,
        all: &[Known],
        current: &Path,
        usual: Option<&Path>,
        ends: &[String],
    ) -> Option<Wish> {
        let named = |folder: &Path| {
            let known = all.iter().find(|k| k.folder == folder);
            known.map_or_else(|| name_of(folder), Known::name)
        };
        let mut wish = None;
        match &self.stage {
            Stage::List | Stage::Picking => {
                title(ui, "Databases");
                hint(
                    ui,
                    "Each one is a folder with its own studies, albums, settings, network nodes and \
                     accounts. One of them is open at a time.",
                );
                ui.add_space(8.0);
                self.rows(ui, all, [Some(current), usual], &mut wish);
                if let Some(trouble) = &self.trouble {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(trouble).color(theme::ERROR)).wrap());
                }
                ui.add_space(12.0);
                let free = matches!(self.stage, Stage::List);
                ui.horizontal(|ui| {
                    if button(ui, "Add a database\u{2026}", free) {
                        wish = Some(Wish::Add);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Close", true) {
                            wish = Some(Wish::Close);
                        }
                    });
                });
            }
            Stage::Opening(folder) => {
                title(ui, "Databases");
                ui.label(format!("Opening \"{}\"", named(folder)));
                theme::progress(ui, 220.0, None);
                ui.add_space(12.0);
                if button(ui, "Cancel", true) {
                    wish = Some(Wish::Back);
                }
            }
            Stage::AskNew(folder) => {
                title(ui, "Make a new database here?");
                ui.add(egui::Label::new(folder.to_string_lossy()).wrap());
                ui.add_space(6.0);
                hint(
                    ui,
                    "The folder is empty. The new database has no studies, no network nodes and no \
                     accounts. It begins with the look and the keys that you have now.",
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if button(ui, "Cancel", true) {
                        wish = Some(Wish::Back);
                    }
                    if button(ui, "Make and open it", true) {
                        wish = Some(Wish::New(folder.clone()));
                    }
                });
            }
            Stage::AskOpen(next, loss) => {
                title(ui, &format!("Open \"{}\"?", named(&next.folder)));
                if let Some(loss) = loss {
                    let text = format!(
                        "{loss} When it is open, you can decide what to do about it. Until then \
                         nothing is changed."
                    );
                    ui.add(egui::Label::new(RichText::new(text).color(theme::WARN)).wrap());
                    ui.add_space(6.0);
                }
                let before = named(current);
                if ends.is_empty() {
                    ui.label(format!(
                        "Nothing goes on in \"{before}\" now. It is closed."
                    ));
                } else {
                    ui.label(format!(
                        "\"{before}\" is closed. This belongs to it and ends:"
                    ));
                    ui.add_space(4.0);
                    for line in ends {
                        ui.horizontal_top(|ui| {
                            ui.label("\u{2022}");
                            ui.add(egui::Label::new(line).wrap());
                        });
                    }
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if button(ui, "Cancel", true) {
                        wish = Some(Wish::Back);
                    }
                    if button(ui, "Open it", true) {
                        wish = Some(Wish::Go);
                    }
                });
            }
        }
        wish
    }

    /// `stay` are the one that is open and the usual one, which would come back at once.
    fn rows(
        &mut self,
        ui: &mut Ui,
        all: &[Known],
        stay: [Option<&Path>; 2],
        wish: &mut Option<Wish>,
    ) {
        let free = matches!(self.stage, Stage::List);
        let height = (ui.ctx().content_rect().height() - 300.0).max(90.0);
        ScrollArea::vertical()
            .id_salt("databases")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for known in all {
                    let is_open = stay[0] == Some(&known.folder);
                    let name = known.name();
                    Frame::new()
                        .fill(theme::WELL)
                        .corner_radius(theme::RADIUS)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if let Some((_, text)) =
                                self.renaming.as_mut().filter(|r| r.0 == known.folder)
                            {
                                ui.horizontal(|ui| {
                                    let field = TextEdit::singleline(text)
                                        .char_limit(LONGEST)
                                        .desired_width(260.0);
                                    let field = ui.add(field);
                                    let enter = field.lost_focus()
                                        && ui.input(|i| i.key_pressed(Key::Enter));
                                    if !field.has_focus() && !field.lost_focus() {
                                        field.request_focus();
                                    }
                                    if button(ui, "Use this name", true) || enter {
                                        let named = (known.folder.clone(), text.clone());
                                        *wish = Some(Wish::Named(named.0, named.1));
                                    }
                                    if button(ui, "Cancel", true) {
                                        *wish = Some(Wish::Back);
                                    }
                                });
                                return;
                            }
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(&name).strong()).truncate());
                                if is_open {
                                    theme::chip(ui, "Open now", theme::ACCENT);
                                }
                            });
                            let folder = known.folder.to_string_lossy();
                            let text = RichText::new(&*folder).color(theme::DIM).small();
                            let shown = ui.add(egui::Label::new(text).truncate());
                            shown.on_hover_text(folder);
                            ui.horizontal(|ui| {
                                let mut entry = |text: &str, on: bool, wanted: Wish| {
                                    let button = Button::new(text);
                                    let button = ui.add_enabled(free && on, button);
                                    button.widget_info(|| {
                                        let label = format!("{text}: {name}");
                                        let kind = egui::Role::Button;
                                        egui::WidgetInfo::labeled(kind, free && on, label)
                                    });
                                    if button.clicked() {
                                        *wish = Some(wanted);
                                    }
                                };
                                let folder = || known.folder.clone();
                                if !is_open {
                                    entry("Open", true, Wish::Open(folder()));
                                }
                                entry("Rename", true, Wish::Rename(folder()));
                                if !stay.contains(&Some(&known.folder)) {
                                    let text = "Remove from the list";
                                    entry(text, true, Wish::Remove(folder()));
                                }
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        hint(
            ui,
            "What is removed from the list stays on the disk with all its files, and can be added \
             again.",
        );
    }
}

fn folder_dialog(
    tasks: &Tasks,
    answer: Box<dyn FnOnce(Option<PathBuf>) + Send>,
) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Folder of the database")
        .pick_folder();
    tasks.detached("database-dialog", move |_| {
        let folder = pollster::block_on(dialog);
        answer(folder.map(|f| f.path().to_owned()));
    })
}

#[cfg(test)]
mod tests;
