//! The tab with what is on its way, what is to be sent, and the activity log.

use super::retrieve::Retrieves;
use super::widgets::{
    Answered, Column, button, count, header, hint, page, places, question, row, row_width, time,
    title,
};
use super::{Answer, Common};
use crate::feature::FeatureContext;
use crate::theme;
use eframe::egui::{self, Align, Color32, Layout, ScrollArea, Sense, Ui};
use viewer_pacs::{
    Activity, ActivityKind, ActivityResult, FileState, JobCounts, JobId, SendFile, SendJob,
};

/// Lines of the activity log that are read.
const LOG: u32 = 1000;

#[derive(Default)]
pub struct Transfers {
    pub jobs: Vec<SendJob>,
    jobs_known: bool,
    jobs_asked: bool,
    pub activity: Vec<Activity>,
    /// Set when the log was read and has not changed since.
    activity_fresh: bool,
    activity_asked: bool,
    /// The job whose files are listed.
    pub open: Option<JobId>,
    pub files: Vec<SendFile>,
    /// The user has to say yes to cancelling this one.
    pub cancels: Option<JobId>,
}

const JOBS: [Column; 5] = [
    Column::new("Started", 130.0, 0.0),
    Column::new("To", 100.0, 0.5),
    Column::new("Files", 90.0, 0.0),
    Column::new("State", 240.0, 2.0),
    Column::new("Started by", 90.0, 0.0),
];

const LOG_COLUMNS: [Column; 5] = [
    Column::new("Time", 130.0, 0.0),
    Column::new("What", 130.0, 0.2),
    Column::new("Node", 110.0, 0.5),
    Column::new("Result", 90.0, 0.0),
    Column::new("Details", 240.0, 2.0),
];

const FILES: [Column; 4] = [
    Column::number("File", 60.0),
    Column::new("State", 130.0, 0.0),
    Column::number("Attempts", 70.0),
    Column::new("Problem", 240.0, 1.0),
];

/// Only a job whose files were all accepted is "sent".
pub fn job_text(job: &SendJob) -> (String, Color32) {
    let c: &JobCounts = &job.counts;
    let part = format!("{} of {}", c.sent, c.total());
    if c.total() > 0 && c.is_complete() {
        return ("Sent".into(), theme::ACCENT);
    }
    if !c.is_finished() {
        return match (job.problem, job.next_attempt) {
            (Some(why), Some(at)) => (
                format!("{part} sent. Tries again at {}: {why}", time(at)),
                theme::WARN,
            ),
            (Some(why), None) => (format!("{part} sent. Tries again: {why}"), theme::WARN),
            (None, Some(at)) if at > chrono::Utc::now().timestamp() => (
                format!("Waits until {}, {part} sent", time(at)),
                theme::TEXT,
            ),
            _ => (format!("Sending, {part}"), theme::TEXT),
        };
    }
    let mut text = match c.cancelled {
        0 => format!("Not complete: {part} sent"),
        _ => format!("Cancelled: {part} sent"),
    };
    if c.failed > 0 {
        text += &format!(", {} failed", c.failed);
    }
    if c.missing > 0 {
        text += &format!(", {} no longer in the library", c.missing);
    }
    if let Some(why) = job.problem {
        text += &format!(": {why}");
    }
    let bad = c.failed + c.missing > 0;
    (text, if bad { theme::ERROR } else { theme::DIM })
}

fn kind_text(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::Receive => "Received",
        ActivityKind::Conflict => "Other content",
        ActivityKind::Query => "Search",
        ActivityKind::Retrieve => "Retrieve",
        ActivityKind::Send => "Send",
        ActivityKind::Route => "Sent on by a rule",
        ActivityKind::Test => "Connection test",
        ActivityKind::Answer => "Searched here",
        ActivityKind::Deliver => "Fetched from here",
    }
}

fn result_text(result: ActivityResult) -> (&'static str, Color32) {
    match result {
        ActivityResult::Success => ("Done", theme::TEXT),
        ActivityResult::Partial => ("Partly", theme::WARN),
        ActivityResult::Failed => ("Failed", theme::ERROR),
        ActivityResult::Cancelled => ("Cancelled", theme::DIM),
    }
}

/// The numbers and the reason, without anything that names a patient.
pub fn details(a: &Activity) -> String {
    let c = &a.counts;
    let ok = match a.kind {
        ActivityKind::Answer if c.ok == 0 && a.reason.is_some() => String::new(),
        ActivityKind::Query | ActivityKind::Answer => count(c.ok as usize, "result", "results"),
        ActivityKind::Test => String::new(),
        _ => count(c.ok as usize, "object", "objects"),
    };
    let mut parts = vec![ok];
    for (n, what) in [
        (c.duplicates, "known before"),
        (c.warnings, "with a warning"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {what}"));
        }
    }
    let whole = [
        ActivityKind::Query,
        ActivityKind::Answer,
        ActivityKind::Test,
    ];
    if c.failed > 0 && !whole.contains(&a.kind) {
        parts.push(format!("{} failed", c.failed));
    }
    parts.extend(a.reason.map(|r| r.to_string()));
    parts.retain(|p| !p.is_empty());
    parts.join(", ")
}

fn file_text(state: FileState) -> (&'static str, Color32) {
    match state {
        FileState::Waiting => ("Waiting", theme::TEXT),
        FileState::Sent => ("Sent", theme::ACCENT),
        FileState::Failed => ("Failed", theme::ERROR),
        FileState::Missing => ("Not in the library", theme::ERROR),
        FileState::Cancelled => ("Cancelled", theme::DIM),
    }
}

impl Transfers {
    /// Something has changed; reads it again when it is needed.
    pub fn changed(&mut self, jobs: bool, activity: bool, common: &Common) {
        self.activity_fresh &= !activity;
        if jobs {
            self.read_jobs(common);
        }
    }

    pub fn read_jobs(&mut self, common: &Common) {
        if std::mem::replace(&mut self.jobs_asked, true) {
            // The answer on its way may be too old already.
            self.jobs_known = false;
            return;
        }
        self.jobs_known = true;
        let open = self.open;
        common.link.ask(move |service, post| {
            match service.send_jobs() {
                Ok(jobs) => post.send(Answer::Jobs(jobs)),
                Err(e) => post.send(Answer::Trouble(e.to_string())),
            }
            if let Some(job) = open
                && let Ok(files) = service.send_job_files(job)
            {
                post.send(Answer::Files(job, files));
            }
        });
    }

    pub fn jobs_arrived(&mut self, jobs: Vec<SendJob>, common: &Common) {
        self.jobs = jobs;
        self.jobs_asked = false;
        if !self.jobs_known {
            self.read_jobs(common);
        }
        if let Some(open) = self.open
            && !self.jobs.iter().any(|j| j.id == open)
        {
            self.open = None;
        }
    }

    pub fn files_arrived(&mut self, job: JobId, files: Vec<SendFile>) {
        if self.open == Some(job) {
            self.files = files;
        }
    }

    pub fn activity_arrived(&mut self, mut activity: Vec<Activity>) {
        // By the time that is shown: receiving goes on in one entry for a while.
        activity.sort_by_key(|a| std::cmp::Reverse((a.until, a.id)));
        self.activity = activity;
        self.activity_asked = false;
    }

    pub fn settled(&self) -> bool {
        // The log is only read while it is drawn.
        self.jobs_known && !self.jobs_asked && !self.activity_asked
    }

    /// Files sent and all files of the jobs that are not finished.
    pub fn sending(&self) -> Option<(u32, u32)> {
        let jobs = self.jobs.iter().filter(|j| !j.counts.is_finished());
        let sums = jobs.map(|j| (j.counts.sent, j.counts.total()));
        sums.reduce(|a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// Lists the files of a job, or closes the list.
    pub fn show_files(&mut self, job: JobId, common: &Common) {
        self.files.clear();
        self.open = (self.open != Some(job)).then_some(job);
        if self.open.is_some() {
            common.link.ask(move |service, post| {
                if let Ok(files) = service.send_job_files(job) {
                    post.send(Answer::Files(job, files));
                }
            });
        }
    }

    pub fn retry(&mut self, job: JobId, common: &Common) {
        common.change("The files cannot be sent again", move |s| {
            s.retry_send_job(job)
        });
    }

    pub fn cancel(&mut self, job: JobId, common: &Common) {
        self.cancels = None;
        common.change("The job cannot be cancelled", move |s| {
            s.cancel_send_job(job)
        });
    }

    pub fn clear(&mut self, common: &Common) {
        common.change("The list cannot be cleared", |s| {
            s.clear_finished_send_jobs()
        });
        self.read_jobs(common);
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        common: &Common,
        retrieves: &mut Retrieves,
        cx: &mut FeatureContext,
    ) {
        if !self.activity_fresh && !self.activity_asked {
            (self.activity_fresh, self.activity_asked) = (true, true);
            common
                .link
                .ask(|service, post| match service.activity(LOG) {
                    Ok(activity) => post.send(Answer::Activity(activity)),
                    Err(e) => {
                        post.send(Answer::Activity(Vec::new()));
                        post.send(Answer::Trouble(e.to_string()));
                    }
                });
        }
        let height = ui.available_height();
        egui::Panel::top("transfers-retrieve")
            .frame(theme::bar(cx.own_window).inner_margin(10))
            .exact_size((height * 0.24).max(96.0))
            .show_separator_line(true)
            .show(ui, |ui| retrieving(ui, retrieves));
        egui::Panel::bottom("transfers-activity")
            .frame(theme::bar(cx.own_window).inner_margin(10))
            .exact_size((height * 0.36).max(120.0))
            .show_separator_line(true)
            .show(ui, |ui| self.log(ui));
        page(ui, cx.own_window, |ui| {
            egui::Frame::new()
                .inner_margin(10)
                .show(ui, |ui| self.sending_ui(ui, common));
        });
    }

    fn sending_ui(&mut self, ui: &mut Ui, common: &Common) {
        let chosen = self.jobs.iter().find(|j| Some(j.id) == self.open).cloned();
        ui.horizontal(|ui| {
            title(ui, "Sending");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let finished = self.jobs.iter().any(|j| j.counts.is_finished());
                if button(ui, "Clear finished", finished).clicked() {
                    self.clear(common);
                }
                let counts = chosen.as_ref().map(|j| j.counts);
                let waits = counts.is_some_and(|c| c.waiting > 0);
                let failed = counts.is_some_and(|c| !c.is_complete());
                if button(ui, "Cancel job", waits).clicked() {
                    self.cancels = self.open;
                }
                if button(ui, "Send the rest now", failed).clicked()
                    && let Some(job) = self.open
                {
                    self.retry(job, common);
                }
            });
        });
        if let Some(job) = self.cancels {
            let text = "Files that have been sent stay on the node. The others are not sent.";
            match question(ui, text, "Cancel this job") {
                Answered::Yes => self.cancel(job, common),
                Answered::No => self.cancels = None,
                Answered::NotYet => {}
            }
        }
        if self.jobs.is_empty() {
            hint(
                ui,
                "Nothing was sent lately. Send studies from the study list.",
            );
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let columns = places(&JOBS, ui.max_rect().left(), row_width(ui));
        header(ui, &JOBS, &columns, None);
        let mut clicked = None;
        let room = match self.open {
            Some(_) => ui.available_height() * 0.45,
            None => ui.available_height(),
        };
        ScrollArea::vertical()
            .id_salt("jobs")
            .max_height(room)
            .auto_shrink([false, self.open.is_some()])
            .show_rows(ui, theme::ROW, self.jobs.len(), |ui, visible| {
                for job in &self.jobs[visible] {
                    let (state, color) = job_text(job);
                    let c = &job.counts;
                    let cells = [
                        (time(job.created), theme::TEXT),
                        (common.node_name(job.node), theme::TEXT),
                        (format!("{} of {}", c.sent, c.total()), theme::TEXT),
                        (state, color),
                        (
                            if job.rule.is_some() { "a rule" } else { "you" }.into(),
                            theme::DIM,
                        ),
                    ];
                    let selected = self.open == Some(job.id);
                    let response = row(ui, &JOBS, &columns, &cells, selected, Sense::click());
                    if response.clicked() {
                        clicked = Some(job.id);
                    }
                }
            });
        if let Some(job) = clicked {
            self.cancels = None;
            self.show_files(job, common);
        }
        if self.open.is_some() {
            ui.add_space(8.0);
            self.file_list(ui);
        }
    }

    fn file_list(&self, ui: &mut Ui) {
        let columns = places(&FILES, ui.max_rect().left(), row_width(ui));
        header(ui, &FILES, &columns, None);
        ScrollArea::vertical()
            .id_salt("job-files")
            .auto_shrink([false, false])
            .show_rows(ui, theme::ROW, self.files.len(), |ui, visible| {
                for n in visible {
                    let f = &self.files[n];
                    let (state, color) = file_text(f.state);
                    let why = f.problem.map_or_else(String::new, |p| p.to_string());
                    let cells = [
                        ((n + 1).to_string(), theme::TEXT),
                        (state.into(), color),
                        (f.attempts.to_string(), theme::TEXT),
                        (why, theme::TEXT),
                    ];
                    row(ui, &FILES, &columns, &cells, false, Sense::hover());
                }
            });
    }

    fn log(&self, ui: &mut Ui) {
        title(ui, "Activity");
        if self.activity.is_empty() {
            hint(ui, "Nothing has happened yet.");
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let columns = places(&LOG_COLUMNS, ui.max_rect().left(), row_width(ui));
        header(ui, &LOG_COLUMNS, &columns, None);
        ScrollArea::vertical()
            .id_salt("activity")
            .auto_shrink([false, false])
            .show_rows(ui, theme::ROW, self.activity.len(), |ui, visible| {
                for a in &self.activity[visible] {
                    let (result, color) = result_text(a.result);
                    let node = a.node.clone().unwrap_or_else(|| "unknown sender".into());
                    let cells = [
                        (time(a.until), theme::TEXT),
                        (kind_text(a.kind).into(), theme::TEXT),
                        (node, theme::TEXT),
                        (result.into(), color),
                        (details(a), theme::TEXT),
                    ];
                    row(ui, &LOG_COLUMNS, &columns, &cells, false, Sense::hover());
                }
            });
    }
}

fn retrieving(ui: &mut Ui, retrieves: &mut Retrieves) {
    ui.horizontal(|ui| {
        title(ui, "Retrieving");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ended = retrieves.active() < retrieves.list.len();
            if button(ui, "Clear ended", ended).clicked() {
                retrieves.clear_ended();
            }
        });
    });
    if retrieves.list.is_empty() {
        hint(ui, "Nothing was retrieved since the start of the program.");
        return;
    }
    let n = retrieves.list.len();
    ScrollArea::vertical()
        .id_salt("retrieves")
        .auto_shrink([false, false])
        .show_rows(ui, theme::CONTROL, n, |ui, visible| {
            for i in visible {
                let r = &mut retrieves.list[n - 1 - i];
                ui.horizontal(|ui| {
                    ui.set_min_height(theme::CONTROL);
                    ui.colored_label(theme::DIM, time(r.started));
                    let what = match r.what.series_instance_uid {
                        Some(_) => "One series",
                        None => "One study",
                    };
                    ui.label(format!("{what} from {}", r.node_name));
                    let (text, bad) = r.text();
                    if r.is_running() {
                        theme::progress(ui, 120.0, r.fraction());
                    }
                    ui.colored_label(if bad { theme::ERROR } else { theme::TEXT }, text);
                    let cancel = r.is_running() && !r.cancelled();
                    if cancel && button(ui, "Cancel", true).clicked() {
                        r.cancel();
                    }
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_pacs::{ActivityCounts, NodeId, Reason};

    #[test]
    fn a_job_is_only_sent_when_every_file_was_accepted() {
        let job = |counts, problem| SendJob {
            id: JobId(1),
            node: NodeId(1),
            rule: None,
            created: 0,
            counts,
            next_attempt: None,
            problem,
        };
        let sent = JobCounts {
            sent: 3,
            ..Default::default()
        };
        assert_eq!(job_text(&job(sent, None)).0, "Sent");
        let changes: [fn(&mut JobCounts); 4] = [
            |c| c.waiting = 1,
            |c| c.failed = 1,
            |c| c.missing = 1,
            |c| c.cancelled = 1,
        ];
        for change in changes {
            let mut counts = sent;
            change(&mut counts);
            let (text, _) = job_text(&job(counts, None));
            assert_ne!(text, "Sent");
            assert!(text.contains("3 of 4"), "{text}");
        }
        assert_ne!(job_text(&job(JobCounts::default(), None)).0, "Sent");
        let failed = JobCounts {
            failed: 2,
            ..Default::default()
        };
        let (text, _) = job_text(&job(failed, Some(Reason::CannotConnect)));
        assert!(text.contains("no connection to the node"), "{text}");
    }

    #[test]
    fn details_have_numbers_and_the_reason() {
        let mut a = Activity {
            id: 1,
            time: 0,
            until: 0,
            node: None,
            kind: ActivityKind::Receive,
            counts: ActivityCounts {
                ok: 5,
                duplicates: 2,
                warnings: 0,
                failed: 1,
            },
            result: ActivityResult::Partial,
            reason: Some(Reason::DiskFull),
        };
        assert_eq!(
            details(&a),
            "5 objects, 2 known before, 1 failed, the disk is full"
        );
        a.kind = ActivityKind::Test;
        a.counts = ActivityCounts::default();
        assert_eq!(details(&a), "the disk is full");
        a.kind = ActivityKind::Answer;
        assert_eq!(details(&a), "the disk is full");
        (a.counts.ok, a.reason) = (2, None);
        assert_eq!(details(&a), "2 results");
    }
}
