//! Deleting studies and series. The only way to it leads through a question that names what
//! goes, and it is asked again when that has changed meanwhile.

use super::autoclean::Candidate;
use super::dialog::{Asked, Dialog, choose, close, lines};
use super::settings::Clean;
use super::work::Done;
use super::{Browser, BrowserContext, Request, words};
use crate::theme;
use eframe::egui::{self, Ui};
use viewer_library::{DeleteReport, Error, Library, SeriesId, SeriesRow, StudyId, StudyRow};

/// What a dialog is about, as it is in the library now.
#[derive(Clone, PartialEq)]
pub struct Facts {
    pub studies: Vec<StudyRow>,
    /// Only these series of the study. Empty for all of it.
    pub series: Vec<SeriesRow>,
}

impl Facts {
    pub fn read(
        library: &Library,
        studies: &[StudyId],
        series: &[SeriesId],
    ) -> Result<Self, Error> {
        let mut rows = Vec::with_capacity(studies.len());
        for study in studies {
            // One that is gone need not be deleted.
            rows.extend(library.study(*study)?);
        }
        let mut chosen = Vec::new();
        if !series.is_empty() {
            for study in studies {
                chosen.extend(library.series(*study)?);
            }
            chosen.retain(|s| series.contains(&s.id));
        }
        Ok(Self {
            studies: rows,
            series: chosen,
        })
    }

    /// The same things with the same contents, so that what the user has confirmed is right.
    fn same(&self, now: &Self) -> bool {
        let study = |s: &StudyRow| (s.id, s.image_count, s.conflict_count, s.locked);
        let series = |s: &SeriesRow| (s.id, s.image_count);
        self.studies
            .iter()
            .map(study)
            .eq(now.studies.iter().map(study))
            && self
                .series
                .iter()
                .map(series)
                .eq(now.series.iter().map(series))
    }

    fn is_empty(&self, of_series: bool) -> bool {
        if of_series {
            self.series.is_empty()
        } else {
            self.studies.is_empty()
        }
    }

    /// Such as "2 studies with 40 images".
    fn what(&self) -> String {
        let (things, frames, files) = if self.series.is_empty() {
            let sum = |n: fn(&StudyRow) -> u32| self.studies.iter().map(|s| u64::from(n(s))).sum();
            (
                words::studies(self.studies.len()),
                sum(|s| s.frame_count),
                sum(|s| s.image_count),
            )
        } else {
            let sum = |n: fn(&SeriesRow) -> u32| self.series.iter().map(|s| u64::from(n(s))).sum();
            (
                words::count(self.series.len() as u64, "series", "series"),
                sum(|s| s.frame_count),
                sum(|s| s.image_count),
            )
        };
        format!("{things} with {}", words::images(frames, files))
    }
}

pub struct DeleteDialog {
    /// Not empty when only some series of the study are meant.
    series: Vec<SeriesId>,
    /// `None` while they are being read.
    pub facts: Option<Result<Facts, String>>,
    /// Asked for the second time.
    changed: bool,
    focused: bool,
}

/// What is to be deleted, after the user has confirmed it.
enum Confirmed {
    Facts(Facts),
    /// From the list of the clean-up, with the rules that found them.
    Clean(Clean, Vec<Candidate>),
}

impl Confirmed {
    fn studies(&self) -> Vec<StudyId> {
        match self {
            Self::Facts(facts) => facts.studies.iter().map(|s| s.id).collect(),
            Self::Clean(_, found) => found.iter().map(|c| c.study.id).collect(),
        }
    }
}

/// First the views of the studies are closed, because Windows does not delete open files.
pub struct Deleting {
    studies: Vec<StudyId>,
    /// `None` once the library is at work.
    waiting: Option<Confirmed>,
    asked_to_close: bool,
}

impl Deleting {
    pub fn has_begun(&self) -> bool {
        self.waiting.is_none()
    }
}

pub enum Outcome {
    Deleted {
        report: DeleteReport,
        /// Series of a study that stays.
        of_series: Option<usize>,
        /// Studies of the clean-up that stay, because something about them has changed.
        skipped: usize,
    },
    /// Nothing was deleted, because it is no longer what the user has confirmed.
    Changed {
        series: Vec<SeriesId>,
        now: Facts,
    },
    Failed(String),
}

impl DeleteDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser, cx: &BrowserContext) -> bool {
        let facts = match &self.facts {
            None => {
                ui.heading("Delete");
                ui.colored_label(theme::DIM, "Counting images");
                ui.add_space(8.0);
                // The focus is still to be given when the question is there.
                return close(ui, &mut false);
            }
            Some(Err(e)) => {
                ui.heading("Nothing can be deleted now");
                ui.colored_label(theme::ERROR, e);
                ui.add_space(8.0);
                return close(ui, &mut self.focused);
            }
            Some(Ok(facts)) => facts,
        };
        if facts.is_empty(!self.series.is_empty()) {
            ui.heading("Nothing to delete");
            ui.label("What was selected is no longer in the library.");
            ui.add_space(8.0);
            return close(ui, &mut self.focused);
        }
        let locked: Vec<&StudyRow> = facts.studies.iter().filter(|s| s.locked).collect();
        if !locked.is_empty() {
            ui.heading("Locked studies cannot be deleted");
            ui.label(match (locked.len(), facts.studies.len()) {
                (1, 1) => "This study is locked. Nothing is deleted.".to_owned(),
                (n, all) => format!("{n} of the {all} selected are locked. Nothing is deleted."),
            });
            lines(ui, "locked", 160.0, &locked, |s| words::study(s));
            ui.label("Unlock them first if they should go, or leave them out of the selection.");
            ui.add_space(8.0);
            return close(ui, &mut self.focused);
        }
        ui.heading(format!("Delete {}?", facts.what()));
        if self.changed {
            let text = "Something was added or changed after the last question. Nothing was \
                        deleted yet. These are the numbers now.";
            ui.colored_label(theme::WARN, text);
        }
        if facts.series.is_empty() {
            lines(ui, "studies", 200.0, &facts.studies, |s| {
                let images = words::images(s.frame_count.into(), s.image_count.into());
                format!("{}: {images}", words::study(s))
            });
        } else {
            for study in &facts.studies {
                ui.label(format!("Of the study {}", words::study(study)));
            }
            lines(ui, "series", 200.0, &facts.series, |s| {
                let images = words::images(s.frame_count.into(), s.image_count.into());
                format!("{}: {images}", words::series(s))
            });
        }
        ui.label(
            "The copies in the library are deleted for good, not moved to a recycle bin. \
             Files outside the library folder are not touched.",
        );
        let conflicts: u64 = facts
            .studies
            .iter()
            .map(|s| u64::from(s.conflict_count))
            .sum();
        if conflicts > 0 {
            ui.colored_label(
                theme::WARN,
                match conflicts {
                    1 => {
                        "1 file waits for a decision here. It is deleted with its image.".to_owned()
                    }
                    n => format!("{n} files wait for a decision here. They are deleted as well."),
                },
            );
        }
        let merged: u32 = facts.studies.iter().map(|s| s.merged_count).sum();
        if merged > 0 && facts.series.is_empty() {
            let text = "Studies that were merged into these are deleted with them. To keep one, \
                        take it out before, with Merged Studies\u{2026}";
            ui.colored_label(theme::WARN, text);
        }
        let open = facts
            .studies
            .iter()
            .filter(|s| cx.open_studies.contains(&s.id));
        match open.count() {
            0 => {}
            _ if facts.studies.len() == 1 => {
                ui.label("The study is open. It is closed first.");
            }
            1 => {
                ui.label("One of them is open. It is closed first.");
            }
            n => {
                ui.label(format!("{n} of them are open. They are closed first."));
            }
        }
        if cx.importing.is_some() {
            let text = "An import is running. Images of the same studies that it finds later \
                        are added again.";
            ui.colored_label(theme::WARN, text);
        }
        ui.add_space(8.0);
        let yes = match facts.series.len() {
            0 => format!("Delete {}", words::studies(facts.studies.len())),
            n => format!("Delete {}", words::count(n as u64, "series", "series")),
        };
        match choose(ui, &yes, list.deleting.is_none(), true, &mut self.focused) {
            Asked::Yes => {
                list.delete(Confirmed::Facts(facts.clone()));
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }
}

impl Browser {
    /// Asks whether to delete the selected studies.
    pub fn ask_delete(&mut self) {
        let studies = self.selected();
        if !studies.is_empty() && self.deleting.is_none() {
            self.ask_about(studies, Vec::new());
        }
    }

    pub(super) fn ask_delete_series(&mut self) {
        let series: Vec<SeriesId> = self.series_selected.iter().copied().collect();
        if let Some((study, _)) = self.preview
            && !series.is_empty()
            && self.deleting.is_none()
        {
            self.ask_about(vec![study], series);
        }
    }

    fn ask_about(&mut self, studies: Vec<StudyId>, series: Vec<SeriesId>) {
        self.read_facts(studies, series.clone());
        self.dialog = Some(Dialog::Delete(DeleteDialog {
            series,
            facts: None,
            changed: false,
            focused: false,
        }));
    }

    /// Reads what a dialog is about.
    pub(super) fn read_facts(&mut self, studies: Vec<StudyId>, series: Vec<SeriesId>) {
        let ticket = self.next_ticket();
        self.long(move |library| Done::Facts {
            ticket,
            result: Facts::read(library, &studies, &series).map_err(|e| e.to_string()),
        });
    }

    /// The answer "yes" to an open question about deleting.
    pub fn confirm_delete(&mut self) -> Result<(), String> {
        let Some(Dialog::Delete(DeleteDialog {
            facts: Some(Ok(facts)),
            ..
        })) = &self.dialog
        else {
            return Err("there is no question about deleting".into());
        };
        let facts = facts.clone();
        self.dialog = None;
        self.delete(Confirmed::Facts(facts));
        Ok(())
    }

    pub(super) fn delete_found(&mut self, rules: Clean, found: Vec<Candidate>) {
        self.delete(Confirmed::Clean(rules, found));
    }

    fn delete(&mut self, what: Confirmed) {
        if self.deleting.is_none() {
            self.deleting = Some(Deleting {
                studies: what.studies(),
                waiting: Some(what),
                asked_to_close: false,
            });
        }
    }

    /// Or their files are being replaced: then a window would miss them.
    pub fn deletes(&self, study: StudyId) -> bool {
        let deleting = self.deleting.as_ref();
        deleting.is_some_and(|d| d.studies.contains(&study)) || self.packs(study)
    }

    /// The user wants to keep it open, so nothing is done that needs it closed.
    pub fn study_stays(&mut self, study: StudyId) {
        let waits = |d: &Deleting| d.waiting.is_some() && d.studies.contains(&study);
        if self.deleting.as_ref().is_some_and(waits) {
            self.deleting = None;
            self.say("Nothing was deleted, because a study stays open.", false);
        }
        self.pack_without(study);
    }

    pub(super) fn go_on_deleting(&mut self, ctx: &egui::Context, cx: &mut BrowserContext) {
        let Some(deleting) = &mut self.deleting else {
            return;
        };
        if deleting.waiting.is_none() {
            return;
        }
        if cx.merges_asked {
            ctx.request_repaint();
            return;
        }
        let open: Vec<StudyId> = cx
            .open_studies
            .iter()
            .copied()
            .filter(|s| deleting.studies.contains(s))
            .collect();
        if !open.is_empty() {
            if !std::mem::replace(&mut deleting.asked_to_close, true) {
                cx.requests.push(Request::CloseStudies(open));
            }
            ctx.request_repaint();
            return;
        }
        if let Some(what) = deleting.waiting.take() {
            self.change(move |library| Done::Deleted(work(library, what)));
        }
    }

    pub(super) fn deleted(&mut self, outcome: Outcome) {
        self.deleting = None;
        match outcome {
            Outcome::Deleted {
                report,
                of_series,
                skipped,
            } => {
                for text in summary(&report, of_series, skipped) {
                    self.say(text, false);
                }
            }
            Outcome::Changed { series, now } => {
                // Not over another dialog that was opened meanwhile.
                if self.dialog.is_none() {
                    self.dialog = Some(Dialog::Delete(DeleteDialog {
                        series,
                        facts: Some(Ok(now)),
                        changed: true,
                        focused: false,
                    }));
                } else {
                    let text = "Nothing was deleted, because the studies have changed.";
                    self.say(text, true);
                }
            }
            Outcome::Failed(e) => {
                let text = format!("Deleting did not work: {e}. The list shows what is left.");
                self.say(text, true);
            }
        }
        self.refresh();
    }
}

/// Runs on its own thread.
fn work(library: &Library, what: Confirmed) -> Outcome {
    let failed = |e: Error| Outcome::Failed(e.to_string());
    match what {
        Confirmed::Facts(facts) => {
            let studies: Vec<StudyId> = facts.studies.iter().map(|s| s.id).collect();
            let series: Vec<SeriesId> = facts.series.iter().map(|s| s.id).collect();
            // The user confirmed these numbers. An import may have added images since.
            let now = match Facts::read(library, &studies, &series) {
                Ok(now) => now,
                Err(e) => return failed(e),
            };
            if !facts.same(&now) {
                return Outcome::Changed { series, now };
            }
            let result = if series.is_empty() {
                library.delete_studies(&studies)
            } else {
                library.delete_series(&series)
            };
            match result {
                Ok(report) => Outcome::Deleted {
                    of_series: (!series.is_empty() && report.studies == 0).then_some(series.len()),
                    report,
                    skipped: 0,
                },
                Err(e) => failed(e),
            }
        }
        Confirmed::Clean(rules, found) => {
            // Only what the rules still find. One may have been opened, locked or commented.
            let now = match library.propose_autoclean(&rules.policy()) {
                Ok(now) => now,
                Err(e) => return failed(e),
            };
            let still = |c: &&Candidate| {
                now.iter()
                    .any(|n| (n.study, n.bytes, n.last_used) == (c.study.id, c.bytes, c.last_used))
            };
            let studies: Vec<StudyId> = found.iter().filter(still).map(|c| c.study.id).collect();
            match library.apply_autoclean(&studies) {
                Ok(done) => Outcome::Deleted {
                    report: done.deleted,
                    of_series: None,
                    skipped: found.len() - studies.len() + done.skipped.len(),
                },
                Err(e) => failed(e),
            }
        }
    }
}

fn summary(report: &DeleteReport, of_series: Option<usize>, skipped: usize) -> Vec<String> {
    let what = match of_series {
        Some(n) => words::count(n as u64, "series", "series"),
        None => words::studies(report.studies as usize),
    };
    let files = words::count(report.images.into(), "file", "files");
    let mut texts = vec![format!("Deleted {what} with {files}.")];
    if report.files_pending > 0 {
        let files = words::count(report.files_pending.into(), "file is", "files are");
        texts.push(format!(
            "{files} in use and still on the disk. The library tries again later."
        ));
    }
    if report.files_left > 0 {
        let files = words::count(report.files_left.into(), "file", "files");
        texts.push(format!("Not touched: {files} outside the library folder."));
    }
    if skipped > 0 {
        let kept = words::count(skipped as u64, "study was", "studies were");
        texts.push(format!(
            "{kept} kept, as something has changed since the list was made."
        ));
    }
    texts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_says_what_is_still_on_the_disk() {
        let report = DeleteReport {
            studies: 2,
            images: 9,
            files_removed: 5,
            files_pending: 1,
            files_left: 3,
        };
        assert_eq!(
            summary(&report, None, 1),
            [
                "Deleted 2 studies with 9 files.",
                "1 file is in use and still on the disk. The library tries again later.",
                "Not touched: 3 files outside the library folder.",
                "1 study was kept, as something has changed since the list was made.",
            ]
        );
        assert_eq!(
            summary(&DeleteReport::default(), Some(1), 0),
            ["Deleted 1 series with 0 files."]
        );
    }
}
