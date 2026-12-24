//! One window with the elements of a file.

use super::work::{self, Files, Read};
use super::{Answer, Icon};
use crate::feature::{FeatureContext, FeatureTab, Kind, Request};
use crate::pacs::widgets::{self, Column};
use crate::tasks::Post;
use crate::theme;
use crate::toolbar::{self as bar, Entry, Item, Place};
use crate::viewer::ViewId;
use eframe::egui::{
    self, Color32, Event, Id, Key, Label, Modifiers, Response, ScrollArea, Sense, Shape, Stroke,
    TextEdit, Ui, vec2,
};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viewer_library::{ImageId, SeriesId, StudyId};

/// Bytes of the value that is shown below the list. More is of use only in a file.
const WHOLE: u64 = 16 << 10;
/// Reading goes on when another image is wanted, unless it takes this long. Otherwise a fast
/// series of images would never show anything.
const PATIENCE: Duration = Duration::from_millis(700);
/// A press of a page key goes so many lines.
const PAGE: isize = 20;

pub enum Step {
    Files(u64, Result<Files, String>),
    Read(ImageId, Result<Read, String>),
    Found(u64, Vec<u32>),
    Value(ImageId, u32, Result<(String, bool), String>),
    Picked(Option<PathBuf>),
    Saved(Result<(), String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tool {
    Export,
    Expand,
    Collapse,
    Step,
    Search,
    Window,
}

const fn item(what: Tool, key: &'static str, name: &'static str, rank: u8) -> Entry<Tool> {
    Entry::Item(Item {
        what,
        key,
        name,
        place: match what {
            Tool::Window => Place::Always,
            _ => Place::Usual,
        },
        rank,
        active: false,
    })
}

const ENTRIES: [Entry<Tool>; 7] = [
    item(Tool::Export, "export-text", "Export Text", 3),
    item(Tool::Expand, "expand-all", "Expand All", 2),
    item(Tool::Collapse, "collapse-all", "Collapse All", 1),
    item(Tool::Step, "image", "Image", 4),
    Entry::Space,
    item(Tool::Search, "search", "Search", 5),
    item(Tool::Window, "window-buttons", "", 9),
];

const COLUMNS: [Column; 5] = [
    Column::new("Field Name", 230.0, 1.0),
    Column::new("Tag", 86.0, 0.0),
    Column::new("VR", 40.0, 0.0),
    Column::number("Bytes", 76.0),
    Column::new("Content", 220.0, 2.0),
];

/// Work on another thread that can be told to stop.
struct Running {
    image: ImageId,
    stop: Arc<AtomicBool>,
    since: Instant,
}

/// The value of one line, more of it than in the list.
struct Whole {
    row: u32,
    /// None until it is read.
    text: Option<Result<(String, bool), String>>,
}

pub struct MetaDataPage {
    tab: u32,
    pub study: StudyId,
    pub series: Option<SeriesId>,
    /// The one that is wanted. None for the first of the series.
    pub image: Option<ImageId>,
    /// The viewer that it was opened from, and whether it still shows what that has.
    pub view: Option<ViewId>,
    pub follows: bool,
    post: Post<Answer>,
    files: Option<Result<Files, String>>,
    asked: u64,
    /// The question about the files whose answer is on its way.
    waiting: Option<u64>,
    reading: Option<Running>,
    /// What is in the list.
    pub read: Option<(ImageId, Result<Arc<Read>, String>)>,
    /// Sequences that are open, by their keys, also for the next file.
    open: HashSet<u64>,
    /// Also those that only the next file has.
    all_open: bool,
    words: String,
    searching: Option<(u64, Arc<AtomicBool>)>,
    searches: u64,
    /// Lines with the words, in their order.
    pub found: Option<Vec<u32>>,
    /// The lines that are to be seen.
    pub rows: Vec<u32>,
    selected: BTreeSet<u32>,
    /// Where a selection of several begins, and the line that has the keyboard.
    anchor: u32,
    pub focus: Option<u32>,
    scroll: bool,
    whole: Option<Whole>,
    pub wants_file: bool,
    pub picking: bool,
    saving: bool,
    pub said: Option<Result<String, String>>,
    ended: Arc<AtomicBool>,
}

impl Drop for MetaDataPage {
    fn drop(&mut self) {
        self.stop();
    }
}

impl MetaDataPage {
    pub fn new(
        tab: u32,
        study: StudyId,
        series: Option<SeriesId>,
        image: Option<ImageId>,
        view: Option<ViewId>,
        post: Post<Answer>,
    ) -> Self {
        Self {
            tab,
            study,
            series,
            image,
            view,
            follows: view.is_some(),
            post,
            files: None,
            asked: 0,
            waiting: None,
            reading: None,
            read: None,
            open: HashSet::new(),
            all_open: false,
            words: String::new(),
            searching: None,
            searches: 0,
            found: None,
            rows: Vec::new(),
            selected: BTreeSet::new(),
            anchor: 0,
            focus: None,
            scroll: false,
            whole: None,
            wants_file: false,
            picking: false,
            saving: false,
            said: None,
            ended: Arc::default(),
        }
    }

    /// What is damaged in the file.
    pub fn faults(&self) -> usize {
        self.list().map_or(0, |l| l.all.faults.len())
    }

    /// The first line that is to be seen with this name.
    pub fn line_of(&self, name: &str) -> Option<u32> {
        let rows = &self.list()?.all.rows;
        let is_it = |r: &&u32| rows[**r as usize].name() == name;
        self.rows.iter().find(is_it).copied()
    }

    pub fn stop(&self) {
        self.ended.store(true, Ordering::Relaxed);
        for stop in [
            self.reading.as_ref().map(|r| &r.stop),
            self.searching.as_ref().map(|s| &s.1),
        ]
        .into_iter()
        .flatten()
        {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn settled(&self) -> bool {
        let list = match &self.files {
            None => false,
            Some(Err(_)) => true,
            Some(Ok(_)) => self.read.as_ref().map(|r| r.0) == self.image,
        };
        let value = self.whole.as_ref().is_none_or(|w| w.text.is_some());
        list && value && self.reading.is_none() && self.searching.is_none() && !self.saving
    }

    /// Without values.
    pub fn state(&self) -> String {
        format!(
            "files {}, reading {}, {} lines",
            self.files.is_some(),
            self.reading.is_some(),
            self.rows.len()
        )
    }

    // Which file

    pub fn go_to(&mut self, series: SeriesId, image: ImageId) {
        if self.series != Some(series) {
            self.series = Some(series);
            (self.files, self.waiting) = (None, None);
        }
        self.image = Some(image);
    }

    /// The place of the image in its series, from 0, and their number.
    pub fn place(&self) -> Option<(usize, usize)> {
        let files = &self.files.as_ref()?.as_ref().ok()?.all;
        let at = files.iter().position(|f| Some(f.image) == self.image)?;
        Some((at, files.len()))
    }

    pub fn step(&mut self, next: bool) {
        let Some((at, count)) = self.place() else {
            return;
        };
        let to = if next {
            (at + 1).min(count - 1)
        } else {
            at.saturating_sub(1)
        };
        if let Some(Ok(files)) = &self.files
            && to != at
        {
            self.image = Some(files.all[to].image);
            // The viewer stays where it is.
            self.follows = false;
        }
    }

    fn work(
        &mut self,
        cx: &FeatureContext,
        name: &str,
        job: impl FnOnce() -> Option<Step> + Send + 'static,
    ) {
        let (tab, post) = (self.tab, self.post.clone());
        let work = move |_: &_| {
            if let Some(step) = job() {
                post.send(Answer(tab, step));
            }
        };
        if let Err(e) = cx.services.tasks.detached(name, work) {
            self.said = Some(Err(e));
        }
    }

    pub fn logic(&mut self, cx: &FeatureContext) {
        if self.files.is_none() && self.waiting.is_none() {
            self.asked += 1;
            self.waiting = Some(self.asked);
            let (number, study, series) = (self.asked, self.study, self.series);
            let library = cx.services.library.clone();
            self.work(cx, "meta-data-files", move || {
                Some(Step::Files(number, work::files(&library, study, series)))
            });
        }
        let Some(image) = self.image else {
            return;
        };
        if let Some(running) = &self.reading {
            if running.image != image && running.since.elapsed() > PATIENCE {
                running.stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        let known = self.read.as_ref().is_some_and(|r| r.0 == image);
        let Some(Ok(files)) = &self.files else {
            return;
        };
        if known {
            return;
        }
        let Some(file) = files.all.iter().find(|f| f.image == image) else {
            // It came after the list was made, or it is gone.
            let gone = "This image is not in the library any more.";
            self.take(image, Err(gone.into()));
            return;
        };
        let (path, stop) = (file.path.clone(), Arc::new(AtomicBool::new(false)));
        self.reading = Some(Running {
            image,
            stop: Arc::clone(&stop),
            since: Instant::now(),
        });
        self.work(cx, "meta-data", move || {
            let read = work::read(&path, &|| stop.load(Ordering::Relaxed));
            Some(Step::Read(image, read))
        });
    }

    pub fn receive(&mut self, step: Step, cx: &FeatureContext) {
        match step {
            Step::Files(number, files) => {
                if self.waiting.take_if(|w| *w == number).is_none() {
                    // The series is another one now.
                    return;
                }
                if let Ok(files) = &files {
                    self.series = Some(files.series);
                    self.image = self.image.or(files.all.first().map(|f| f.image));
                }
                self.files = Some(files);
            }
            Step::Read(image, read) => {
                let stopped = self.reading.take();
                let stopped = stopped.is_some_and(|r| r.stop.load(Ordering::Relaxed));
                if read.is_ok() || self.image == Some(image) && !stopped {
                    self.take(image, read.map(Arc::new));
                    self.search(cx);
                }
            }
            Step::Found(number, found) => {
                if self.searching.take_if(|s| s.0 == number).is_some() {
                    self.found = Some(found);
                    self.arrange();
                }
            }
            Step::Value(image, row, value) => {
                if self.read.as_ref().is_some_and(|r| r.0 == image)
                    && let Some(whole) = self.whole.as_mut().filter(|w| w.row == row)
                {
                    whole.text = Some(value);
                }
            }
            Step::Picked(path) => {
                self.picking = false;
                if let Some(path) = path {
                    self.save(path, cx);
                }
            }
            Step::Saved(result) => {
                self.saving = false;
                self.said = Some(result.map(|()| "The meta-data are saved.".into()));
            }
        }
    }

    pub fn save(&mut self, path: PathBuf, cx: &FeatureContext) {
        let path = match path.extension() {
            Some(_) => path,
            None => {
                let path = path.with_extension("txt");
                // The dialog has asked about the other name only.
                if path.exists() {
                    self.said = Some(Err("There is a file with this name already.".into()));
                    return;
                }
                path
            }
        };
        let Some((_, Ok(read))) = &self.read else {
            return;
        };
        let (read, ended) = (Arc::clone(read), Arc::clone(&self.ended));
        let library = cx.services.library.root().to_owned();
        (self.saving, self.said) = (true, None);
        self.work(cx, "meta-data-save", move || {
            let stop = || ended.load(Ordering::Relaxed);
            Some(Step::Saved(work::save(&read, &path, &library, &stop)))
        });
    }

    // What is in the list

    fn list(&self) -> Option<&Arc<Read>> {
        self.read.as_ref()?.1.as_ref().ok()
    }

    /// Another file. The line in use is the same in it, if it has one.
    fn take(&mut self, image: ImageId, read: Result<Arc<Read>, String>) {
        let key = self
            .focus
            .zip(self.list())
            .and_then(|(f, l)| l.keys.get(f as usize).copied());
        self.selected.clear();
        (self.focus, self.whole, self.found) = (None, None, None);
        if let (Some(key), Ok(read)) = (key, &read)
            && let Some(row) = read.keys.iter().position(|k| *k == key)
        {
            self.focus = Some(row as u32);
            self.anchor = row as u32;
            self.selected.insert(row as u32);
        }
        self.read = Some((image, read));
        match self.all_open {
            true => self.open_all(true),
            false => self.arrange(),
        }
    }

    /// Finds out which lines are to be seen.
    fn arrange(&mut self) {
        self.rows.clear();
        let Some((_, Ok(read))) = &self.read else {
            return;
        };
        let rows = &read.all.rows;
        if let Some(found) = self
            .found
            .as_ref()
            .filter(|_| !self.words.trim().is_empty())
        {
            // With what they belong to, so that it is clear where they are.
            let mut above: Vec<u32> = Vec::new();
            let mut next = 0;
            for hit in found {
                while next <= *hit {
                    let row = &rows[next as usize];
                    above.truncate(row.depth.into());
                    if row.end <= *hit {
                        next = row.end.max(next + 1);
                        continue;
                    }
                    above.push(next);
                    next += 1;
                }
                let last = self.rows.last().copied();
                let new = above.iter().filter(|a| last.is_none_or(|l| **a > l));
                self.rows.extend(new);
            }
            return;
        }
        let mut at = 0;
        while let Some(row) = rows.get(at) {
            self.rows.push(at as u32);
            let is_open = row.end as usize == at + 1 || self.open.contains(&read.keys[at]);
            at = if is_open { at + 1 } else { row.end as usize };
        }
    }

    pub fn open_all(&mut self, open: bool) {
        self.open.clear();
        self.all_open = open;
        if let Some((_, Ok(read))) = &self.read
            && open
        {
            let rows = read.all.rows.iter().zip(&read.keys).enumerate();
            let with_more = rows.filter(|(i, (r, _))| r.end as usize > i + 1);
            self.open.extend(with_more.map(|(_, (_, k))| *k));
        }
        self.arrange();
    }

    fn set_open(&mut self, row: u32, open: bool) {
        let Some(read) = self.list() else {
            return;
        };
        let key = read.keys[row as usize];
        if open {
            self.open.insert(key);
        } else {
            self.open.remove(&key);
            self.all_open = false;
        }
        self.arrange();
    }

    pub fn look_for(&mut self, words: &str, cx: &FeatureContext) {
        self.words = words.to_owned();
        self.search(cx);
    }

    fn search(&mut self, cx: &FeatureContext) {
        if let Some((_, stop)) = self.searching.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if self.words.trim().is_empty() {
            self.found = None;
            return self.arrange();
        }
        let Some(read) = self.list().cloned() else {
            return;
        };
        self.searches += 1;
        let (number, words) = (self.searches, self.words.clone());
        let stop = Arc::new(AtomicBool::new(false));
        self.searching = Some((number, Arc::clone(&stop)));
        self.work(cx, "meta-data-search", move || {
            let found = work::search(&read.all, &words, &|| stop.load(Ordering::Relaxed))?;
            Some(Step::Found(number, found))
        });
    }

    // Selection

    pub fn select(&mut self, row: u32, modifiers: Modifiers) {
        if modifiers.shift {
            let ends = [self.anchor.min(row), self.anchor.max(row)];
            let from = self.rows.partition_point(|r| *r < ends[0]);
            let to = self.rows.partition_point(|r| *r <= ends[1]);
            if !modifiers.command {
                self.selected.clear();
            }
            self.selected.extend(&self.rows[from..to.max(from)]);
        } else if modifiers.command {
            if !self.selected.remove(&row) {
                self.selected.insert(row);
            }
            self.anchor = row;
        } else {
            self.selected = BTreeSet::from([row]);
            self.anchor = row;
        }
        self.focus = Some(row);
        self.whole = None;
    }

    fn step_line(&mut self, by: isize, modifiers: Modifiers) {
        let now = self.focus.map(|f| self.rows.partition_point(|r| *r < f));
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let to = now.map_or(0, |n| n.saturating_add_signed(by).min(last));
        let keep = Modifiers {
            command: false,
            ..modifiers
        };
        self.select(self.rows[to], keep);
        self.scroll = true;
    }

    /// The lines that are selected, with the values as far as they are shown.
    pub fn copied(&self) -> String {
        let Some(read) = self.list() else {
            return String::new();
        };
        let whole = |row: u32| match &self.whole {
            Some(Whole {
                row: r,
                text: Some(Ok(text)),
            }) if *r == row => Some(text.clone()),
            _ => None,
        };
        let line = |row: &u32| {
            let element = &read.all.rows[*row as usize];
            let kept = || (element.text.to_string(), !element.is_cut);
            let (mut text, is_all) = whole(*row).unwrap_or_else(kept);
            if !is_all {
                text += &format!(" ... ({} bytes)", element.len.unwrap_or(0));
            }
            work::line(element, &text)
        };
        let lines: Vec<String> = self.selected.iter().map(line).collect();
        lines.join("\r\n")
    }

    fn keys(&mut self, ui: &Ui) {
        for event in ui.input(|i| i.events.clone()) {
            let (key, modifiers) = match event {
                Event::Copy if !self.selected.is_empty() => {
                    ui.ctx().copy_text(self.copied());
                    continue;
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => (key, modifiers),
                _ => continue,
            };
            match key {
                Key::ArrowDown => self.step_line(1, modifiers),
                Key::ArrowUp => self.step_line(-1, modifiers),
                Key::PageDown => self.step_line(PAGE, modifiers),
                Key::PageUp => self.step_line(-PAGE, modifiers),
                Key::Home => self.step_line(isize::MIN / 2, modifiers),
                Key::End => self.step_line(isize::MAX / 2, modifiers),
                Key::ArrowRight | Key::ArrowLeft => {
                    if let Some(focus) = self.focus {
                        self.set_open(focus, key == Key::ArrowRight);
                    }
                }
                Key::A if modifiers.command => self.selected = self.rows.iter().copied().collect(),
                _ => {}
            }
        }
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        widgets::page(ui, cx.own_window, |ui| {
            egui::Panel::top(Id::unique(("meta-data-bar", self.tab)))
                .frame(bar::frame(cx.own_window))
                .show(ui, |ui| self.tools(ui, cx));
            egui::Panel::bottom(Id::unique(("meta-data-value", self.tab)))
                .frame(theme::bar(cx.own_window))
                .resizable(true)
                .default_size(104.0)
                .show(ui, |ui| self.value(ui, cx));
            egui::CentralPanel::no_frame()
                .frame(egui::Frame::new().fill(theme::WELL))
                .show(ui, |ui| self.table(ui));
        });
        if cx.keys && !ui.ctx().egui_wants_keyboard_input() {
            self.keys(ui);
        }
    }

    fn tools(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        let mut look = std::mem::take(&mut cx.settings.meta_data.toolbar);
        let changed = bar::show(ui, "meta-data", &mut look, &ENTRIES, |ui, tool| {
            self.tool(ui, cx, tool);
        });
        cx.settings.meta_data.toolbar = look;
        if changed {
            cx.services.ask(Request::SaveSettings);
        }
        self.about(ui);
    }

    fn tool(&mut self, ui: &mut Ui, cx: &mut FeatureContext, tool: Tool) {
        let has_list = self.list().is_some();
        let search = matches!(tool, Tool::Search | Tool::Window);
        ui.add_enabled_ui(has_list || search, |ui| match tool {
            Tool::Export => {
                let free = !self.picking && !self.saving;
                ui.add_enabled_ui(free, |ui| {
                    let hint = "Save all elements as a text file. It names the patient";
                    if bar::button(ui, "Export Text", Icon::Save, false, hint).clicked() {
                        self.wants_file = true;
                    }
                });
            }
            Tool::Expand => {
                let hint = "Expand All Items";
                if bar::button(ui, "Expand All", Icon::Expand, false, hint).clicked() {
                    self.open_all(true);
                }
            }
            Tool::Collapse => {
                let hint = "Collapse All Items";
                if bar::button(ui, "Collapse All", Icon::Collapse, false, hint).clicked() {
                    self.open_all(false);
                }
            }
            Tool::Step => {
                let step = bar::group(ui, "Image", |ui| {
                    let steps = [
                        (false, Icon::Step(false), false, "Previous image"),
                        (true, Icon::Step(true), false, "Next image"),
                    ];
                    bar::segments(ui, steps)
                });
                if let Some(next) = step {
                    self.step(next);
                }
            }
            Tool::Search => bar::group(ui, "Search", |ui| self.search_field(ui, cx)),
            Tool::Window => {
                let (icon, hint) = match cx.own_window {
                    true => (Icon::Dock, "Back to the main window"),
                    false => (Icon::OwnWindow, "Own window"),
                };
                let own = bar::group(ui, "", |ui| bar::cell(ui, icon, false, hint).clicked());
                if own {
                    let tab = FeatureTab(Kind::MetaData, self.tab);
                    cx.services.ask(match cx.own_window {
                        true => Request::Dock(tab),
                        false => Request::TearOff(tab),
                    });
                }
            }
        });
    }

    fn search_field(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        let mut words = self.words.clone();
        let field = TextEdit::singleline(&mut words)
            .hint_text("Name, tag or content")
            .desired_width(180.0);
        let field = ui.add(field);
        if cx.keys && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            field.request_focus();
        }
        if field.changed() {
            self.look_for(&words, cx);
        }
        field.on_hover_text("Of long contents the first 1000 letters are searched");
    }

    /// Which image it is, and what the user has to know about the file.
    fn about(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some((at, count)) = self.place() {
                ui.label(format!("Image {} of {count}", at + 1));
            }
            if let Some(read) = self.list() {
                let kb = read.all.size.div_ceil(1024);
                ui.colored_label(theme::DIM, format!("{kb} KB"));
            }
            if self.view.is_some() {
                ui.checkbox(&mut self.follows, "Follow the viewer")
                    .on_hover_text("Shows the image that is in use in the viewer");
            }
            ui.colored_label(theme::DIM, "Read only");
            if self.searching.is_none()
                && let Some(found) = self.found.as_ref().filter(|_| !self.words.is_empty())
            {
                let text = widgets::count(found.len(), "line found", "lines found");
                ui.colored_label(theme::DIM, text);
            }
            if self.reading.is_some() {
                ui.colored_label(theme::DIM, "Reading");
            }
            if self.saving {
                ui.colored_label(theme::DIM, "Saving");
            }
            match &self.said {
                Some(Ok(text)) => drop(ui.colored_label(theme::TEXT, text)),
                Some(Err(text)) => drop(ui.colored_label(theme::ERROR, text)),
                None => {}
            }
        });
        let faults = self.list().map_or(&[][..], |l| &l.all.faults);
        for fault in faults.iter().take(3) {
            ui.add(Label::new(egui::RichText::new(&fault.text).color(theme::WARN)).wrap());
        }
        if faults.len() > 3 {
            let text = format!("There are {} more faults of this kind.", faults.len() - 3);
            ui.colored_label(theme::WARN, text);
        }
    }

    fn table(&mut self, ui: &mut Ui) {
        let error = match (&self.files, &self.read) {
            (Some(Err(e)), _) => Some(e),
            (_, Some((_, Err(e)))) => Some(e),
            _ => None,
        };
        if let Some(error) = error {
            let title = "The meta-data cannot be read";
            theme::notice(ui, ui.max_rect(), title, error, theme::ERROR);
            return;
        }
        let Some(read) = self.list().cloned() else {
            theme::notice(ui, ui.max_rect(), "Reading", "", theme::DIM);
            return;
        };
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let left = ui.max_rect().left();
        let places = widgets::places(&COLUMNS, left, widgets::row_width(ui));
        widgets::header(ui, &COLUMNS, &places, None);
        if self.rows.is_empty() {
            if self.searching.is_none() {
                theme::notice(ui, ui.max_rect(), "Nothing found", "", theme::DIM);
            }
            return;
        }
        let mut area = ScrollArea::vertical()
            .id_salt("elements")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.scroll)
            && let Some(focus) = self.focus
        {
            let at = self.rows.partition_point(|r| *r < focus) as f32 * theme::ROW;
            let room = ui.available_height();
            let id = Id::unique(("meta-data-top", self.tab));
            let top: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
            let to = top.clamp((at + theme::ROW - room).max(0.0), at);
            area = area.vertical_scroll_offset(to);
        }
        let mut input = None;
        let output = area.show_rows(ui, theme::ROW, self.rows.len(), |ui, range| {
            for i in range {
                let row = self.rows[i];
                if let Some(response) = self.line(ui, &read, row, i, &places) {
                    input = Some((row, response));
                }
            }
        });
        let id = Id::unique(("meta-data-top", self.tab));
        ui.data_mut(|d| d.insert_temp(id, output.state.clamped_offset().y));
        if let Some((row, what)) = input {
            let modifiers = ui.input(|i| i.modifiers);
            match what {
                Click::Row => self.select(row, modifiers),
                Click::Menu if self.selected.contains(&row) => {}
                Click::Menu => self.select(row, Modifiers::NONE),
                Click::Triangle => {
                    let key = read.keys[row as usize];
                    self.set_open(row, !self.open.contains(&key));
                }
            }
        }
    }

    fn line(
        &self,
        ui: &mut Ui,
        read: &Read,
        row: u32,
        index: usize,
        places: &[(f32, f32)],
    ) -> Option<Click> {
        let element = &read.all.rows[row as usize];
        let selected = self.selected.contains(&row);
        let filtered = !self.words.trim().is_empty() && self.found.is_some();
        // What only says where a line is that was found.
        let hit = !filtered
            || self
                .found
                .as_ref()
                .is_some_and(|f| f.binary_search(&row).is_ok());
        let faulty = read.all.faults.iter().take(100);
        let faulty = faulty.clone().any(|f| f.row == Some(row as usize));
        let color = match () {
            _ if selected => Color32::WHITE,
            _ if faulty => theme::WARN,
            _ if hit => theme::TEXT,
            _ => theme::DIM,
        };
        let step = 14.0 * f32::from(element.depth.min(12)) + 12.0;
        let mut places = places.to_vec();
        places[0].0 += step;
        places[0].1 -= step;
        let mut text: String = element
            .text
            .chars()
            .take(400)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if element.is_cut {
            text += " \u{2026}";
        }
        let bytes = element.len.map_or(String::new(), |n| n.to_string());
        let vr = match element.vr_is_stated {
            true => element.vr_text().into_owned(),
            // The file does not say it.
            false if element.vr.is_some() => format!("({})", element.vr_text()),
            false => String::new(),
        };
        if index % 2 == 1 {
            let at = ui.cursor().min;
            let size = vec2(ui.available_width(), theme::ROW);
            let line = egui::Rect::from_min_size(at, size);
            ui.painter().rect_filled(line, 0.0, theme::STRIPE);
        }
        let cells = [
            (element.name().into_owned(), color),
            (element.tag_text(), color),
            (vr, color),
            (bytes, color),
            (text, color),
        ];
        let response = widgets::row(ui, &COLUMNS, &places, &cells, selected, Sense::click());
        let mut click = None;
        if read.all.is_open_to_more(row as usize) {
            let is_open = filtered || self.open.contains(&read.keys[row as usize]);
            let size = vec2(20.0, theme::ROW);
            let center = egui::pos2(places[0].0 - 3.0, response.rect.center().y);
            let place = egui::Rect::from_center_size(center, size);
            let id = ui.scope_id().with(("open", row));
            let triangle = ui.interact(place, id, Sense::click());
            let name = element.name().into_owned();
            triangle.widget_info(|| {
                let what = if is_open { "Close" } else { "Open" };
                egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{what} {name}"))
            });
            let points = match is_open {
                true => [vec2(-4.0, -2.5), vec2(4.0, -2.5), vec2(0.0, 3.5)],
                false => [vec2(-2.5, -4.0), vec2(3.5, 0.0), vec2(-2.5, 4.0)],
            };
            let points = points.map(|p| center + p).to_vec();
            ui.painter()
                .add(Shape::convex_polygon(points, color, Stroke::NONE));
            if triangle.clicked() {
                click = Some(Click::Triangle);
            }
        }
        self.menu(&response);
        click
            .or(response.clicked().then_some(Click::Row))
            .or(response.secondary_clicked().then_some(Click::Menu))
    }

    fn menu(&self, response: &Response) {
        response.context_menu(|ui| {
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(self.copied());
                ui.close();
            }
        });
    }

    /// The whole value of the line in use.
    fn value(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        let read = self.list().cloned();
        let Some((row, read)) = self.focus.zip(read) else {
            ui.colored_label(theme::DIM, "Click a line to see its whole content.");
            ui.allocate_space(ui.available_size());
            return;
        };
        let element = &read.all.rows[row as usize];
        if self.whole.is_none() {
            self.whole = Some(Whole { row, text: None });
            let image = self.read.as_ref().map(|r| r.0);
            let read = Arc::clone(&read);
            if let Some(image) = image {
                self.work(cx, "meta-data-value", move || {
                    let value = read.all.value(row as usize, WHOLE);
                    Some(Step::Value(image, row, value.map_err(|e| e.to_string())))
                });
            }
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(element.name()).strong());
            ui.colored_label(theme::DIM, element.tag_text());
            if let Some(Whole {
                text: Some(Ok((_, false))),
                ..
            }) = &self.whole
            {
                let all = element.len.unwrap_or(0);
                ui.colored_label(theme::WARN, format!("Only the beginning of {all} bytes"));
            }
        });
        ScrollArea::vertical()
            .id_salt("value")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                match self.whole.as_ref().and_then(|w| w.text.as_ref()) {
                    Some(Ok((text, _))) => drop(ui.add(Label::new(text).selectable(true).wrap())),
                    Some(Err(e)) => drop(ui.colored_label(theme::ERROR, e)),
                    None => {}
                }
            });
    }
}

#[derive(Clone, Copy)]
enum Click {
    Row,
    Menu,
    Triangle,
}
