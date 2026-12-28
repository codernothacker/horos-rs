//! A running import and its result.

use crate::tasks::{Message, Tasks};
use crate::theme;
use eframe::egui::{self, Align, Align2, Layout, Ui};
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use viewer_formats::Kind;
use viewer_library::{
    FileIssue, ImportEvent, ImportJob, ImportOptions, ImportSummary, Library, StopReason,
};

/// Problems that are listed; more are only counted.
const LISTED: usize = 1000;
/// How often the study list follows a running import.
const FOLLOW: Duration = Duration::from_secs(2);

pub struct Importing {
    job: ImportJob,
    /// Folders that the program has made for it.
    pub made: Vec<PathBuf>,
    /// The user has cancelled it, and not the end of the program.
    pub given_up: bool,
    found: u64,
    done: u64,
    scanning: bool,
    cancelled: bool,
    issues: Vec<FileIssue>,
    others: Others,
    refreshed: Instant,
}

/// Files in a folder that the form can make DICOM files of. Nobody has said whose they are, so
/// they are left out.
#[derive(Default)]
pub struct Others {
    /// As many as the form takes at once.
    paths: Vec<PathBuf>,
    pictures: u64,
    documents: u64,
    volumes: u64,
}

impl Others {
    fn add(&mut self, path: PathBuf) {
        match Kind::of_name(&path) {
            Some(Kind::Jpeg | Kind::Png | Kind::Tiff) => self.pictures += 1,
            Some(Kind::Pdf) => self.documents += 1,
            Some(Kind::Nifti) => self.volumes += 1,
            None => return,
        }
        if self.paths.len() < super::formats::MOST {
            self.paths.push(path);
        }
    }

    /// Such as "3 pictures, 1 PDF".
    pub fn text(&self) -> Option<String> {
        let some = |n: u64, one: &str, more: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {more}")),
        };
        let all = [
            some(self.pictures, "picture", "pictures"),
            some(self.documents, "PDF", "PDFs"),
            some(self.volumes, "NIfTI volume", "NIfTI volumes"),
        ];
        let all: Vec<String> = all.into_iter().flatten().collect();
        (!all.is_empty()).then(|| all.join(", "))
    }
}

/// Shown until the user closes it.
pub struct Report {
    pub summary: ImportSummary,
    pub issues: Vec<FileIssue>,
    pub others: Others,
}

/// What the user wants of a report.
pub enum Wish {
    Close,
    /// Opens the form for the files that were left out.
    Form(Vec<PathBuf>),
}

impl Importing {
    pub fn start(library: &Library, paths: Vec<PathBuf>, tasks: &Tasks) -> Result<Self, String> {
        let made = super::incoming::among(library.root(), &paths);
        let mut job = library
            .import(paths, ImportOptions::default())
            .map_err(|e| e.to_string())?;
        // The events go through the message queue, because only that wakes the window.
        let events = std::mem::replace(&mut job.events, channel().1);
        tasks.detached("import-events", move |bus| {
            for event in events {
                // There can be very many that nobody asks for.
                match &event {
                    ImportEvent::LeftOut(file) if Kind::of_name(&file.path).is_none() => {}
                    _ => bus.send(Message::Import(event)),
                }
            }
        })?;
        Ok(Self {
            job,
            made,
            given_up: false,
            found: 0,
            done: 0,
            scanning: true,
            cancelled: false,
            issues: Vec::new(),
            others: Others::default(),
            refreshed: Instant::now(),
        })
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.job.cancel();
    }

    #[cfg(test)]
    pub fn done(&self) -> u64 {
        self.done
    }

    pub fn is_finished(&self) -> bool {
        self.job.is_finished()
    }

    /// The summary, once, when the import has ended.
    pub fn event(&mut self, event: ImportEvent) -> Option<ImportSummary> {
        match event {
            ImportEvent::Progress {
                found,
                done,
                scanning,
            } => (self.found, self.done, self.scanning) = (found, done, scanning),
            ImportEvent::FileFailed(issue) if self.issues.len() < LISTED => self.issues.push(issue),
            ImportEvent::LeftOut(file) => self.others.add(file.path),
            // Counted in the summary.
            ImportEvent::FileFailed(_)
            | ImportEvent::Conflict { .. }
            | ImportEvent::Imported(_) => {}
            ImportEvent::Finished(summary) => return Some(summary),
        }
        None
    }

    pub fn into_report(self, summary: ImportSummary) -> Report {
        Report {
            summary,
            issues: self.issues,
            others: self.others,
        }
    }

    /// Whether the study list should be read again now.
    pub fn follow(&mut self) -> bool {
        let due = self.done > 0 && self.refreshed.elapsed() > FOLLOW;
        if due {
            self.refreshed = Instant::now();
        }
        due
    }

    /// For the list of what goes on.
    pub fn activity(&self) -> super::Activity {
        let known = !self.scanning && self.found > 0;
        super::Activity {
            title: "Importing".into(),
            detail: match () {
                _ if self.cancelled => "Stopping".into(),
                _ if self.scanning => format!("{} files, still searching", self.done),
                _ => format!("{} of {} files", self.done, self.found),
            },
            part: known.then(|| self.done as f32 / self.found as f32),
            tab: None,
        }
    }

    /// For the status bar. Returns whether to cancel.
    pub fn ui(&self, ui: &mut Ui) -> bool {
        let text = match () {
            _ if self.cancelled => "Stopping the import".to_owned(),
            _ if self.scanning => format!("Importing {} files, still searching", self.done),
            _ => format!("Importing {} of {}", self.done, self.found),
        };
        let cancel = ui
            .add_enabled_ui(!self.cancelled, |ui| {
                theme::tool(ui, theme::Close, false, "Cancel import")
            })
            .inner
            .clicked();
        let known = !self.scanning && self.found > 0;
        theme::progress(
            ui,
            140.0,
            known.then(|| self.done as f32 / self.found as f32),
        );
        ui.colored_label(theme::TEXT, text);
        cancel
    }
}

impl Report {
    pub fn title(&self) -> &'static str {
        match self.summary.stopped {
            None if self.summary.failed > 0 || self.summary.conflicts > 0 => {
                "Import finished with problems"
            }
            None => "Import finished",
            Some(StopReason::Cancelled) => "Import cancelled",
            Some(_) => "Import stopped",
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let s = &self.summary;
        let mut lines = Vec::new();
        let files = |n: u64| if n == 1 { "file" } else { "files" };
        lines.push(format!("{} {} imported", s.imported, files(s.imported)));
        for (n, what) in [
            (s.duplicates, "already in the library"),
            (
                s.conflicts,
                "with the ID of another image but different content. Both are kept and the first is \
                 used, until you decide in the study list",
            ),
            (s.restored, "restored"),
            (s.not_dicom, "not DICOM"),
            (s.failed, "could not be imported"),
        ] {
            if n > 0 {
                lines.push(format!("{n} {} {what}", files(n)));
            }
        }
        match &s.stopped {
            Some(StopReason::DiskFull) => {
                lines.push("The disk is full. Nothing was deleted.".into());
            }
            Some(StopReason::Failed(reason)) => lines.push(reason.clone()),
            _ => {}
        }
        lines
    }

    /// For the form.
    pub fn take_others(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.others.paths)
    }

    /// `lift` is the height of the card of the tour, which it must not cover.
    pub fn ui(&mut self, ctx: &egui::Context, lift: f32) -> Option<Wish> {
        let mut wish = None;
        egui::Window::new("import-report")
            .title_bar(false)
            .resizable(false)
            .anchor(Align2::RIGHT_BOTTOM, [-12.0, -40.0 - lift])
            .fixed_size([380.0, 300.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(self.title());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::tool(ui, theme::Close, false, "Close import summary").clicked() {
                            wish = Some(Wish::Close);
                        }
                    });
                });
                for line in self.lines() {
                    ui.label(line);
                }
                if let Some(text) = self.others.text() {
                    ui.add_space(4.0);
                    ui.label(format!(
                        "Left out: {text}. They do not say whose they are, so somebody has to."
                    ));
                    if ui.button("Say whose they are\u{2026}").clicked() {
                        wish = Some(Wish::Form(self.take_others()));
                    }
                }
                if self.issues.is_empty() {
                    return;
                }
                ui.separator();
                let row = 2.0 * 15.0 + 6.0;
                egui::ScrollArea::vertical()
                    .max_height(150.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, row, self.issues.len(), |ui, visible| {
                        for issue in &self.issues[visible] {
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), row),
                                egui::Sense::hover(),
                            );
                            let name = issue.path.file_name().unwrap_or(issue.path.as_os_str());
                            let name = name.to_string_lossy();
                            let name =
                                theme::line(ui, name, theme::SMALL, theme::TEXT, rect.width());
                            let why = issue.problem.to_string();
                            let why = theme::line(ui, why, theme::SMALL, theme::DIM, rect.width());
                            let at = rect.min + egui::vec2(0.0, 2.0);
                            ui.painter().galley(at, name, theme::TEXT);
                            ui.painter()
                                .galley(at + egui::vec2(0.0, 15.0), why, theme::DIM);
                            response.on_hover_text(issue.path.to_string_lossy());
                        }
                    });
            });
        wish
    }
}
