//! The tab for a disc or folder with a DICOMDIR: what is in it, and what to import.

use crate::browser;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::pacs::widgets::{button, count, hint, main_button, page, title, warn};
use crate::theme;
use eframe::egui::{
    self, Checkbox, Color32, Frame, Painter, Pos2, RichText, ScrollArea, Shape, Stroke, Ui, vec2,
};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use viewer_library::display_name;
use viewer_media::{Dicomdir, ListedFile, Location, Problem, Series};

/// With more rows than this, only the patients are shown at first.
const MANY_ROWS: usize = 200;

/// A series with its patient and study.
struct Entry {
    patient: usize,
    study: usize,
    series: usize,
    /// Files that are there, and all.
    found: usize,
    all: usize,
    ticked: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Patient(usize),
    /// Of a patient.
    Study(usize, usize),
    /// An entry.
    Series(usize),
}

pub struct Disc {
    dir: Dicomdir,
    entries: Vec<Entry>,
    rows: Vec<Row>,
    closed: BTreeSet<usize>,
    /// Files that are named and cannot be imported: where, and why.
    pub absent: Vec<(String, &'static str)>,
    /// Files of no patient, such as colour palettes.
    pub others: bool,
    /// Files that the DICOMDIR does not name.
    pub unlisted: bool,
    /// Files that are ticked now.
    chosen: usize,
}

enum State {
    /// These folders in the folder have a DICOMDIR.
    Above(Vec<PathBuf>),
    Reading,
    Failed(String),
    Ready(Box<Disc>),
}

pub struct ImportPage {
    number: u32,
    folder: PathBuf,
    state: State,
    /// Ends the reading.
    stop: Arc<AtomicBool>,
}

/// Without its page nobody waits for the disc any more.
impl Drop for ImportPage {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn paths<'a>(files: impl IntoIterator<Item = &'a ListedFile>) -> impl Iterator<Item = &'a PathBuf> {
    files.into_iter().filter_map(|f| match &f.location {
        Location::Found(path) => Some(path),
        _ => None,
    })
}

fn why_absent(location: &Location) -> Option<&'static str> {
    match location {
        Location::Found(_) => None,
        Location::Missing => Some("is not there"),
        Location::Unsafe => {
            Some("was not looked for, because its name could lead out of the folder")
        }
        Location::Ambiguous => Some("has a name that fits several files"),
    }
}

fn problem(problem: Problem) -> &'static str {
    match problem {
        Problem::Damaged => "The DICOMDIR is damaged. Something at its end may be missing here.",
        Problem::BadRecord => "Entries that cannot be read",
        Problem::BadOffset => "References to entries that do not exist",
        Problem::Loop => "References that go round in circles",
        Problem::Unlinked => {
            "Entries that nothing refers to. They are put where they seem to belong"
        }
        Problem::TooMany => {
            "There are more entries, files or folders than are read. Not all are shown here."
        }
        Problem::Unreadable => "Folders that cannot be read",
        _ => "Other mistakes",
    }
}

fn joined(parts: &[&str]) -> String {
    let parts: Vec<_> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    parts.join(", ")
}

fn series_name(series: &Series) -> String {
    let number = series.number.map(|n| format!("series {n}"));
    let number = number.unwrap_or_else(|| "series".into());
    joined(&[&series.modality, &number, &series.description])
}

fn file_name(file: &ListedFile) -> String {
    let kind = file.record_type.to_lowercase();
    match file.instance_number {
        Some(n) => format!("{kind} {n}"),
        None => kind,
    }
}

impl Disc {
    pub fn new(dir: Dicomdir) -> Self {
        let mut out = Self {
            entries: Vec::new(),
            rows: Vec::new(),
            closed: BTreeSet::new(),
            absent: Vec::new(),
            others: false,
            unlisted: false,
            chosen: 0,
            dir,
        };
        let mut rows = 0;
        for (p, patient) in out.dir.patients.iter().enumerate() {
            rows += 1 + patient.studies.len();
            for (s, study) in patient.studies.iter().enumerate() {
                rows += study.series.len();
                for (n, series) in study.series.iter().enumerate() {
                    let found = paths(&series.files).count();
                    out.entries.push(Entry {
                        patient: p,
                        study: s,
                        series: n,
                        found,
                        all: series.files.len(),
                        ticked: found > 0,
                    });
                    for file in &series.files {
                        if let Some(why) = why_absent(&file.location) {
                            let place = joined(&[
                                &display_name(&patient.name),
                                &browser::date(&study.date),
                                &series_name(series),
                                &file_name(file),
                            ]);
                            out.absent.push((place, why));
                        }
                    }
                }
            }
        }
        for file in &out.dir.others {
            if let Some(why) = why_absent(&file.location) {
                out.absent.push((file_name(file), why));
            }
        }
        if rows > MANY_ROWS {
            out.closed = (0..out.dir.patients.len()).collect();
        }
        out.arrange();
        out.count();
        out
    }

    /// The rows that are visible.
    fn arrange(&mut self) {
        self.rows.clear();
        let mut entry = 0;
        for (p, patient) in self.dir.patients.iter().enumerate() {
            let open = !self.closed.contains(&p);
            self.rows.push(Row::Patient(p));
            for (s, study) in patient.studies.iter().enumerate() {
                let end = entry + study.series.len();
                if open {
                    self.rows.push(Row::Study(p, s));
                    self.rows.extend((entry..end).map(Row::Series));
                }
                entry = end;
            }
        }
    }

    /// The series of a row. They follow each other.
    fn range(&self, row: Row) -> std::ops::Range<usize> {
        let key = |e: &Entry| (e.patient, e.study);
        match row {
            Row::Patient(p) => {
                let start = self.entries.partition_point(|e| e.patient < p);
                start..self.entries.partition_point(|e| e.patient <= p)
            }
            Row::Study(p, s) => {
                let start = self.entries.partition_point(|e| key(e) < (p, s));
                start..self.entries.partition_point(|e| key(e) <= (p, s))
            }
            Row::Series(n) => n..n + 1,
        }
    }

    fn tick(&mut self, row: Row, on: bool) {
        for i in self.range(row) {
            self.entries[i].ticked = on && self.entries[i].found > 0;
        }
        self.count();
    }

    pub fn tick_all(&mut self, on: bool) {
        for entry in &mut self.entries {
            entry.ticked = on && entry.found > 0;
        }
        self.count();
    }

    /// For `--flow` and tests: only the study with this number, from 0, of all patients.
    pub fn tick_study(&mut self, number: usize) {
        self.tick_all(false);
        let studies = self.dir.patients.iter().enumerate();
        let mut studies = studies.flat_map(|(p, x)| (0..x.studies.len()).map(move |s| (p, s)));
        if let Some((p, s)) = studies.nth(number) {
            self.tick(Row::Study(p, s), true);
        }
    }

    pub fn count(&mut self) {
        self.chosen = self.files().len();
    }

    pub fn chosen(&self) -> usize {
        self.chosen
    }

    fn series(&self, e: &Entry) -> &Series {
        &self.dir.patients[e.patient].studies[e.study].series[e.series]
    }

    /// What is ticked, each file once.
    pub fn files(&self) -> Vec<PathBuf> {
        let ticked = self.entries.iter().filter(|e| e.ticked);
        let series = ticked.flat_map(|e| paths(&self.series(e).files));
        let others = self.others.then(|| paths(&self.dir.others));
        let unlisted = self.unlisted.then_some(&self.dir.unlisted);
        let mut seen = HashSet::new();
        series
            .chain(others.into_iter().flatten())
            .chain(unlisted.into_iter().flatten())
            .filter(|p| seen.insert(*p))
            .cloned()
            .collect()
    }

    fn text(&self, row: Row) -> String {
        let range = self.range(row);
        let entries = &self.entries[range];
        let found: usize = entries.iter().map(|e| e.found).sum();
        let all: usize = entries.iter().map(|e| e.all).sum();
        let mut files = count(found, "file", "files");
        if all > found {
            files += &format!(", {} missing", all - found);
        }
        let name = match row {
            Row::Patient(p) => {
                let p = &self.dir.patients[p];
                let name = display_name(&p.name);
                let name = if name.is_empty() { "No name" } else { &name };
                let id = if p.id.is_empty() {
                    String::new()
                } else {
                    format!("ID {}", p.id)
                };
                joined(&[name, &id, &browser::date(&p.birth_date), &p.sex])
            }
            Row::Study(p, s) => {
                let s = &self.dir.patients[p].studies[s];
                let date = browser::date(&s.date);
                let date = if date.is_empty() { "No date" } else { &date };
                joined(&[date, &s.description, &s.accession_number])
            }
            Row::Series(n) => {
                let mut name = series_name(self.series(&self.entries[n]));
                if let Some(first) = name.get(..1).map(str::to_uppercase) {
                    name.replace_range(..1, &first);
                }
                name
            }
        };
        format!("{name}: {files}")
    }

    fn tree(&mut self, ui: &mut Ui) {
        let mut ticked = None;
        let mut folded = None;
        let height = (ui.available_height() - 210.0).max(160.0);
        Frame::new()
            .fill(theme::WELL)
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ScrollArea::vertical()
                    .id_salt("media-tree")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show_rows(ui, theme::ROW, self.rows.len(), |ui, visible| {
                        for row in &self.rows[visible] {
                            ui.horizontal(|ui| {
                                ui.set_min_height(theme::ROW);
                                match *row {
                                    Row::Patient(p) => {
                                        let closed = self.closed.contains(&p);
                                        if fold(ui, closed).clicked() {
                                            folded = Some(p);
                                        }
                                    }
                                    Row::Study(..) => ui.add_space(48.0),
                                    Row::Series(_) => ui.add_space(72.0),
                                }
                                if let Some(on) = self.check(ui, *row) {
                                    ticked = Some((*row, on));
                                }
                            });
                        }
                    });
            });
        if let Some((row, on)) = ticked {
            self.tick(row, on);
        }
        if let Some(p) = folded {
            if !self.closed.remove(&p) {
                self.closed.insert(p);
            }
            self.arrange();
        }
    }

    /// Returns what the user wants now.
    fn check(&self, ui: &mut Ui, row: Row) -> Option<bool> {
        let entries = &self.entries[self.range(row)];
        let there = entries.iter().filter(|e| e.found > 0).count();
        let ticked = entries.iter().filter(|e| e.ticked).count();
        let mut on = ticked > 0;
        let part = ticked > 0 && ticked < there;
        let text = self.text(row);
        let mut text = RichText::new(text);
        if matches!(row, Row::Patient(_)) {
            text = text.strong();
        }
        let check = Checkbox::new(&mut on, text).indeterminate(part);
        let changed = ui.add_enabled(there > 0, check).changed();
        // A half tick becomes a whole one.
        changed.then_some(part || on)
    }

    fn extras(&mut self, ui: &mut Ui) {
        let mut changed = false;
        let others = paths(&self.dir.others).count();
        if others > 0 {
            let files = count(others, "file", "files");
            let text = format!("Also {files} that belong to no patient, such as colour palettes");
            changed |= ui.checkbox(&mut self.others, text).changed();
        }
        let unlisted = self.dir.unlisted.len();
        if unlisted > 0 {
            let files = count(unlisted, "DICOM file", "DICOM files");
            let text = format!("Also {files} that the DICOMDIR does not name");
            let text = RichText::new(text).color(theme::WARN);
            let hint = "Whose they are is only known when they are imported";
            let check = ui.checkbox(&mut self.unlisted, text);
            changed |= check.on_hover_text(hint).changed();
        }
        if changed {
            self.count();
        }
    }

    fn faults(&self, ui: &mut Ui) {
        for (what, times) in &self.dir.problems {
            let text = problem(*what);
            match what {
                Problem::Damaged | Problem::TooMany => warn(ui, text),
                _ => warn(ui, &format!("{text}: {times}")),
            }
        }
        if self.absent.is_empty() {
            return;
        }
        let n = self.absent.len();
        let text = match n {
            1 => "1 file that the DICOMDIR names cannot be imported:".into(),
            n => format!("{n} files that the DICOMDIR names cannot be imported:"),
        };
        ui.colored_label(theme::ERROR, text);
        Frame::new()
            .fill(theme::WELL)
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ScrollArea::vertical()
                    .id_salt("media-absent")
                    .max_height(90.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, 18.0, n, |ui, visible| {
                        for (place, why) in &self.absent[visible] {
                            ui.add(egui::Label::new(format!("{place}: {why}")).truncate());
                        }
                    });
            });
    }
}

/// A triangle that shows or hides what belongs to a patient.
struct Fold(bool);

impl theme::Symbol for Fold {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let points = match self.0 {
            true => [vec2(-2.5, -4.0), vec2(-2.5, 4.0), vec2(3.0, 0.0)],
            false => [vec2(-4.0, -2.5), vec2(4.0, -2.5), vec2(0.0, 3.0)],
        };
        let points = points.map(|p| center + p).to_vec();
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    }
}

fn fold(ui: &mut Ui, closed: bool) -> egui::Response {
    let name = if closed {
        "Show studies"
    } else {
        "Hide studies"
    };
    theme::tool(ui, Fold(closed), false, name)
}

impl ImportPage {
    pub fn new(number: u32, folder: PathBuf, stop: Arc<AtomicBool>) -> Self {
        Self {
            number,
            folder,
            state: State::Reading,
            stop,
        }
    }

    /// For a folder with these DICOMDIRs in the folders in it.
    pub fn above(number: u32, folder: PathBuf, dicomdirs: Vec<PathBuf>) -> Self {
        Self {
            number,
            folder,
            state: State::Above(dicomdirs),
            stop: Arc::default(),
        }
    }

    pub fn receive(&mut self, read: Result<Dicomdir, String>) {
        self.state = match read {
            Ok(dir) => State::Ready(Box::new(Disc::new(dir))),
            Err(e) => State::Failed(e),
        };
    }

    pub fn settled(&self) -> bool {
        !matches!(self.state, State::Reading)
    }

    pub fn disc(&mut self) -> Option<&mut Disc> {
        match &mut self.state {
            State::Ready(disc) => Some(disc),
            _ => None,
        }
    }

    /// Imports what is ticked, and closes the tab. The import has its own progress and report.
    pub fn import(&self, cx: &FeatureContext) {
        if let State::Ready(disc) = &self.state
            && disc.chosen > 0
        {
            self.end(Some(disc.files()), cx);
        }
    }

    fn end(&self, import: Option<Vec<PathBuf>>, cx: &FeatureContext) {
        if let Some(paths) = import {
            cx.services.ask(Request::Import(paths));
        }
        let tab = FeatureTab(Kind::Media, self.number);
        cx.services.ask(Request::Close(tab));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        page(ui, cx.own_window, |ui| {
            ScrollArea::vertical()
                .id_salt("media-import")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new().inner_margin(14).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 7.0;
                        self.content(ui, cx);
                    });
                });
        });
    }

    fn content(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        title(ui, "Import from a disc or folder");
        ui.label(RichText::new(self.folder.to_string_lossy()).monospace());
        let mut chosen = 0;
        match &mut self.state {
            State::Above(dicomdirs) => {
                let n = count(dicomdirs.len(), "folder", "folders");
                ui.label(format!("There is no DICOMDIR here, but one in {n} below:"));
                ScrollArea::vertical()
                    .id_salt("media-above")
                    .max_height((ui.available_height() - 120.0).max(160.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for dicomdir in dicomdirs {
                            let folder = dicomdir.parent().and_then(|p| p.file_name());
                            let name = folder.unwrap_or_default().to_string_lossy();
                            if button(ui, &format!("Choose from {name}"), true).clicked() {
                                let read = Command::ReadMedia(vec![dicomdir.clone()]);
                                cx.services.ask(Request::To(Kind::Media, read));
                            }
                        }
                    });
                hint(
                    ui,
                    "Other files here are only imported with the whole folder.",
                );
            }
            State::Reading => {
                ui.colored_label(theme::DIM, "Reading the DICOMDIR and looking for its files");
            }
            State::Failed(why) => {
                let text = format!("The DICOMDIR cannot be used: {why}.");
                ui.colored_label(theme::ERROR, text);
                hint(ui, "The files can still be imported without it.");
            }
            State::Ready(disc) => {
                hint(
                    ui,
                    "This is what the DICOMDIR says. The files may say something else.",
                );
                ui.horizontal(|ui| {
                    if button(ui, "Tick all", true).clicked() {
                        disc.tick_all(true);
                    }
                    if button(ui, "Tick none", true).clicked() {
                        disc.tick_all(false);
                    }
                });
                disc.tree(ui);
                disc.extras(ui);
                disc.faults(ui);
                chosen = disc.chosen;
            }
        }
        ui.horizontal_wrapped(|ui| {
            if matches!(self.state, State::Ready(_)) {
                let text = format!("Import {}", count(chosen, "file", "files"));
                if main_button(ui, &text, chosen > 0).clicked() {
                    self.import(cx);
                }
            }
            let whole = button(ui, "Import the whole folder", true);
            let hint = "Every DICOM file in it, whatever the DICOMDIR says";
            if whole.on_hover_text(hint).clicked() {
                self.end(Some(vec![self.folder.clone()]), cx);
            }
            if button(ui, "Cancel", true).clicked() {
                self.end(None, cx);
            }
        });
    }
}
