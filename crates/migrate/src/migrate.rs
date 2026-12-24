use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use unicode_normalization::UnicodeNormalization;
use viewer_dicom_core::DicomFile;
use viewer_library::{
    Album, AlbumId, AlbumKind, Annotation, Filled, ImageId, ImportEvent, ImportMode, ImportOptions,
    ImportSummary, Library, SeriesId, StopReason, StoredFile, StudyFilter, StudyId, StudyNote,
    StudyQuery, StudyRow, StudyStatus, UnixTime, file_name,
};
use viewer_roi_store::Problem;

use crate::error::{Error, Result};
use crate::files::{Files, header_uid, not_taken};
use crate::folder::{Folder, Lookup};
use crate::predicate::NotExact;
use crate::preview::{Plan, Planner, reports_below};
use crate::records::{KeptAlbum, Records, key};
use crate::report::*;
use crate::source::{HorosTime, Source, StudyText, refuse_nested};
use crate::store::TempFolder;

#[derive(Clone, Debug)]
pub struct Options {
    /// Files copied at the same time. 0 picks a number.
    pub workers: usize,
    /// Stop before the disk of the library has less.
    pub min_free_bytes: u64,
}

impl Default for Options {
    fn default() -> Self {
        let import = ImportOptions::default();
        Self {
            workers: import.workers,
            min_free_bytes: import.min_free_bytes,
        }
    }
}

/// Where everything is kept that the library itself has no place for: in the folder of the
/// library, so that both are moved and saved together.
pub fn records_dir(library: &Library) -> PathBuf {
    library.root().join("horos-import")
}

/// An ROI file with all its ROIs is a few kilobytes; with brushes some megabytes.
const MAX_ROI_FILE: u64 = 1 << 28;
/// For a report that is a folder.
const MAX_REPORT_FILES: usize = 5000;
const MAX_REPORT_BYTES: u64 = 1 << 30;
const MAX_REPORT_DEPTH: u32 = 10;

/// Why the import ends early.
enum Halt {
    Stopped(StopReason),
    Failed(Error),
}

impl From<Error> for Halt {
    fn from(e: Error) -> Self {
        Self::Failed(e)
    }
}

impl From<viewer_library::Error> for Halt {
    fn from(e: viewer_library::Error) -> Self {
        Self::Failed(e.into())
    }
}

impl Halt {
    fn reason(self) -> StopReason {
        match self {
            Self::Stopped(reason) => reason,
            Self::Failed(Error::DiskFull | Error::Library(viewer_library::Error::DiskFull)) => {
                StopReason::DiskFull
            }
            Self::Failed(e) => StopReason::Failed(e.to_string()),
        }
    }
}

type Step<T = ()> = Result<T, Halt>;

/// An image of the database in the library.
#[derive(Clone, Copy)]
struct Target {
    image: ImageId,
    series: SeriesId,
    study: StudyId,
}

/// What became of one value for one thing in the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Settled {
    Present,
    Taken,
    Kept,
    Failed,
}

/// Things that are counted together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum What {
    Comment,
    SeriesComment,
    Note,
    Status,
    Lock,
    KeyImage,
    Added,
    Opened,
    /// Of the album with this index.
    Album(usize),
}

/// A value for one thing in the library.
struct Wish {
    what: What,
    /// The thing in Horos. It can be several in the library; the worst outcome counts.
    of: usize,
    /// So many of them at once.
    weight: u64,
    study: Option<StudyId>,
    /// In [`Records`]: kind, target, and what the value is known by.
    note: (&'static str, i64, [u8; 32]),
    value: Annotation,
    /// When the library has another value, or no place for this one.
    issue: Option<(IssueKind, Option<String>)>,
}

/// Values written at once.
const AT_ONCE: usize = 1000;

/// Comments 2 to 4 with the index of their study.
pub(crate) fn notes(source: &Source) -> Vec<(usize, StudyNote)> {
    let mut out = Vec::new();
    let tables = &source.tables;
    for (index, study) in tables.studies.iter().enumerate() {
        let more = [
            (StudyText::Comment2, "Comment 2"),
            (StudyText::Comment3, "Comment 3"),
            (StudyText::Comment4, "Comment 4"),
        ];
        for (which, title) in more {
            if let Some(text) = filled(study.text(which)) {
                let (title, text) = (title.to_owned(), text.to_owned());
                out.push((index, StudyNote { title, text }));
            }
        }
        for series in study.series.iter().map(|s| &tables.series[*s]) {
            for (number, text) in series.more_comments.iter().enumerate() {
                let Some(text) = filled(Some(text)) else {
                    continue;
                };
                let mut title = "Series".to_owned();
                if let Some(id) = series.id {
                    title += &format!(" {id}");
                }
                if let Some(name) = filled(series.name.as_deref()) {
                    title += &format!(" {name}");
                }
                title += &format!(", comment {}", number + 2);
                let text = text.to_owned();
                out.push((index, StudyNote { title, text }));
            }
        }
    }
    out
}

/// In seconds since 1970. Neither before that nor in the future.
fn unix_time(time: HorosTime, now: UnixTime) -> Option<UnixTime> {
    const REFERENCE: f64 = 978_307_200.0;
    let time = (time + REFERENCE).floor();
    (time > 0.0 && time <= now as f64).then_some(time as i64)
}

impl Tally {
    fn count(&mut self, settled: Settled) {
        match settled {
            Settled::Present => self.present += 1,
            Settled::Taken => self.taken += 1,
            Settled::Kept => self.kept += 1,
            Settled::Failed => self.failed += 1,
        }
    }

    /// What was not dealt with when the import stopped.
    fn close(&mut self) {
        let done = self.taken + self.present + self.kept + self.without_target + self.failed;
        self.not_done = self.found.saturating_sub(done);
    }
}

/// Files with ROIs, by the image rows that name them.
pub(crate) fn roi_files(source: &Source) -> Vec<usize> {
    let series = source.tables.series.iter().filter(|s| s.holds_rois());
    series.flat_map(|s| s.images.iter().copied()).collect()
}

struct Run<'a> {
    source: &'a Source,
    library: &'a Library,
    records: &'a Records,
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(Progress),
    files: Files,
    report: Report,
    /// Images that are new in the library.
    new: HashSet<ImageId>,
    /// Images of which the library keeps another file.
    conflicts: HashSet<ImageId>,
    /// For each image of the database.
    targets: Vec<Option<Target>>,
    /// For each study of the database. Several when the library tells patients apart that
    /// Horos did not.
    studies: Vec<BTreeSet<StudyId>>,
    /// Studies that lack a file or where the library has kept another value: a rule may
    /// find something else there with good reason.
    uneven: HashSet<StudyId>,
}

/// Takes over everything from a database.
///
/// Blocks, so call it from a thread of its own. `cancel` ends it soon. After a stop or a
/// crash the library is usable, and the import can simply be repeated.
///
/// An error means that nothing was changed. Whatever goes wrong later is in the report, see
/// [`Report::stopped`].
pub fn migrate(
    source: &Source,
    library: &Library,
    options: &Options,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Report> {
    let ours = library.root();
    let real = ours.canonicalize().map_err(Error::io("open the library"))?;
    for folder in [&source.base, &source.data] {
        refuse_nested(folder, ours)?;
        if folder.starts_with(&real) {
            return Err(Error::Nested);
        }
    }
    let records = Records::open(&records_dir(library))?;
    let mut issues = source.issues.clone();
    let files = Files::find(source, &mut issues, cancel, progress)?;
    let mut run = Run {
        source,
        library,
        records: &records,
        cancel,
        progress,
        targets: Vec::new(),
        studies: Vec::new(),
        report: Report {
            files: files.tally,
            strays: files.strays,
            issues,
            ..Report::default()
        },
        files,
        new: HashSet::new(),
        conflicts: HashSet::new(),
        uneven: HashSet::new(),
    };
    run.count();
    if let Err(halt) = run.all(options) {
        run.report.stopped = Some(halt.reason());
    }
    let mut report = run.report;
    for tally in [
        &mut report.studies,
        &mut report.study_comments,
        &mut report.series_comments,
        &mut report.more_comments,
        &mut report.dates_added,
        &mut report.dates_opened,
        &mut report.statuses,
        &mut report.locks,
        &mut report.key_images,
        &mut report.roi_files,
        &mut report.reports,
    ] {
        tally.close();
    }
    for album in &mut report.albums {
        album.studies.close();
    }
    report.source_unchanged = source.is_unchanged();
    Ok(report)
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.trim().is_empty())
}

impl Run<'_> {
    fn count(&mut self) {
        let tables = &self.source.tables;
        let studies = |has: &dyn Fn(&crate::source::Study) -> bool| Tally {
            found: tables.studies.iter().filter(|s| has(s)).count() as u64,
            ..Tally::default()
        };
        let some = |found: usize| Tally {
            found: found as u64,
            ..Tally::default()
        };
        let r = &mut self.report;
        r.studies = studies(&|_| true);
        r.study_comments = studies(&|s| filled(s.text(StudyText::Comment)).is_some());
        r.statuses = studies(&|s| s.state.unwrap_or(0) != 0);
        r.locks = studies(&|s| s.locked.unwrap_or(0) != 0);
        r.more_comments = some(notes(self.source).len());
        r.dates_added = studies(&|s| s.date_added.is_some());
        r.dates_opened = studies(&|s| s.date_opened.is_some());
        r.reports = studies(&|s| filled(s.text(StudyText::ReportUrl)).is_some());
        let comments = tables
            .series
            .iter()
            .filter(|s| filled(s.comment.as_deref()).is_some());
        r.series_comments = some(comments.count());
        r.key_images = some(tables.images.iter().filter(|i| i.key).count());
        r.roi_files = some(roi_files(self.source).len());
        r.not_taken = not_taken(self.source, &self.files.base);
        r.strays.reports = reports_below(&self.files.base, self.source);
        r.internal_files = tables
            .series
            .iter()
            .filter(|s| s.is_internal())
            .flat_map(|s| &s.images)
            .filter_map(|i| self.files.of_image[*i])
            .collect::<HashSet<_>>()
            .len() as u64;
        let album = |a: &crate::source::Album| AlbumResult {
            name: a.name.clone(),
            predicate: a.smart.then(|| a.predicate.clone()),
            outcome: AlbumOutcome::NotDone,
            existing: false,
            studies: Tally::default(),
        };
        r.albums = tables.albums.iter().map(album).collect();
    }

    fn all(&mut self, options: &Options) -> Step {
        self.import(options)?;
        self.map()?;
        let records = self.records;
        records.batch(|| self.annotate())?;
        records.batch(|| self.albums())?;
        self.rois()?;
        self.reports()
    }

    fn check(&self) -> Step {
        match self.cancel.load(Ordering::Relaxed) {
            true => Err(Halt::Stopped(StopReason::Cancelled)),
            false => Ok(()),
        }
    }

    fn step(&mut self, phase: Phase, done: usize, total: usize) -> Step {
        self.check()?;
        (self.progress)(Progress {
            phase,
            done: done as u64,
            total: total as u64,
        });
        Ok(())
    }

    // Files

    fn import(&mut self, options: &Options) -> Step {
        let total = self.files.paths.len();
        self.report.files.not_done = total as u64;
        self.step(Phase::Files, 0, total)?;
        let options = ImportOptions {
            mode: ImportMode::Copy,
            workers: options.workers,
            min_free_bytes: options.min_free_bytes,
        };
        let job = self.library.import(self.files.paths.clone(), options)?;
        let mut summary: Option<ImportSummary> = None;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                job.cancel();
            }
            let event = match job.events.recv_timeout(Duration::from_millis(100)) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match event {
                ImportEvent::Progress { done, .. } => (self.progress)(Progress {
                    phase: Phase::Files,
                    done,
                    total: total as u64,
                }),
                ImportEvent::Imported(images) => self.new.extend(images.iter().map(|i| i.0)),
                ImportEvent::Conflict { image, .. } => {
                    self.conflicts.insert(image);
                }
                ImportEvent::FileFailed(issue) => {
                    let kind = IssueKind::FileFailed(issue.problem);
                    self.report.issues.add_path(kind, issue.path);
                }
                ImportEvent::Finished(s) => summary = Some(s),
            }
        }
        let summary = summary.ok_or_else(|| Error::Io {
            action: "import the files",
            kind: std::io::ErrorKind::Interrupted,
        })?;
        let f = &mut self.report.files;
        f.imported = summary.imported;
        f.duplicates = summary.duplicates;
        f.restored = summary.restored;
        f.conflicts = summary.conflicts;
        f.failed = summary.failed + summary.not_dicom;
        f.not_done = (total as u64).saturating_sub(summary.done());
        match summary.stopped {
            None => Ok(()),
            Some(reason) => Err(Halt::Stopped(reason)),
        }
    }

    /// Find the images and studies again in the library. They are looked up by UID, so
    /// those of an earlier import are found too, even when the file is gone now.
    fn map(&mut self) -> Step {
        let tables = &self.source.tables;
        self.targets = vec![None; tables.images.len()];
        self.studies = vec![BTreeSet::new(); tables.studies.len()];
        for (index, image) in tables.images.iter().enumerate() {
            if index % 1000 == 0 {
                self.check()?;
            }
            let Some(study) = image.series.and_then(|s| tables.series[s].study) else {
                continue;
            };
            if let Some(target) = self.find(index, study)? {
                self.targets[index] = Some(target);
                self.studies[study].insert(target.study);
            }
        }
        for (index, study) in tables.studies.iter().enumerate() {
            let images = study.series.iter().flat_map(|s| &tables.series[*s].images);
            let targets: Vec<_> = images.map(|i| self.targets[*i]).collect();
            if targets.iter().any(Option::is_none) {
                self.uneven.extend(&self.studies[index]);
            }
            if targets.iter().all(Option::is_none) {
                self.report.studies.without_target += 1;
            } else if targets
                .iter()
                .flatten()
                .any(|t| self.new.contains(&t.image))
            {
                self.report.studies.taken += 1;
            } else {
                self.report.studies.present += 1;
            }
        }
        Ok(())
    }

    fn find(&self, image: usize, study: usize) -> Step<Option<Target>> {
        let known = self.source.tables.studies[study].text(StudyText::Uid);
        let known = known.map(str::trim).filter(|u| !u.is_empty());
        let path = self.files.of_image[image].map(|f| self.files.paths[f].as_path());
        let uid = &*self.source.tables.images[image].sop_uid;
        let ask = |uid: &str| -> Step<Vec<StoredFile>> {
            if uid.is_empty() {
                return Ok(Vec::new());
            }
            Ok(self.library.files_by_sop_instance_uid(uid)?)
        };
        let mut found = ask(uid)?;
        if found.is_empty()
            && let Some(real) = path.and_then(header_uid)
            && real != uid
        {
            found = ask(&real)?;
        }
        // The same UID in another study is another image. Horos makes up a UID for studies
        // without one.
        found.retain(|f| match (&f.study_instance_uid, known) {
            (Some(uid), Some(known)) => uid == known,
            _ => true,
        });
        if found.len() > 1 {
            let Some(patient) = path.and_then(Patient::of_file) else {
                return Ok(None);
            };
            let mut same = Vec::new();
            for file in found {
                if let Some(row) = self.library.study(file.study)?
                    && Patient::of_row(&row) == patient
                {
                    same.push(file);
                }
            }
            found = same;
        }
        Ok(match found.as_slice() {
            [file] => Some(Target {
                image: file.image,
                series: file.series,
                study: file.study,
            }),
            _ => None,
        })
    }

    // Annotations

    fn tally(&mut self, what: What) -> &mut Tally {
        let r = &mut self.report;
        match what {
            What::Comment => &mut r.study_comments,
            What::SeriesComment => &mut r.series_comments,
            What::Note => &mut r.more_comments,
            What::Status => &mut r.statuses,
            What::Lock => &mut r.locks,
            What::KeyImage => &mut r.key_images,
            What::Added => &mut r.dates_added,
            What::Opened => &mut r.dates_opened,
            What::Album(index) => &mut r.albums[index].studies,
        }
    }

    /// Fill in values, except those that were applied before.
    fn settle(&mut self, wishes: Vec<Wish>) -> Step {
        // How many are left of each thing, and the worst outcome.
        let mut open = HashMap::<(What, usize), (usize, Settled)>::new();
        for wish in &wishes {
            let one = open.entry((wish.what, wish.of));
            one.or_insert((0, Settled::Present)).0 += 1;
        }
        let mut wishes = wishes.into_iter().peekable();
        while wishes.peek().is_some() {
            self.check()?;
            let mut values = Vec::new();
            let mut new = Vec::new();
            let mut all = Vec::new();
            for wish in wishes.by_ref().take(AT_ONCE) {
                let (kind, target, value) = &wish.note;
                if !self.records.has(kind, *target, value)? {
                    new.push(all.len());
                    values.push(wish.value.clone());
                }
                all.push((wish, Settled::Present));
            }
            let filled = self.library.fill_in(&values)?;
            for (index, filled) in new.into_iter().zip(filled) {
                let (wish, settled) = &mut all[index];
                *settled = match filled {
                    Filled::Same => Settled::Present,
                    Filled::New => Settled::Taken,
                    Filled::Kept => Settled::Kept,
                    Filled::NotFound => Settled::Failed,
                };
                let (kind, target, value) = &wish.note;
                if *settled <= Settled::Taken {
                    self.records.note(kind, *target, value)?;
                }
            }
            for (wish, settled) in all {
                if settled > Settled::Taken {
                    self.uneven.extend(wish.study);
                    if let Some((kind, text)) = wish.issue {
                        let mut issue = Issue::new(kind);
                        issue.study = wish.study;
                        issue.text = text;
                        self.report.issues.add(issue);
                    }
                }
                let key = (wish.what, wish.of);
                let Some((left, worst)) = open.get_mut(&key) else {
                    continue;
                };
                (*left, *worst) = (*left - 1, (*worst).max(settled));
                let (left, worst) = (*left, *worst);
                if left == 0 {
                    let tally = self.tally(wish.what);
                    (0..wish.weight).for_each(|_| tally.count(worst));
                }
            }
        }
        Ok(())
    }

    fn annotate(&mut self) -> Step {
        self.step(Phase::Annotations, 0, 3)?;
        let mut wishes = Vec::new();
        for index in 0..self.source.tables.studies.len() {
            self.study(index, &mut wishes);
        }
        for (number, (index, note)) in notes(self.source).into_iter().enumerate() {
            let value = key(&[note.title.as_bytes(), note.text.as_bytes()]);
            self.wish(
                &mut wishes,
                What::Note,
                number,
                index,
                "note",
                value,
                None,
                |study| Annotation::Note(study, note.clone()),
            );
        }
        self.settle(wishes)?;
        self.step(Phase::Annotations, 1, 3)?;
        let wishes = self.series_comments();
        self.settle(wishes)?;
        self.step(Phase::Annotations, 2, 3)?;
        let wishes = self.key_images();
        self.settle(wishes)
    }

    /// A value for a study of Horos, which can be several here.
    #[expect(clippy::too_many_arguments)]
    fn wish(
        &mut self,
        wishes: &mut Vec<Wish>,
        what: What,
        of: usize,
        study: usize,
        kind: &'static str,
        value: [u8; 32],
        issue: Option<(IssueKind, Option<String>)>,
        make: impl Fn(StudyId) -> Annotation,
    ) {
        if self.studies[study].is_empty() {
            self.tally(what).without_target += 1;
        }
        wishes.extend(self.studies[study].iter().map(|target| Wish {
            what,
            of,
            weight: 1,
            study: Some(*target),
            note: (kind, target.0, value),
            value: make(*target),
            issue: issue.clone(),
        }));
    }

    fn study(&mut self, index: usize, wishes: &mut Vec<Wish>) {
        let source = self.source;
        let study = &source.tables.studies[index];
        if let Some(text) = filled(study.text(StudyText::Comment)) {
            let value = key(&[text.as_bytes()]);
            let issue = Some((IssueKind::StudyComment, Some(text.to_owned())));
            let make = |s| Annotation::StudyComment(s, text.to_owned());
            self.wish(
                wishes,
                What::Comment,
                index,
                index,
                "comment",
                value,
                issue,
                make,
            );
        }
        if let Some(state) = study.state.filter(|s| *s != 0) {
            let status = usize::try_from(state).ok();
            let text = Some(state.to_string());
            match status.and_then(|s| StudyStatus::ALL.get(s)).copied() {
                None => self.refuse(What::Status, index, IssueKind::BadStatus, text),
                Some(status) => {
                    let value = key(&[&state.to_le_bytes()]);
                    let issue = Some((IssueKind::Status, text));
                    let make = |s| Annotation::Status(s, status);
                    self.wish(
                        wishes,
                        What::Status,
                        index,
                        index,
                        "status",
                        value,
                        issue,
                        make,
                    );
                }
            }
        }
        if study.locked.unwrap_or(0) != 0 {
            let value = key(&[&[1]]);
            self.wish(
                wishes,
                What::Lock,
                index,
                index,
                "lock",
                value,
                None,
                Annotation::Lock,
            );
        }
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = since.map_or(0, |d| d.as_secs() as i64);
        type Make = fn(StudyId, UnixTime) -> Annotation;
        let dates: [(_, _, _, Make); 2] = [
            (What::Added, "added", study.date_added, Annotation::Added),
            (
                What::Opened,
                "opened",
                study.date_opened,
                Annotation::Opened,
            ),
        ];
        for (what, kind, date, make) in dates {
            let Some(date) = date else { continue };
            match unix_time(date, now) {
                None => self.refuse(what, index, IssueKind::BadDate, None),
                Some(date) => {
                    let value = key(&[&date.to_le_bytes()]);
                    let make = |s| make(s, date);
                    self.wish(wishes, what, index, index, kind, value, None, make);
                }
            }
        }
    }

    fn refuse(&mut self, what: What, study: usize, kind: IssueKind, text: Option<String>) {
        self.tally(what).failed += 1;
        let mut issue = Issue::new(kind);
        issue.study = self.studies[study].first().copied();
        issue.text = text;
        self.report.issues.add(issue);
    }

    /// A series of Horos can be split in the library, and small ones joined. A comment goes
    /// to the part with most of the images, and several for one part are put together.
    fn series_comments(&mut self) -> Vec<Wish> {
        let mut wanted = BTreeMap::<(StudyId, SeriesId), Vec<usize>>::new();
        for (index, series) in self.source.tables.series.iter().enumerate() {
            if filled(series.comment.as_deref()).is_none() {
                continue;
            }
            let mut parts = BTreeMap::new();
            for target in series.images.iter().filter_map(|i| self.targets[*i]) {
                *parts.entry((target.study, target.series)).or_insert(0) += 1;
            }
            // The first of the largest.
            let largest = parts.into_iter().rev().max_by_key(|(_, n)| *n);
            match largest {
                Some((part, _)) => wanted.entry(part).or_default().push(index),
                None => self.report.series_comments.without_target += 1,
            }
        }
        let wishes = wanted.into_iter().map(|((study, series), all)| {
            let mut texts = Vec::new();
            for index in &all {
                let text = self.source.tables.series[*index].comment.as_deref();
                let text = text.unwrap_or_default();
                if !texts.contains(&text) {
                    texts.push(text);
                }
            }
            let comment = texts.join("\n");
            Wish {
                what: What::SeriesComment,
                of: all[0],
                weight: all.len() as u64,
                study: Some(study),
                note: ("series comment", series.0, key(&[comment.as_bytes()])),
                value: Annotation::SeriesComment(series, comment.clone()),
                issue: Some((IssueKind::SeriesComment, Some(comment))),
            }
        });
        wishes.collect()
    }

    fn key_images(&mut self) -> Vec<Wish> {
        let mut wishes = Vec::new();
        for (index, image) in self.source.tables.images.iter().enumerate() {
            if !image.key {
                continue;
            }
            let Some(target) = self.targets[index] else {
                self.report.key_images.without_target += 1;
                continue;
            };
            wishes.push(Wish {
                what: What::KeyImage,
                of: index,
                weight: 1,
                study: Some(target.study),
                note: (
                    "key image",
                    target.image.0,
                    key(&[&image.frame.to_le_bytes()]),
                ),
                value: Annotation::KeyImage(target.image, image.frame),
                issue: Some((IssueKind::KeyFrame, None)),
            });
        }
        wishes
    }

    // Albums

    fn albums(&mut self) -> Step {
        let source = self.source;
        let planner = Planner::new(source, &self.files);
        let mut albums = self.library.albums()?;
        // Of this import, so that two albums with one name stay two.
        let mut used = HashSet::<AlbumId>::new();
        let mut same = HashMap::<[u8; 32], u32>::new();
        let total = source.tables.albums.len();
        for (index, album) in source.tables.albums.iter().enumerate() {
            self.step(Phase::Albums, index, total)?;
            let rule = album.smart.then_some(album.predicate.as_str());
            let parts = [album.name.as_bytes(), rule.unwrap_or("").as_bytes()];
            let parts = [parts[0], &[u8::from(album.smart)], parts[1]];
            let number = same.entry(key(&parts)).or_default();
            let id = key(&[parts[0], parts[1], parts[2], &number.to_le_bytes()]);
            *number += 1;
            let kept = |id| KeptAlbum {
                album: id,
                name: album.name.clone(),
                rule: rule.map(Into::into),
            };
            let mut plan = planner.plan(album);
            if let Plan::Smart(filter) = &plan {
                let asked = planner.ask(&album.predicate).unwrap_or_default();
                if !self.agree(filter, &asked)? {
                    plan = planner.refuse(album, NotExact::OtherResult);
                }
            }
            if let Some(before) = self.records.album(&id)? {
                let result = &mut self.report.albums[index];
                result.existing = true;
                let Some(there) = albums.iter().find(|a| a.id == before) else {
                    result.outcome = AlbumOutcome::Deleted;
                    continue;
                };
                used.insert(before);
                let is_smart = !matches!(there.kind, AlbumKind::Manual);
                result.outcome = match plan {
                    Plan::Album => AlbumOutcome::Album(before),
                    _ if is_smart => AlbumOutcome::Smart(before),
                    Plan::Refused(why, _) => AlbumOutcome::Snapshot(before, why),
                    Plan::Smart(_) => AlbumOutcome::Snapshot(before, NotExact::OtherResult),
                };
                // A snapshot is of the day it was made.
                if matches!(result.outcome, AlbumOutcome::Album(_)) && !is_smart {
                    self.fill(index, before, &album.studies)?;
                }
                continue;
            }
            let (filter, studies, why) = match plan {
                Plan::Album => (None, album.studies.clone(), None),
                Plan::Smart(filter) => (Some(filter), Vec::new(), None),
                Plan::Refused(why, Some(s)) if !s.is_empty() => (None, s, Some(why)),
                Plan::Refused(why, _) => {
                    self.records.note_album(&id, &kept(None))?;
                    self.report.albums[index].outcome = AlbumOutcome::OnlyRule(why);
                    continue;
                }
            };
            let (made, existing) = self.make(&album.name, filter.as_deref(), &albums, &used)?;
            if !existing {
                albums = self.library.albums()?;
            }
            used.insert(made);
            self.report.albums[index].existing = existing;
            self.report.albums[index].outcome = match (&filter, why) {
                (Some(_), _) => AlbumOutcome::Smart(made),
                (None, None) => AlbumOutcome::Album(made),
                (None, Some(why)) => AlbumOutcome::Snapshot(made, why),
            };
            self.fill(index, made, &studies)?;
            // Only now: a snapshot that was made before is not filled any more.
            self.records.note_album(&id, &kept(Some(made)))?;
        }
        Ok(())
    }

    /// An album with this name. One that is there already is used when it is of the same
    /// kind: an import that was cut short has made it, or the user.
    fn make(
        &self,
        name: &str,
        filter: Option<&StudyFilter>,
        albums: &[Album],
        used: &HashSet<AlbumId>,
    ) -> Step<(AlbumId, bool)> {
        let same = |a: &str, b: &str| a.nfc().eq(b.nfc());
        for number in 1.. {
            let name = match number {
                1 => name.to_owned(),
                2 => format!("{name} (Horos)"),
                n => format!("{name} (Horos {})", n - 1),
            };
            let there: Vec<_> = albums.iter().filter(|a| same(&a.name, &name)).collect();
            let fits = |a: &&&Album| {
                !used.contains(&a.id)
                    && match (&a.kind, filter) {
                        (AlbumKind::Manual, None) => true,
                        (AlbumKind::Smart(a), Some(b)) => a == b,
                        _ => false,
                    }
            };
            if let Some(album) = there.iter().find(fits) {
                return Ok((album.id, true));
            }
            if there.is_empty() {
                let made = match filter {
                    Some(filter) => self.library.create_smart_album(&name, filter)?,
                    None => self.library.create_album(&name)?,
                };
                return Ok((made, false));
            }
        }
        unreachable!("an album list has an end")
    }

    fn fill(&mut self, index: usize, album: AlbumId, studies: &[usize]) -> Step {
        self.report.albums[index].studies.found = studies.len() as u64;
        let mut wishes = Vec::new();
        for study in studies {
            for target in &self.studies[*study] {
                wishes.push(Wish {
                    what: What::Album(index),
                    of: *study,
                    weight: 1,
                    study: Some(*target),
                    note: ("album", album.0, key(&[&target.0.to_le_bytes()])),
                    value: Annotation::InAlbum(album, *target),
                    issue: None,
                });
            }
            if self.studies[*study].is_empty() {
                self.report.albums[index].studies.without_target += 1;
            }
        }
        self.settle(wishes)
    }

    /// Whether the filter finds the same of the imported studies as the rule of Horos.
    fn agree(&self, filter: &StudyFilter, asked: &[usize]) -> Step<bool> {
        let page = self.library.studies(&StudyQuery {
            filter: filter.clone(),
            ..StudyQuery::default()
        })?;
        let found: HashSet<StudyId> = page.rows.iter().map(|r| r.id).collect();
        let asked: HashSet<usize> = asked.iter().copied().collect();
        let wanted = asked.iter().flat_map(|s| &self.studies[*s]);
        let wanted: HashSet<StudyId> = wanted.copied().collect();
        let all = self
            .studies
            .iter()
            .flatten()
            .filter(|s| !self.uneven.contains(s));
        Ok(all
            .into_iter()
            .all(|s| found.contains(s) == wanted.contains(s)))
    }

    // ROIs

    fn rois(&mut self) -> Step {
        let mut seen = HashSet::new();
        let all = roi_files(self.source);
        for (done, index) in all.iter().enumerate() {
            self.step(Phase::Rois, done, all.len())?;
            let Some(file) = self.files.of_image[*index] else {
                self.report.roi_files.without_target += 1;
                continue;
            };
            let first = seen.insert(file);
            let path = self.files.paths[file].clone();
            let Some(target) = self.targets[*index] else {
                // The file itself has an issue already.
                self.report.roi_files.failed += 1;
                continue;
            };
            let rois = match read_rois(&path) {
                Ok(rois) => rois,
                Err(text) => {
                    self.report.roi_files.failed += 1;
                    let mut issue = Issue::new(IssueKind::RoiFile(text));
                    issue.study = Some(target.study);
                    issue.path = Some(path);
                    self.report.issues.add(issue);
                    continue;
                }
            };
            self.report
                .roi_files
                .count(if self.conflicts.contains(&target.image) {
                    Settled::Kept
                } else if self.new.contains(&target.image) {
                    Settled::Taken
                } else {
                    Settled::Present
                });
            if !first {
                continue;
            }
            for problem in rois.problems {
                match problem {
                    Problem::OnWholeSeries { .. } => self.report.rois.on_whole_series += 1,
                    Problem::Roi { .. } => {
                        self.report.rois.found += 1;
                        self.report.rois.not_shown += 1;
                    }
                    _ => {}
                }
                let mut issue = Issue::new(IssueKind::Roi(problem));
                issue.study = Some(target.study);
                self.report.issues.add(issue);
            }
            for (uid, count) in rois.images {
                self.report.rois.found += count;
                let images = self.library.files_by_sop_instance_uid(&uid)?;
                if images.iter().any(|f| f.study == target.study) {
                    self.report.rois.usable += count;
                    continue;
                }
                self.report.rois.without_image += count;
                let mut issue = Issue::new(IssueKind::RoiWithoutImage);
                issue.study = Some(target.study);
                issue.count = count;
                self.report.issues.add(issue);
            }
        }
        Ok(())
    }

    // Reports

    fn reports(&mut self) -> Step {
        let total = self.source.tables.studies.len();
        for index in 0..total {
            let url = self.source.tables.studies[index].text(StudyText::ReportUrl);
            let Some(url) = filled(url) else { continue };
            self.step(Phase::Reports, index, total)?;
            let targets: Vec<StudyId> = self.studies[index].iter().copied().collect();
            if targets.is_empty() {
                self.report.reports.without_target += 1;
                continue;
            }
            let mut worst = None;
            let mut problem = None;
            for study in &targets {
                match self.copy_report(*study, url) {
                    Ok(one) => worst = worst.max(Some(one)),
                    Err(ReportProblem::Halt(halt)) => return Err(halt),
                    Err(ReportProblem::Issue(kind)) => problem = Some(kind),
                }
            }
            match problem {
                // There is at least one study.
                None => self.report.reports.count(worst.unwrap_or(Settled::Failed)),
                Some(kind) => {
                    self.report.reports.failed += 1;
                    let mut issue = Issue::new(kind);
                    issue.study = targets.first().copied();
                    issue.text = Some(url.to_owned());
                    self.report.issues.add(issue);
                }
            }
        }
        Ok(())
    }

    fn copy_report(&self, study: StudyId, url: &str) -> Result<Settled, ReportProblem> {
        let from = find_report(&self.files.base, url).map_err(ReportProblem::Issue)?;
        let files = report_files(&self.files.base, &from).map_err(ReportProblem::reading)?;
        let name = from.file_name().map(|n| n.to_string_lossy().into_owned());
        let name = name.unwrap_or_default();
        // The library keeps files, not folders.
        let new = if from.is_dir() {
            let temp = TempFolder::new(&records_dir(self.library));
            let temp = temp.map_err(|e| Error::io("store a report")(e))?;
            let packed = temp.path().join("report.zip");
            pack(&files, &packed).map_err(ReportProblem::reading)?;
            self.library.attach(study, &packed, &format!("{name}.zip"))
        } else {
            self.library.attach(study, &from, &name)
        };
        match new {
            Ok(true) => Ok(Settled::Taken),
            Ok(false) => Ok(Settled::Present),
            Err(viewer_library::Error::Io { source, .. }) => {
                Err(ReportProblem::Issue(IssueKind::ReportFailed(source.kind())))
            }
            Err(e) => Err(Error::from(e).into()),
        }
    }
}

/// Tells patients apart as the library does, but knows fewer forms of a name. A difference
/// only means that no study is chosen.
#[derive(PartialEq, Eq)]
struct Patient(String, String, String);

impl Patient {
    fn new(name: &str, id: &str, birth_date: &str) -> Self {
        let digits = birth_date.chars().filter(char::is_ascii_digit).take(8);
        Self(
            viewer_library::display_name(name).to_lowercase(),
            id.trim().to_lowercase(),
            digits.collect(),
        )
    }

    fn of_row(row: &StudyRow) -> Self {
        Self::new(&row.patient_name, &row.patient_id, &row.patient_birth_date)
    }

    fn of_file(path: &Path) -> Option<Self> {
        let path = path.to_owned();
        let read = move || {
            let file = DicomFile::open(path).ok()?;
            let meta = file.metadata();
            let text = |v: &Option<String>| v.clone().unwrap_or_default();
            Some(Self::new(
                &text(&meta.patient_name),
                &text(&meta.patient_id),
                &text(&meta.patient_birth_date),
            ))
        };
        std::panic::catch_unwind(read).ok().flatten()
    }
}

struct Rois {
    /// SOP Instance UID and number of ROIs.
    images: Vec<(String, u64)>,
    problems: Vec<Problem>,
}

fn read_rois(path: &Path) -> Result<Rois, String> {
    let path = path.to_owned();
    let read = move || {
        let size = path.metadata().map_err(|e| e.kind().to_string())?.len();
        if size > MAX_ROI_FILE {
            return Err("the file is too large".to_owned());
        }
        let bytes = std::fs::read(path).map_err(|e| e.kind().to_string())?;
        // The texts of these errors do not quote the file.
        let report = viewer_roi_store::read(bytes, &mut |_| None).map_err(|e| e.to_string())?;
        let images = report.images.into_iter();
        Ok(Rois {
            images: images
                .map(|i| (i.image.sop_instance_uid, i.rois.len() as u64))
                .collect(),
            problems: report.problems,
        })
    };
    std::panic::catch_unwind(read).unwrap_or_else(|_| Err("the file is damaged".to_owned()))
}

enum ReportProblem {
    Halt(Halt),
    Issue(IssueKind),
}

impl From<Error> for ReportProblem {
    fn from(e: Error) -> Self {
        Self::Halt(e.into())
    }
}

impl ReportProblem {
    /// A full disk ends the import; a damaged source does not.
    fn reading(e: std::io::Error) -> Self {
        match Error::io("store a report")(e) {
            Error::Io { kind, .. } => Self::Issue(IssueKind::ReportFailed(kind)),
            full => full.into(),
        }
    }
}

/// A report is a file, or for Pages also a folder, in `REPORTS`.
pub(crate) fn find_report(base: &Folder, url: &str) -> Result<PathBuf, IssueKind> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err(IssueKind::ReportIsLink);
    }
    let parts: Vec<&str> = url.split('/').filter(|p| !p.is_empty()).collect();
    // A full path is that of the Mac.
    let at = match url.starts_with('/') {
        true => parts.iter().rposition(|p| *p == "REPORTS"),
        false => (parts.first() == Some(&"REPORTS")).then_some(0),
    };
    let parts = at.map(|at| &parts[at..]).filter(|p| p.len() > 1);
    let parts = parts.ok_or(IssueKind::ReportOutside)?;
    if parts.iter().any(|p| matches!(*p, "." | "..")) {
        return Err(IssueKind::ReportOutside);
    }
    match base.find(parts) {
        Lookup::File { path, .. } | Lookup::Dir(path) => Ok(path),
        Lookup::Missing => Err(IssueKind::ReportMissing),
        Lookup::Outside => Err(IssueKind::ReportOutside),
        Lookup::Unreadable(kind) => Err(IssueKind::ReportFailed(kind)),
    }
}

/// The files of a report with their names below it. One file has an empty name.
fn report_files(base: &Folder, from: &Path) -> std::io::Result<Vec<(Vec<String>, PathBuf)>> {
    let too_large = || std::io::Error::from(std::io::ErrorKind::FileTooLarge);
    let metadata = from.metadata()?;
    if !metadata.is_dir() {
        if metadata.len() > MAX_REPORT_BYTES {
            return Err(too_large());
        }
        return Ok(vec![(Vec::new(), from.to_owned())]);
    }
    let mut out = Vec::new();
    let mut bytes = 0u64;
    let mut folders = vec![(Vec::new(), from.to_owned())];
    while let Some((names, folder)) = folders.pop() {
        let entries = base.list(&folder);
        for (name, entry) in entries.map_err(|_| std::io::ErrorKind::InvalidData)? {
            let mut names: Vec<String> = names.clone();
            names.push(name);
            match entry {
                Lookup::File { path, size } => {
                    bytes = bytes.saturating_add(size);
                    out.push((names, path));
                }
                Lookup::Dir(path) => folders.push((names, path)),
                // Missing in the copy, which must not go unnoticed.
                _ => return Err(std::io::ErrorKind::InvalidData.into()),
            }
            if out.len() + folders.len() > MAX_REPORT_FILES
                || bytes > MAX_REPORT_BYTES
                || folders
                    .last()
                    .is_some_and(|f| f.0.len() > MAX_REPORT_DEPTH as usize)
            {
                return Err(too_large());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// As a zip file that is the same each time, so that a repeated import finds it again.
fn pack(files: &[(Vec<String>, PathBuf)], to: &Path) -> std::io::Result<()> {
    use zip::write::SimpleFileOptions;
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default());
    let mut zip = zip::ZipWriter::new(std::fs::File::create_new(to)?);
    for (names, path) in files {
        let names: Vec<String> = names.iter().map(|n| file_name(n)).collect();
        zip.start_file(names.join("/"), options)?;
        std::io::copy(&mut std::fs::File::open(path)?, &mut zip)?;
    }
    zip.finish()?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let now = 1_800_000_000;
        assert_eq!(unix_time(0.9, now), Some(978_307_200));
        assert_eq!(unix_time(-978_307_200.0, now), None);
        assert_eq!(unix_time(1e9, now), None);
        assert_eq!(unix_time(f64::NAN, now), None);
        assert_eq!(unix_time(f64::NEG_INFINITY, now), None);
    }
}
