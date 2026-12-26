//! One window for all settings: a list with a search, the way to the pages that some of them
//! have for themselves, and settings as a file.
//!
//! What is changed here is used at once. A file and the usual settings are different: they
//! change much at the same time, so the window first shows what will be different, the user
//! chooses, and everything can be taken back until the window is closed.

pub mod table;
#[cfg(test)]
mod tests;

use crate::browser::filter::removable;
use crate::browser::{COMMENT_FIELDS, Comments};
use crate::pacs::widgets::{button, hint, main_button, title};
use crate::settings::Settings;
use crate::settings::file::{self, Group, MOST, Read};
use crate::settings::write_whole;
use crate::tasks::{Post, Tasks};
use crate::theme;
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, DragValue, Frame, Id, Key, Label, Layout, Modal,
    Modifiers, RichText, ScrollArea, Stroke, TextEdit, Ui, vec2,
};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::mpsc::Receiver;
use table::{ENTRIES, Entry, Section, What};

static USUAL: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Settings with a place of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Keys,
    Plugins,
    Databases,
    Protocols,
    Nodes,
    /// Rules for sending on what arrives.
    Rules,
    FilmPrinters,
    Auto,
    Web,
    Control,
    Shared,
}

/// Asks where to save, or for the file to load.
pub type FileDialog =
    fn(&Tasks, save: bool, answer: Box<dyn FnOnce(Option<PathBuf>) + Send>) -> Result<(), String>;

fn file_dialog(
    tasks: &Tasks,
    save: bool,
    answer: Box<dyn FnOnce(Option<PathBuf>) + Send>,
) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let dialog = rfd::AsyncFileDialog::new().add_filter("Settings", &["json"]);
    if save {
        let dialog = dialog.set_title("Save the settings to a file");
        let file = dialog.set_file_name("Viewer settings.json").save_file();
        tasks.detached("settings-dialog", move |_| {
            answer(pollster::block_on(file).map(|f| f.path().to_owned()));
        })
    } else {
        let file = dialog.set_title("Load settings").pick_file();
        tasks.detached("settings-dialog", move |_| {
            answer(pollster::block_on(file).map(|f| f.path().to_owned()));
        })
    }
}

enum Answer {
    /// Whether to save, and where.
    Picked(bool, Option<PathBuf>),
    Saved(Result<String, String>),
    Read(Result<Box<(Read, String)>, String>),
}

/// Something that changes much at the same time.
struct Change {
    /// As if everything were taken.
    settings: Settings,
    groups: Vec<Choice>,
}

/// What the user can take or leave, and what is different then.
struct Choice {
    group: Group,
    on: bool,
    changes: Vec<String>,
}

enum Stage {
    List,
    /// For a dialog of the system, or for the disk.
    Waiting,
    /// With the name of the file and what of it cannot be read.
    AskLoad(Box<Change>, String, Vec<&'static str>),
    AskReset(Box<Change>),
}

struct Shown {
    stage: Stage,
    section: Section,
    search: String,
    /// What was done or went wrong.
    note: Option<Result<String, String>>,
    /// The settings before the last large change.
    before: Option<Box<Settings>>,
    begins: bool,
}

pub struct Preferences {
    shown: Option<Shown>,
    mail: (Post<Answer>, Receiver<Answer>),
    /// Something is changed that is not on the disk yet.
    unsaved: bool,
    /// Another one in tests.
    pub dialog: FileDialog,
}

/// What the program has to do then.
#[derive(Debug, PartialEq)]
pub enum Wish {
    /// Uses them from now on.
    Use(Box<Settings>),
    /// They are used, and can go to the disk.
    Save,
    Go(Page),
}

enum Click {
    Close,
    Back,
    Pick(bool),
    Reset,
    Undo,
    Agree,
    Go(Page),
}

fn name(group: Group) -> &'static str {
    match group {
        Group::Listed => "Settings of this window",
        Group::Computer => "Limits for the memory of this computer",
        Group::Look => "Toolbars, columns and sizes",
        Group::Keys => "Keyboard shortcuts",
        Group::Own => "Own colour tables, presets, filters, texts and hanging protocols",
    }
}

impl Change {
    fn new(now: &Settings, settings: Settings, on: impl Fn(Group) -> bool) -> Self {
        let all = [
            Group::Listed,
            Group::Computer,
            Group::Look,
            Group::Keys,
            Group::Own,
        ];
        let groups = all.into_iter().filter_map(|group| {
            let changes = file::changes(now, &settings, group);
            (!changes.is_empty()).then(|| Choice {
                group,
                on: on(group),
                changes,
            })
        });
        Self {
            groups: groups.collect(),
            settings,
        }
    }

    fn some(&self) -> bool {
        self.groups.iter().any(|g| g.on)
    }
}

fn load(path: &Path, current: &Settings) -> Result<Box<(Read, String)>, String> {
    let cannot = |e: std::io::Error| format!("The file cannot be read: {}.", e.kind());
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(cannot)?;
    // One more, so that the reader sees that there is too much.
    file.take(MOST + 1)
        .read_to_end(&mut bytes)
        .map_err(cannot)?;
    Ok(Box::new((file::read(&bytes, current)?, name_of(path))))
}

fn save(path: &Path, settings: &Settings) -> Result<String, String> {
    let bytes = file::write(settings).map_err(|e| format!("The settings were not saved: {e}."))?;
    let failed = |e: std::io::Error| format!("The settings were not saved: {}.", e.kind());
    write_whole(path, &bytes).map_err(failed)?;
    Ok(format!(
        "Saved as \"{}\". Nodes, printers, accounts, passwords and folders are not in the file.",
        name_of(path)
    ))
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Preferences {
    pub fn new(tasks: &Tasks) -> Self {
        Self {
            shown: None,
            mail: tasks.bus.mailbox(),
            unsaved: false,
            dialog: file_dialog,
        }
    }

    pub fn show(&mut self) {
        self.shown.get_or_insert(Shown {
            stage: Stage::List,
            section: Section::Program,
            search: String::new(),
            note: None,
            before: None,
            begins: true,
        });
    }

    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    fn set(&mut self, stage: Stage, note: Option<Result<String, String>>) {
        if let Some(shown) = &mut self.shown {
            (shown.stage, shown.note) = (stage, note);
        }
    }

    /// As with the search at the top. For the tests and `--flow`, like the rest here.
    pub fn search(&mut self, text: &str) {
        self.show();
        if let Some(shown) = &mut self.shown {
            text.clone_into(&mut shown.search);
        }
    }

    pub fn turn_to(&mut self, section: Section) {
        self.show();
        if let Some(shown) = &mut self.shown {
            shown.search.clear();
            shown.section = section;
        }
    }

    pub fn close(&mut self) {
        self.shown = None;
    }

    /// What was done, or why not, when nothing is on its way.
    pub fn note(&self) -> Option<&Result<String, String>> {
        self.shown.as_ref()?.note.as_ref()
    }

    /// A question waits for the user.
    pub fn asks(&self) -> bool {
        let stage = self.shown.as_ref().map(|s| &s.stage);
        matches!(stage, Some(Stage::AskLoad(..) | Stage::AskReset(_)))
    }

    pub fn save_to(&mut self, path: PathBuf, settings: &Settings, tasks: &Tasks) {
        self.set(Stage::Waiting, None);
        let (post, settings) = (self.mail.0.clone(), settings.clone());
        let started = tasks.detached("settings-save", move |_| {
            post.send(Answer::Saved(save(&path, &settings)));
        });
        if let Err(e) = started {
            self.set(Stage::List, Some(Err(e)));
        }
    }

    pub fn load_from(&mut self, path: PathBuf, settings: &Settings, tasks: &Tasks) {
        self.set(Stage::Waiting, None);
        let (post, settings) = (self.mail.0.clone(), settings.clone());
        let started = tasks.detached("settings-load", move |_| {
            post.send(Answer::Read(load(&path, &settings)));
        });
        if let Err(e) = started {
            self.set(Stage::List, Some(Err(e)));
        }
    }

    pub fn ask_reset(&mut self, settings: &Settings) {
        let change = Change::new(settings, USUAL.clone(), |g| g == Group::Listed);
        if change.groups.is_empty() {
            let text = "Everything is as usual already.";
            self.set(Stage::List, Some(Ok(text.into())));
        } else {
            self.set(Stage::AskReset(Box::new(change)), None);
        }
    }

    fn read(&mut self, read: Read, name: String, settings: &Settings) {
        // What the user has made is lost when it is replaced, so that needs a decision.
        let own = &settings.viewer;
        let nothing_own = own.own == USUAL.viewer.own
            && own.filters.is_empty()
            && own.protocols == USUAL.viewer.protocols
            && settings.volume3d.presets.is_empty();
        let change = Change::new(settings, read.settings, |g| g != Group::Own || nothing_own);
        if change.groups.is_empty() {
            let text = match read.damaged.as_slice() {
                [] => format!("\"{name}\" has the same settings as now."),
                some => format!(
                    "\"{name}\" has nothing new that can be read. Damaged: {}.",
                    some.join(", ")
                ),
            };
            self.set(Stage::List, Some(Ok(text)));
        } else {
            let ask = Stage::AskLoad(Box::new(change), name, read.damaged);
            self.set(ask, None);
        }
    }

    pub fn logic(&mut self, settings: &Settings, tasks: &Tasks) {
        while let Ok(answer) = self.mail.1.try_recv() {
            // The window was closed meanwhile, or closed and opened again.
            let waits = self
                .shown
                .as_ref()
                .map(|s| matches!(s.stage, Stage::Waiting));
            if waits != Some(true) {
                continue;
            }
            match answer {
                Answer::Picked(_, None) => self.set(Stage::List, None),
                Answer::Picked(true, Some(path)) => self.save_to(path, settings, tasks),
                Answer::Picked(false, Some(path)) => self.load_from(path, settings, tasks),
                Answer::Saved(done) => self.set(Stage::List, Some(done)),
                Answer::Read(Err(why)) => {
                    let text = format!("{why} Nothing was changed.");
                    self.set(Stage::List, Some(Err(text)));
                }
                Answer::Read(Ok(read)) => {
                    let (read, name) = *read;
                    self.read(read, name, settings);
                }
            }
        }
    }

    /// As with the button that does what is asked.
    pub fn agree(&mut self, settings: &Settings) -> Option<Wish> {
        let shown = self.shown.as_mut()?;
        let (change, done) = match std::mem::replace(&mut shown.stage, Stage::List) {
            Stage::AskLoad(change, name, _) => (change, format!("Loaded from \"{name}\".")),
            Stage::AskReset(change) => (change, "These settings are as usual again.".into()),
            other => {
                shown.stage = other;
                return None;
            }
        };
        let groups: Vec<Group> = change
            .groups
            .iter()
            .filter(|g| g.on)
            .map(|g| g.group)
            .collect();
        shown.before = Some(Box::new(settings.clone()));
        shown.note = Some(Ok(done));
        let new = file::combine(settings, &change.settings, &groups);
        self.unsaved = true;
        Some(Wish::Use(Box::new(new)))
    }

    /// Draws the window.
    pub fn ui(&mut self, ctx: &egui::Context, settings: &Settings, tasks: &Tasks) -> Option<Wish> {
        // Not for each point that the mouse moves.
        let still = !ctx.input(|i| i.pointer.any_down());
        if self.unsaved && still {
            self.unsaved = false;
            return Some(Wish::Save);
        }
        let shown = self.shown.as_mut()?;
        let screen = ctx.content_rect().size();
        let mut new = settings.clone();
        let modal = Modal::new(Id::unique("settings"))
            .backdrop_color(Color32::from_black_alpha(130))
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .stroke(Stroke::new(1.0, theme::LINE))
                    .corner_radius(theme::RADIUS)
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.set_width(820_f32.min(screen.x - 56.0));
                let height = 640_f32.min(screen.y - 72.0);
                ui.set_max_height(height);
                shown.ui(ui, &mut new, height)
            });
        let escape = modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let click = modal.inner.or_else(|| {
            escape.then_some(match shown.stage {
                Stage::List if shown.search.is_empty() => Click::Close,
                _ => Click::Back,
            })
        });
        let Some(click) = click else {
            if new == *settings {
                return None;
            }
            self.unsaved = true;
            return Some(Wish::Use(Box::new(new)));
        };
        ctx.request_repaint();
        match click {
            Click::Close => self.shown = None,
            Click::Back => {
                if matches!(shown.stage, Stage::List) {
                    shown.search.clear();
                }
                shown.stage = Stage::List;
            }
            Click::Pick(to_save) => {
                self.set(Stage::Waiting, None);
                let post = self.mail.0.clone();
                let answer = Box::new(move |path| post.send(Answer::Picked(to_save, path)));
                if let Err(e) = (self.dialog)(tasks, to_save, answer) {
                    self.set(Stage::List, Some(Err(e)));
                }
            }
            Click::Reset => self.ask_reset(settings),
            Click::Undo => {
                let before = shown.before.take()?;
                shown.note = Some(Ok("The settings are as they were.".into()));
                let all = [
                    Group::Listed,
                    Group::Computer,
                    Group::Look,
                    Group::Keys,
                    Group::Own,
                ];
                self.unsaved = true;
                let back = file::combine(settings, &before, &all);
                return Some(Wish::Use(Box::new(back)));
            }
            Click::Agree => return self.agree(settings),
            Click::Go(page) => {
                self.shown = None;
                return Some(Wish::Go(page));
            }
        }
        None
    }
}

/// For the controls at the right.
const CONTROLS: f32 = 268.0;
const SECTIONS: f32 = 190.0;
const FIELD: f32 = 118.0;

impl Shown {
    fn ui(&mut self, ui: &mut Ui, settings: &mut Settings, height: f32) -> Option<Click> {
        match &mut self.stage {
            Stage::List | Stage::Waiting => self.list(ui, settings, height),
            Stage::AskLoad(change, name, damaged) => {
                title(ui, &format!("Load the settings of \"{name}\"?"));
                hint(
                    ui,
                    "Nothing is changed yet. Nodes, printers, the listener, the web server, \
                     sharing, routing and accounts stay as they are.",
                );
                if !damaged.is_empty() {
                    let text = format!(
                        "Something in the file cannot be read and stays as it is now, in: {}.",
                        damaged.join(", ")
                    );
                    ui.add(Label::new(RichText::new(text).color(theme::WARN)).wrap());
                }
                change.ui(ui, height, "Load")
            }
            Stage::AskReset(change) => {
                title(ui, "Use the usual settings again?");
                hint(
                    ui,
                    "Studies, albums, nodes, printers, accounts and links are not touched.",
                );
                change.ui(ui, height, "Reset")
            }
        }
    }

    fn list(&mut self, ui: &mut Ui, settings: &mut Settings, height: f32) -> Option<Click> {
        let mut click = None;
        let free = matches!(self.stage, Stage::List);
        ui.horizontal(|ui| {
            title(ui, "Settings");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let field = TextEdit::singleline(&mut self.search)
                    .id_salt("settings-search")
                    .hint_text(RichText::new("Search all settings").color(theme::DIM))
                    .desired_width(CONTROLS)
                    .align(Align2::LEFT_CENTER)
                    .min_size(vec2(0.0, theme::CONTROL));
                let field = ui.add(field);
                if std::mem::take(&mut self.begins) {
                    field.request_focus();
                }
            });
        });
        ui.add_space(8.0);
        let rows = (height - 150.0).max(80.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui(vec2(SECTIONS, rows), |ui| {
                ui.vertical(|ui| {
                    ui.set_width(SECTIONS);
                    let searches = !self.search.trim().is_empty();
                    for section in Section::ALL {
                        let on = !searches && section == self.section;
                        let button = egui::Button::selectable(on, section.name())
                            .min_size(vec2(SECTIONS, theme::CONTROL))
                            .right_text("");
                        if ui.add(button).clicked() {
                            self.section = section;
                            self.search.clear();
                        }
                    }
                });
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                let search = self.search.trim();
                let place = (search.is_empty()).then_some(self.section);
                ScrollArea::vertical()
                    .id_salt(("settings-rows", place.map(Section::name)))
                    .min_scrolled_height(rows)
                    .max_height(rows)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(page) = entries(ui, settings, place, search) {
                            click = Some(Click::Go(page));
                        }
                    });
            });
        });
        ui.add_space(6.0);
        ui.allocate_ui(vec2(ui.available_width(), 34.0), |ui| {
            ui.set_min_height(34.0);
            match &self.note {
                Some(Ok(text)) => hint(ui, text),
                Some(Err(text)) => {
                    let text = RichText::new(text).size(theme::SMALL).color(theme::ERROR);
                    ui.add(Label::new(text).wrap());
                }
                None => {}
            }
        });
        ui.horizontal(|ui| {
            for (text, wish) in [
                ("Save to a file\u{2026}", Click::Pick(true)),
                ("Load\u{2026}", Click::Pick(false)),
                ("Reset\u{2026}", Click::Reset),
            ] {
                if button(ui, text, free).clicked() {
                    click = Some(wish);
                }
            }
            if self.before.is_some() && button(ui, "Undo", free).clicked() {
                click = Some(Click::Undo);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if main_button(ui, "Close", true).clicked() {
                    click = Some(Click::Close);
                }
            });
        });
        click
    }
}

/// Those of a section, or of all that are found, with the names of the sections.
fn entries(
    ui: &mut Ui,
    settings: &mut Settings,
    place: Option<Section>,
    search: &str,
) -> Option<Page> {
    let mut page = None;
    let mut last = None;
    // The bar for scrolling is above the content otherwise.
    let width = ui.available_width() - 14.0;
    for entry in ENTRIES {
        let wanted = match place {
            Some(section) => entry.section == section,
            None => entry.is_found(search),
        };
        if !wanted {
            continue;
        }
        if place.is_none() && last != Some(entry.section) {
            if last.is_some() {
                ui.add_space(8.0);
            }
            title(ui, entry.section.name());
            last = Some(entry.section);
        }
        if row(ui, entry, settings, width)
            && let What::Page(to) = entry.what
        {
            page = Some(to);
        }
    }
    if place.is_none() && last.is_none() {
        hint(ui, "There is no setting with these words.");
    }
    page
}

/// True when the button of a page was clicked.
fn row(ui: &mut Ui, entry: &Entry, settings: &mut Settings, width: f32) -> bool {
    let mut go = false;
    ui.horizontal_top(|ui| {
        ui.set_min_height(30.0);
        let left = (width - CONTROLS).max(120.0);
        let label = ui
            .allocate_ui_with_layout(vec2(left, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(left);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add_space(4.0);
                let label = ui.add(Label::new(entry.name).wrap());
                if !entry.hint.is_empty() {
                    hint(ui, entry.hint);
                }
                ui.add_space(3.0);
                label
            })
            .inner;
        ui.add_space(8.0);
        let changed = !entry.is_usual(settings, &USUAL);
        let control = match &entry.what {
            What::Switch(field) => ui.checkbox(field(settings), ""),
            What::Number(n) => {
                let mut value = (n.get)(settings);
                let whole = n.step >= 1.0 || n.unit.is_empty() && n.range[1] == 12.0;
                let drag = DragValue::new(&mut value)
                    .range(n.range[0]..=n.range[1])
                    .speed(n.step)
                    .max_decimals(if whole { 0 } else { 2 })
                    .suffix(n.unit)
                    .update_while_editing(false);
                let field = ui.add_sized([FIELD, theme::CONTROL], drag);
                if field.changed() {
                    (n.set)(settings, value);
                }
                field
            }
            What::Maybe(m) => {
                let mut value = (m.get)(settings);
                let mut on = value.is_some();
                let check = ui.checkbox(&mut on, "");
                if check.changed() {
                    value = on.then_some(m.first);
                    (m.set)(settings, value);
                }
                if let Some(mut number) = value {
                    let drag = DragValue::new(&mut number)
                        .range(m.range[0]..=m.range[1])
                        .suffix(m.unit)
                        .update_while_editing(false);
                    let field = ui.add_sized([FIELD, theme::CONTROL], drag);
                    if field.labelled_by(label.id).changed() {
                        (m.set)(settings, Some(number));
                    }
                } else {
                    let none = Label::new(RichText::new(m.none).color(theme::DIM));
                    ui.add_sized([0.0, theme::CONTROL], none);
                }
                check
            }
            What::Choice(c) => {
                let mut at = (c.get)(settings);
                let combo = ComboBox::from_id_salt(entry.name)
                    .selected_text(c.names[at])
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for (i, name) in c.names.iter().enumerate() {
                            ui.selectable_value(&mut at, i, *name);
                        }
                    });
                if at != (c.get)(settings) {
                    (c.set)(settings, at);
                }
                combo.response
            }
            What::Color(field) => ui.color_edit_button_rgb(field(settings)),
            What::Fields(field) => fields_ui(ui, field(settings)),
            What::Set(all) => {
                let set = button(ui, all.button, !(all.is_so)(settings));
                if set.clicked() {
                    (all.set)(settings);
                }
                set
            }
            What::Page(_) => {
                let open = button(ui, "Open\u{2026}", true);
                go = open.clicked();
                open
            }
        };
        control.labelled_by(label.id);
        if changed {
            let left = (width - ui.min_rect().width() - 34.0).max(0.0);
            ui.add_space(left);
            let usual = format!("As usual: {}", entry.value(&USUAL));
            if theme::tool(ui, crate::viewer::icons::Icon::Reset, false, &usual).clicked() {
                entry.reset(settings, &USUAL);
            }
        }
    });
    go
}

/// Up to four fields, each with a button that takes it away, and below them a list of others.
fn fields_ui(ui: &mut Ui, fields: &mut Vec<String>) -> egui::Response {
    ui.vertical(|ui| {
        ui.set_width(CONTROLS - 60.0);
        let mut gone = None;
        for (i, field) in fields.iter().enumerate() {
            if removable(ui, &Comments::name(field)) {
                gone = Some(i);
            }
        }
        if let Some(i) = gone {
            fields.remove(i);
        }
        if fields.len() >= Comments::MOST {
            return ui.label(RichText::new("No more than four").color(theme::DIM));
        }
        let mut add = None;
        let combo = ComboBox::from_id_salt("comment-fields")
            .selected_text("Add a field\u{2026}")
            .width(200.0)
            .show_ui(ui, |ui| {
                for (field, name) in COMMENT_FIELDS {
                    let there = fields.iter().any(|f| f == field);
                    if !there && ui.selectable_label(false, name).clicked() {
                        add = Some(field.to_owned());
                    }
                }
            });
        let id = ui.scope_id().with("other field");
        let mut typed: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let other = egui::TextEdit::singleline(&mut typed)
            .hint_text("Another one, as 0018,0015")
            .desired_width(192.0)
            .align(egui::Align2::LEFT_CENTER)
            .min_size(vec2(0.0, theme::CONTROL));
        let other = ui.add(other);
        let enter = other.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if let Some(field) = Comments::field(&typed).filter(|_| enter) {
            add = Some(field);
            typed.clear();
        }
        ui.data_mut(|d| d.insert_temp(id, typed));
        fields.extend(add.filter(|f| !fields.contains(f)));
        combo.response
    })
    .inner
}

impl Change {
    fn ui(&mut self, ui: &mut Ui, height: f32, yes: &str) -> Option<Click> {
        ui.add_space(8.0);
        ScrollArea::vertical()
            .id_salt("settings-changes")
            .max_height((height - 170.0).max(80.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for choice in &mut self.groups {
                    ui.checkbox(&mut choice.on, name(choice.group));
                    ui.indent(name(choice.group), |ui| {
                        if choice.group == Group::Own {
                            hint(ui, "These replace the ones that are there now.");
                        }
                        for line in &choice.changes {
                            let color = if choice.on { theme::TEXT } else { theme::DIM };
                            ui.add(Label::new(RichText::new(line).color(color)).wrap());
                        }
                    });
                    ui.add_space(6.0);
                }
            });
        ui.add_space(12.0);
        let mut click = None;
        ui.horizontal(|ui| {
            if main_button(ui, yes, self.some()).clicked() {
                click = Some(Click::Agree);
            }
            if button(ui, "Cancel", true).clicked() {
                click = Some(Click::Back);
            }
        });
        click
    }
}
