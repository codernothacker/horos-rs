//! What runs on other threads: looking at a database, taking it over, writing the report.

use super::words;
use super::{Answer, Order};
use crate::browser;
use crate::tasks::Post;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use viewer_library::{Library, StudyId};
use viewer_migrate::{
    Error, Issue, IssueKind, OpenOptions, Options, Preview, Progress, Records, Report, Source,
    UseSign, migrate, records_dir,
};

/// Why there is no result.
pub enum Stopped {
    InUse(Vec<UseSign>),
    Cancelled,
    /// Without patient data.
    Failed(String),
}

impl From<Error> for Stopped {
    fn from(e: Error) -> Self {
        match e {
            Error::MayBeInUse(signs) => Self::InUse(signs),
            Error::Cancelled => Self::Cancelled,
            e => Self::Failed(format!("The Horos database cannot be read: {e}.")),
        }
    }
}

/// One line of the list of things that did not go as expected. It can name a patient.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub what: String,
    /// The study, the file or what Horos has.
    pub about: String,
}

pub struct Looked {
    pub source: Source,
    pub preview: Preview,
    pub lines: Vec<Line>,
}

pub struct Outcome {
    pub report: Report,
    pub lines: Vec<Line>,
    pub folder: PathBuf,
}

/// Name and rule.
pub type Rules = Vec<(String, String)>;

/// Not more often than anybody can see.
fn tell(post: Post<Answer>) -> impl FnMut(Progress) {
    let mut last: Option<(Instant, _)> = None;
    move |progress| {
        let now = (Instant::now(), progress.phase);
        let quiet = |l: (Instant, _)| l.1 == now.1 && now.0 - l.0 < Duration::from_millis(100);
        if !last.is_some_and(quiet) {
            last = Some(now);
            post.send(Answer::Progress(progress));
        }
    }
}

pub fn look(
    library: &Library,
    order: &Order,
    cancel: &AtomicBool,
    post: Post<Answer>,
) -> Result<Looked, Stopped> {
    let options = OpenOptions {
        horos_is_closed: order.closed,
        data_folder: order.data.clone(),
    };
    let source = Source::open(&order.folder, &records_dir(library), &options)?;
    let preview = source.preview(library, cancel, &mut tell(post))?;
    let lines = lines(library, &preview.issues.list);
    Ok(Looked {
        source,
        preview,
        lines,
    })
}

pub fn take(
    library: &Library,
    source: &Source,
    cancel: &AtomicBool,
    post: Post<Answer>,
) -> Result<Outcome, Stopped> {
    if !source.is_unchanged() {
        let why = "The Horos database has changed since it was looked at. Quit Horos and choose \
                   the folder again.";
        return Err(Stopped::Failed(why.into()));
    }
    let report = migrate(
        source,
        library,
        &Options::default(),
        cancel,
        &mut tell(post),
    )?;
    Ok(Outcome {
        lines: lines(library, &report.issues.list),
        folder: source.folder().to_owned(),
        report,
    })
}

fn lines(library: &Library, issues: &[Issue]) -> Vec<Line> {
    let mut names = HashMap::<StudyId, String>::new();
    let mut name = |id| {
        let find = || library.study(id).ok().flatten();
        let name = names.entry(id);
        name.or_insert_with(|| find().map_or_else(String::new, |s| browser::study_name(&s)))
            .clone()
    };
    let line = |i: &Issue| {
        let path = i.path.as_ref().map(|p| p.display().to_string());
        let parts = [path, i.study.map(&mut name), i.text.clone()];
        let parts = parts.into_iter().flatten().filter(|p| !p.is_empty());
        Line {
            what: words::issue(&i.kind, i.count),
            about: parts.collect::<Vec<_>>().join(": ").replace('\n', " "),
        }
    };
    // The first is a question to the user and is asked at another place.
    let listed = issues.iter();
    listed
        .filter(|i| i.kind != IssueKind::DataElsewhere)
        .map(line)
        .collect()
}

/// The rules of smart albums that imports have found so far.
pub fn rules(library: &Library) -> Rules {
    let folder = records_dir(library);
    // Opening it would make it.
    if !folder.is_dir() {
        return Rules::new();
    }
    let albums = Records::open(&folder).and_then(|r| r.albums());
    let albums = albums.unwrap_or_default().into_iter();
    albums.filter_map(|a| Some((a.name, a.rule?))).collect()
}

/// The report as text. It names patients.
pub fn text(outcome: &Outcome) -> String {
    let Outcome {
        report,
        lines,
        folder,
    } = outcome;
    let mut out = String::from("Taken over from Horos\n");
    let mut add = |text: &str| {
        let _ = writeln!(out, "{text}");
    };
    add("This list can name patients. Keep it as safe as their images.\n");
    add(&format!("Folder: {}", folder.display()));
    add(&format!("{}\n", words::state(report).0));
    for (name, number) in words::files(&report.files) {
        add(&format!("{name}: {number}"));
    }
    add("");
    for (name, tally) in words::tallies(report) {
        let parts = words::parts(tally);
        let parts = parts.iter().map(|(what, n)| format!("{what} {n}"));
        let parts = parts.collect::<Vec<_>>().join(", ");
        add(&format!("{name}: {} in Horos. {parts}", tally.found));
    }
    for (name, number) in words::rois(&report.rois) {
        add(&format!("{name}: {number}"));
    }
    add("\nAlbums");
    for album in &report.albums {
        let (studies, what) = (&album.studies, words::outcome(&album.outcome));
        let there = studies.taken + studies.present;
        add(&format!("{}: {what} Studies: {there}", album.name));
        if let Some(rule) = &album.predicate {
            add(&format!("    Rule in Horos: {rule}"));
        }
    }
    add("\nLeft in Horos");
    for (what, number) in &report.not_taken {
        add(&format!("{}: {number}", words::not_taken(*what)));
    }
    for (what, number) in words::strays(&report.strays) {
        add(&format!("{what}: {number}"));
    }
    add("\nTo look at");
    for line in lines {
        add(&format!("{}: {}", line.what, line.about));
    }
    if report.issues.omitted > 0 {
        add(&format!("and {} more", report.issues.omitted));
    }
    out
}

/// Not into the folders of Horos, which stay as they are.
pub fn save(outcome: &Outcome, data: Option<&Path>, path: &Path) -> Result<(), String> {
    let folder = path.parent().and_then(|p| p.canonicalize().ok());
    let folder = folder.ok_or("The folder for the report cannot be opened.")?;
    let of_horos = [Some(outcome.folder.as_path()), data];
    for theirs in of_horos.into_iter().flatten() {
        if theirs.canonicalize().is_ok_and(|f| folder.starts_with(f)) {
            return Err("Nothing is written into the folder of Horos. Choose another one.".into());
        }
    }
    std::fs::write(path, text(outcome))
        .map_err(|e| format!("The report was not saved: {}.", e.kind()))
}

// Dialogs of the system

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Horos,
    /// Where Horos kept the images, when that is another folder.
    Images,
    Report,
}

type Answering = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>;

pub type Dialog = fn(&crate::tasks::Tasks, Purpose, Post<Answer>) -> Result<(), String>;

/// The answer comes as [`Answer::Picked`].
pub fn dialog(
    tasks: &crate::tasks::Tasks,
    purpose: Purpose,
    post: Post<Answer>,
) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let dialog = rfd::AsyncFileDialog::new();
    let answer: Answering = match purpose {
        Purpose::Horos => Box::pin(dialog.set_title("The folder \"Horos Data\"").pick_folder()),
        Purpose::Images => Box::pin(
            dialog
                .set_title("The folder with the images of Horos")
                .pick_folder(),
        ),
        Purpose::Report => Box::pin(
            dialog
                .set_title("Report of the import")
                .set_file_name("horos-import-report.txt")
                .save_file(),
        ),
    };
    tasks.detached("migrate-dialog", move |_| {
        let picked = pollster::block_on(answer);
        let picked = picked.map(|f| f.path().to_owned());
        post.send(Answer::Picked(purpose, picked));
    })
}

/// Ends the count of threads, also when one of them panics.
pub struct Busy(#[allow(dead_code)] pub Arc<()>);
