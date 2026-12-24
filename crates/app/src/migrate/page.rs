//! The tab.

use super::work::{Line, Looked, Outcome, Purpose};
use super::{Migrate, State, words};
use crate::browser;
use crate::feature::FeatureContext;
use crate::pacs::widgets::{
    Answered, Column, button, header, hint, main_button, page, places, question, row, row_width,
    title, warn,
};
use crate::theme;
use eframe::egui::{Color32, Frame, RichText, ScrollArea, Sense, Ui};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use viewer_migrate::{IssueKind, Phase};

const NUMBERS: [Column; 2] = [
    Column::new("What", 260.0, 1.0),
    Column::number("Number", 90.0),
];
const PLANS: [Column; 3] = [
    Column::new("Album in Horos", 160.0, 0.6),
    Column::number("Studies", 70.0),
    Column::new("Becomes", 260.0, 1.4),
];
const TALLIES: [Column; 7] = [
    Column::new("What", 190.0, 1.0),
    Column::number("In Horos", 80.0),
    Column::number("New", 70.0),
    Column::number("Here already", 95.0),
    Column::number("Other here", 90.0),
    Column::number("Not possible", 95.0),
    Column::number("Not done", 80.0),
];
const LINES: [Column; 2] = [
    Column::new("What", 250.0, 0.6),
    Column::new("Study or file", 260.0, 1.0),
];
const RULES: [Column; 2] = [
    Column::new("Smart album in Horos", 160.0, 0.4),
    Column::new("Its rule", 300.0, 1.6),
];

type Cells = Vec<(String, Color32)>;

/// A table that grows to this height and then scrolls.
fn table(ui: &mut Ui, id: &str, columns: &[Column], height: f32, rows: &[Cells]) {
    Frame::new().fill(theme::WELL).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let places = places(columns, ui.max_rect().left(), row_width(ui));
        header(ui, columns, &places, None);
        ScrollArea::vertical()
            .id_salt(id)
            .max_height(height)
            .auto_shrink([false, true])
            .show_rows(ui, theme::ROW, rows.len(), |ui, visible| {
                for cells in &rows[visible] {
                    row(ui, columns, &places, cells, false, Sense::hover());
                }
            });
    });
}

fn numbers(ui: &mut Ui, id: &str, all: &[(&'static str, u64)]) {
    let line = |(name, n): &(&'static str, u64)| -> Cells {
        vec![
            ((*name).to_owned(), theme::TEXT),
            (n.to_string(), theme::TEXT),
        ]
    };
    let rows: Vec<Cells> = all.iter().map(line).collect();
    table(ui, id, &NUMBERS, 400.0, &rows);
}

fn lines(ui: &mut Ui, id: &str, all: &[Line], omitted: u64) {
    if all.is_empty() {
        return;
    }
    title(ui, "To look at");
    // Only those in sight are made, there can be very many.
    Frame::new().fill(theme::WELL).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let places = places(&LINES, ui.max_rect().left(), row_width(ui));
        header(ui, &LINES, &places, None);
        ScrollArea::vertical()
            .id_salt(id)
            .max_height(240.0)
            .auto_shrink([false, true])
            .show_rows(ui, theme::ROW, all.len(), |ui, visible| {
                for line in &all[visible] {
                    let cells = [
                        (line.what.clone(), theme::WARN),
                        (line.about.clone(), theme::TEXT),
                    ];
                    row(ui, &LINES, &places, &cells, false, Sense::hover());
                }
            });
    });
    if omitted > 0 {
        hint(ui, &format!("and {omitted} more"));
    }
}

/// What everybody should know who gives a program the only copy of their images.
fn assurance(ui: &mut Ui) {
    Frame::new()
        .fill(theme::WELL)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let text = "The Horos folder is only read. Nothing in it is changed, moved or deleted.";
            ui.label(RichText::new(text).strong().color(theme::ACCENT));
            ui.label(
                "Images are copied into the library of this viewer. What the library has already \
                 stays as it is, so the same folder can be taken over again at any time.",
            );
        });
}

impl Migrate {
    pub(super) fn page(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        page(ui, cx.own_window, |ui| {
            ScrollArea::vertical()
                .id_salt("migrate-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new().inner_margin(14).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 7.0;
                        self.content(ui, cx);
                    });
                });
        });
    }

    fn content(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        title(ui, "Take over a Horos database");
        if !matches!(self.state, State::Done(_)) {
            assurance(ui);
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        match &self.state {
            State::Choose => self.choose(ui),
            State::InUse(_) => self.in_use(ui, cx),
            State::Working(_) => self.working(ui),
            State::Ready(looked) => {
                let looked = Arc::clone(looked);
                self.ready(ui, &looked, cx);
            }
            State::Done(outcome) => {
                let outcome = Arc::clone(outcome);
                self.done(ui, &outcome);
            }
        }
        if matches!(self.state, State::Choose | State::Done(_)) && !self.rules.is_empty() {
            ui.add_space(6.0);
            title(ui, "Rules of smart albums, as they were in Horos");
            let line = |(name, rule): &(String, String)| -> Cells {
                vec![(name.clone(), theme::TEXT), (rule.clone(), theme::DIM)]
            };
            let rows: Vec<Cells> = self.rules.iter().map(line).collect();
            table(ui, "migrate-rules", &RULES, 170.0, &rows);
        }
    }

    fn choose(&mut self, ui: &mut Ui) {
        ui.label(
            "Choose the folder \"Horos Data\" of the Mac: on a disk that is connected to this \
             computer, in a shared folder, or a copy. Quit Horos first.",
        );
        if main_button(ui, "Choose the Horos folder…", !self.picking).clicked() {
            self.wants = Some(Purpose::Horos);
        }
    }

    fn in_use(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        let State::InUse(signs) = &self.state else {
            return;
        };
        ui.label(RichText::new(words::place(self.folder())).monospace());
        for sign in signs {
            ui.label(words::sign(*sign));
        }
        let text = "Horos may be running, or has not ended properly. If it writes while the \
                    database is read, some of the newest things can be missing here. Quit Horos \
                    on every Mac that uses this folder.";
        match question(ui, text, "Horos is closed, go on") {
            Answered::Yes => self.is_closed(cx),
            Answered::No => self.again(),
            Answered::NotYet => {}
        }
    }

    fn working(&mut self, ui: &mut Ui) {
        let State::Working(working) = &self.state else {
            return;
        };
        ui.label(RichText::new(words::place(self.folder())).monospace());
        let stopping = working.cancel.load(Ordering::Relaxed);
        ui.horizontal(|ui| {
            theme::progress(ui, 260.0, working.part());
            ui.label(match working.progress {
                _ if stopping => "Stopping".into(),
                None => "Reading the database".into(),
                Some(p) if p.total > 0 && p.phase != Phase::Annotations => {
                    format!("{}: {} of {}", words::phase(p.phase), p.done, p.total)
                }
                Some(p) => words::phase(p.phase).to_owned(),
            });
            if button(ui, "Cancel", !stopping).clicked() {
                working.cancel.store(true, Ordering::Relaxed);
            }
        });
        if working.taking {
            hint(
                ui,
                "What was taken over until then stays when you cancel. The tab can be closed; \
                 the result will be shown at the end.",
            );
        }
    }

    fn ready(&mut self, ui: &mut Ui, looked: &Looked, cx: &FeatureContext) {
        let p = &looked.preview;
        ui.label(RichText::new(words::place(looked.source.folder())).monospace());
        let there = p.files.not_done;
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "{}, {} of {} in the database are there, {}.",
                browser::count(p.studies, "study", "studies"),
                there,
                browser::count(p.files.found, "file", "files"),
                browser::size(p.bytes)
            ));
            ui.label(format!(
                "Free on the disk of the library: {}.",
                browser::size(p.free_bytes)
            ));
        });
        if p.bytes >= p.free_bytes {
            warn(
                ui,
                "There may not be enough room. Only what the library has already needs none.",
            );
        }
        let elsewhere = p.issues.list.iter();
        if let Some(issue) = elsewhere
            .into_iter()
            .find(|i| i.kind == IssueKind::DataElsewhere)
        {
            let path = issue.text.as_deref().unwrap_or_default();
            let text =
                format!("Horos kept the images in another folder. On the Mac it was: {path}");
            warn(ui, &text);
            if button(ui, "Choose the folder with the images…", !self.picking).clicked() {
                self.wants = Some(Purpose::Images);
            }
        }
        let some = there > 0;
        ui.horizontal(|ui| {
            if main_button(ui, "Take over", some).clicked() {
                self.start(cx);
            }
            if button(ui, "Choose another folder…", !self.picking).clicked() {
                self.wants = Some(Purpose::Horos);
            }
        });
        if !some {
            warn(ui, "None of the images are in this folder.");
        }
        if !p.albums.is_empty() {
            title(ui, "Albums");
            let line = |(name, plan, studies): &(String, _, u64)| -> Cells {
                let (text, color) = words::plan(*plan);
                vec![
                    (name.clone(), theme::TEXT),
                    (studies.to_string(), theme::TEXT),
                    (text, color),
                ]
            };
            let rows: Vec<Cells> = p.albums.iter().map(line).collect();
            table(ui, "migrate-plans", &PLANS, 220.0, &rows);
        }
        let columns = if ui.available_width() > 760.0 { 2 } else { 1 };
        ui.columns(columns, |c| {
            title(&mut c[0], "Will be taken over");
            let mut all = vec![
                ("Studies", p.studies),
                ("Series", p.series),
                ("Files that are there", there),
            ];
            let more = [
                ("Comments on studies", p.study_comments),
                ("Comments on series", p.series_comments),
                ("Further comments, as notes", p.more_comments),
                ("States", p.statuses),
                ("Locks", p.locks),
                ("Key images", p.key_images),
                ("Files with ROIs", p.roi_files),
                ("ROIs that can be shown", p.rois.usable),
                ("Reports, as attachments", p.reports),
            ];
            all.extend(more.into_iter().filter(|m| m.1 > 0));
            numbers(&mut c[0], "migrate-will", &all);
            let last = &mut c[columns - 1];
            let missing = words::files(&p.files);
            let mut left: Vec<_> = missing.into_iter().skip(1).collect();
            left.retain(|(name, _)| *name != "Not done");
            left.extend(p.not_taken.iter().map(|(w, n)| (words::not_taken(*w), *n)));
            left.extend(words::lost_rois(&p.rois));
            left.extend(words::strays(&p.strays));
            title(last, "Will not be taken over");
            if left.is_empty() {
                last.label("Nothing is left out.");
            } else {
                numbers(last, "migrate-will-not", &left);
            }
        });
        lines(ui, "migrate-found", &looked.lines, p.issues.omitted);
    }

    fn done(&mut self, ui: &mut Ui, outcome: &Outcome) {
        let r = &outcome.report;
        let (text, color) = words::state(r);
        ui.label(RichText::new(text).size(14.0).color(color));
        ui.label(RichText::new(words::place(&outcome.folder)).monospace());
        if r.source_unchanged {
            hint(ui, "The Horos database is the same as before.");
        } else {
            warn(
                ui,
                "The Horos database changed during the import, but not by this program. Is Horos \
                 running? Quit it and take the folder over again.",
            );
        }
        self.saving_ui(ui);
        let columns = if ui.available_width() > 900.0 { 2 } else { 1 };
        ui.columns(columns, |c| {
            title(&mut c[0], "Files");
            numbers(&mut c[0], "migrate-files", &words::files(&r.files));
            let last = &mut c[columns - 1];
            let mut left: Vec<_> = words::rois(&r.rois);
            left.extend(r.not_taken.iter().map(|(w, n)| (words::not_taken(*w), *n)));
            left.extend(words::strays(&r.strays));
            title(last, "ROIs, and what stays in Horos only");
            if left.is_empty() {
                last.label("Nothing.");
            } else {
                numbers(last, "migrate-left", &left);
            }
        });
        title(ui, "Everything else");
        let tallies = words::tallies(r);
        let line = |(name, t): &(&'static str, &viewer_migrate::Tally)| -> Cells {
            let bad = t.failed + t.without_target;
            let cell = |n: u64, warn: bool| {
                let color = match (n, warn) {
                    (0, _) => theme::DIM,
                    (_, true) => theme::WARN,
                    _ => theme::TEXT,
                };
                (n.to_string(), color)
            };
            vec![
                ((*name).to_owned(), theme::TEXT),
                cell(t.found, false),
                cell(t.taken, false),
                cell(t.present, false),
                cell(t.kept, true),
                cell(bad, true),
                cell(t.not_done, true),
            ]
        };
        let rows: Vec<Cells> = tallies.iter().map(line).collect();
        table(ui, "migrate-tallies", &TALLIES, 300.0, &rows);
        if !r.albums.is_empty() {
            title(ui, "Albums");
            let line = |a: &viewer_migrate::AlbumResult| -> Cells {
                let studies = a.studies.taken + a.studies.present;
                vec![
                    (a.name.clone(), theme::TEXT),
                    (studies.to_string(), theme::TEXT),
                    (words::outcome(&a.outcome), theme::TEXT),
                ]
            };
            let rows: Vec<Cells> = r.albums.iter().map(line).collect();
            table(ui, "migrate-albums", &PLANS, 220.0, &rows);
        }
        lines(ui, "migrate-issues", &outcome.lines, r.issues.omitted);
    }

    fn saving_ui(&mut self, ui: &mut Ui) {
        if self.asks_save {
            let text = "The report names patients, files and comments. Keep it as safe as the \
                        images, and do not send it to anybody who may not see them.";
            match question(ui, text, "Save it all the same…") {
                Answered::Yes => {
                    self.asks_save = false;
                    self.wants = Some(Purpose::Report);
                }
                Answered::No => self.asks_save = false,
                Answered::NotYet => {}
            }
        } else {
            ui.horizontal(|ui| {
                let free = !self.saving && !self.picking;
                if button(ui, "Save the report…", free).clicked() {
                    self.asks_save = true;
                }
                if button(ui, "Take over another folder…", free).clicked() {
                    self.again();
                }
            });
        }
        match &self.saved {
            Some(Ok(path)) => hint(ui, &format!("Saved: {}", words::place(path))),
            Some(Err(why)) => {
                ui.colored_label(theme::ERROR, why);
            }
            None => {}
        }
    }
}
