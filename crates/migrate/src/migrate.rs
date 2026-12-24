use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use unicode_normalization::UnicodeNormalization;
use viewer_dicom_core::DicomFile;
use viewer_library::{
    Album, AlbumId, AlbumKind, ImageId, ImportEvent, ImportMode, ImportOptions, ImportSummary,
    Library, SeriesId, StopReason, StoredFile, StudyFilter, StudyId, StudyQuery, StudyRow,
    StudyStatus,
};
use viewer_roi_store::Problem;

use crate::error::{Error, Result};
use crate::files::{Files, header_uid, not_taken};
use crate::folder::{Folder, Lookup};
use crate::predicate::NotExact;
use crate::preview::{Plan, Planner, reports_below};
use crate::records::{KeptAlbum, Records, key};
use crate::report::*;
use crate::source::{Source, StudyText, refuse_nested};
use crate::store::{TempFolder, copy_file, hash_file};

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
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Settled {
    Present,
    Taken,
    Kept,
}

impl Tally {
    fn count(&mut self, settled: Settled) {
        match settled {
            Settled::Present => self.present += 1,
            Settled::Taken => self.taken += 1,
            Settled::Kept => self.kept += 1,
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
        &mut report.statuses,
        &mut report.locks,
        &mut report.key_images,
        &mut report.roi_files,
        &mut report.reports,
    ] {
        tally.close();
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

    /// Apply a value unless it was applied before or the library has another.
    fn settle(
        &self,
        kind: &'static str,
        target: i64,
        value: &[u8],
        current: Option<bool>,
        set: impl FnOnce() -> viewer_library::Result<()>,
    ) -> Step<Settled> {
        let value = key(&[value]);
        if self.records.has(kind, target, &value)? {
            return Ok(Settled::Present);
        }
        let settled = match current {
            Some(true) => Settled::Present,
            Some(false) => return Ok(Settled::Kept),
            None => {
                set()?;
                Settled::Taken
            }
        };
        self.records.note(kind, target, &value)?;
        Ok(settled)
    }

    fn annotate(&mut self) -> Step {
        let total = self.source.tables.studies.len();
        for index in 0..total {
            self.step(Phase::Annotations, index, total)?;
            let targets: Vec<StudyId> = self.studies[index].iter().copied().collect();
            self.study(index, &targets)?;
        }
        self.series_comments()?;
        self.key_images()
    }

    fn study(&mut self, index: usize, targets: &[StudyId]) -> Step {
        let study = &self.source.tables.studies[index];
        let comment = filled(study.text(StudyText::Comment));
        let state = study.state.filter(|s| *s != 0);
        let locked = study.locked.unwrap_or(0) != 0;
        let mut rows = Vec::new();
        for target in targets {
            rows.extend(self.library.study(*target)?);
        }
        let first = rows.first().map(|r| r.id);
        for more in [
            StudyText::Comment2,
            StudyText::Comment3,
            StudyText::Comment4,
        ] {
            if let Some(text) = filled(study.text(more)) {
                self.report
                    .issues
                    .add_text(IssueKind::MoreComment, first, text);
            }
        }
        let series = study.series.iter().map(|s| &self.source.tables.series[*s]);
        for text in series.flat_map(|s| &s.more_comments) {
            if let Some(text) = filled(Some(text)) {
                self.report
                    .issues
                    .add_text(IssueKind::MoreComment, first, text);
            }
        }
        if let Some(comment) = comment {
            let mut worst = None;
            for row in &rows {
                let current = (!row.comment.is_empty()).then(|| row.comment == comment);
                let set = || self.library.set_study_comment(row.id, comment);
                let one = self.settle("comment", row.id.0, comment.as_bytes(), current, set)?;
                if one == Settled::Kept {
                    self.uneven.insert(row.id);
                    let kind = IssueKind::StudyComment;
                    self.report.issues.add_text(kind, Some(row.id), comment);
                }
                worst = worst.max(Some(one));
            }
            count(&mut self.report.study_comments, worst);
        }
        if let Some(state) = state {
            let status = usize::try_from(state).ok();
            match status.and_then(|s| StudyStatus::ALL.get(s)).copied() {
                None => {
                    self.report.statuses.failed += 1;
                    let kind = IssueKind::BadStatus;
                    self.report.issues.add_text(kind, first, &state.to_string());
                }
                Some(status) => {
                    let mut worst = None;
                    for row in &rows {
                        let current = row.status != StudyStatus::Empty;
                        let current = current.then_some(row.status == status);
                        let set = || self.library.set_status(row.id, status);
                        let value = state.to_le_bytes();
                        let one = self.settle("status", row.id.0, &value, current, set)?;
                        if one == Settled::Kept {
                            self.uneven.insert(row.id);
                            let kind = IssueKind::Status;
                            let text = state.to_string();
                            self.report.issues.add_text(kind, Some(row.id), &text);
                        }
                        worst = worst.max(Some(one));
                    }
                    count(&mut self.report.statuses, worst);
                }
            }
        }
        if locked {
            let mut worst = None;
            for row in &rows {
                let current = row.locked.then_some(true);
                let set = || self.library.set_locked(row.id, true);
                worst = worst.max(Some(self.settle("lock", row.id.0, &[1], current, set)?));
            }
            count(&mut self.report.locks, worst);
        }
        Ok(())
    }

    /// A series of Horos can be split in the library, and small ones joined. A comment goes
    /// to the part with most of the images, and several for one part are put together.
    fn series_comments(&mut self) -> Step {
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
        let mut rows: Option<(StudyId, Vec<viewer_library::SeriesRow>)> = None;
        for ((study, id), all) in wanted {
            self.check()?;
            if rows.as_ref().is_none_or(|r| r.0 != study) {
                rows = Some((study, self.library.series(study)?));
            }
            let row = rows.iter().flat_map(|r| &r.1).find(|r| r.id == id);
            let Some(row) = row else {
                self.report.series_comments.without_target += all.len() as u64;
                continue;
            };
            let mut texts = Vec::new();
            for index in &all {
                let text = self.source.tables.series[*index].comment.as_deref();
                let text = text.unwrap_or_default();
                if !texts.contains(&text) {
                    texts.push(text);
                }
            }
            let comment = texts.join("\n");
            let current = (!row.comment.is_empty()).then(|| row.comment == comment);
            let set = || self.library.set_series_comment(id, &comment);
            let one = self.settle("series comment", id.0, comment.as_bytes(), current, set)?;
            if one == Settled::Kept {
                let kind = IssueKind::SeriesComment;
                self.report.issues.add_text(kind, Some(study), &comment);
            }
            for _ in all {
                self.report.series_comments.count(one);
            }
        }
        Ok(())
    }

    fn key_images(&mut self) -> Step {
        let mut known = HashMap::<StudyId, HashSet<(ImageId, u32)>>::new();
        for (index, image) in self.source.tables.images.iter().enumerate() {
            if !image.key {
                continue;
            }
            self.check()?;
            let Some(target) = self.targets[index] else {
                self.report.key_images.without_target += 1;
                continue;
            };
            if let std::collections::hash_map::Entry::Vacant(e) = known.entry(target.study) {
                let keys = self.library.key_images(target.study)?;
                e.insert(keys.iter().map(|k| (k.image, k.source.frame)).collect());
            }
            let frame = image.frame;
            let is_key = known[&target.study].contains(&(target.image, frame));
            let set = || self.library.set_key_image(target.image, frame, true);
            let value = frame.to_le_bytes();
            let current = is_key.then_some(true);
            match self.settle("key image", target.image.0, &value, current, set) {
                Ok(one) => self.report.key_images.count(one),
                Err(Halt::Failed(Error::Library(viewer_library::Error::NotFound(_)))) => {
                    self.report.key_images.failed += 1;
                    let mut issue = Issue::new(IssueKind::KeyFrame);
                    issue.study = Some(target.study);
                    self.report.issues.add(issue);
                }
                Err(other) => return Err(other),
            }
        }
        Ok(())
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
                    plan = Plan::Refused(NotExact::OtherResult, Some(asked));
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
            self.records.note_album(&id, &kept(Some(made)))?;
            self.report.albums[index].existing = existing;
            self.report.albums[index].outcome = match (&filter, why) {
                (Some(_), _) => AlbumOutcome::Smart(made),
                (None, None) => AlbumOutcome::Album(made),
                (None, Some(why)) => AlbumOutcome::Snapshot(made, why),
            };
            self.fill(index, made, &studies)?;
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
        let page = self.library.studies(&StudyQuery {
            album: Some(album),
            ..StudyQuery::default()
        })?;
        let there: HashSet<StudyId> = page.rows.iter().map(|r| r.id).collect();
        self.report.albums[index].studies.found = studies.len() as u64;
        for study in studies {
            let mut worst = None;
            for target in &self.studies[*study] {
                let current = there.contains(target).then_some(true);
                let set = || self.library.add_to_album(album, &[*target]);
                let value = target.0.to_le_bytes();
                worst = worst.max(Some(self.settle("album", album.0, &value, current, set)?));
            }
            count(&mut self.report.albums[index].studies, worst);
        }
        Ok(())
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
                None => count(&mut self.report.reports, worst),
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
        let hash = hash_report(&self.files.base, &from).map_err(ReportProblem::reading)?;
        if self.records.has_report(study, &hash)? {
            return Ok(Settled::Present);
        }
        let folder = self.records.reports_dir();
        let own = study.0.to_string();
        let writing = |e| ReportProblem::from(Error::io("store a report")(e));
        std::fs::create_dir_all(folder.join(&own)).map_err(writing)?;
        let name = from.file_name().map(|n| n.to_string_lossy().into_owned());
        let name = safe_name(&name.unwrap_or_default());
        for number in 1.. {
            let name = numbered(&name, number);
            let path = folder.join(&own).join(&name);
            let there = path.symlink_metadata().is_ok();
            if there && !is_same_report(&path, &hash) {
                continue;
            }
            if !there {
                let temp = TempFolder::new(&records_dir(self.library)).map_err(writing)?;
                let part = temp.path().join("report");
                copy_tree(&self.files.base, &from, &part).map_err(ReportProblem::reading)?;
                std::fs::rename(&part, &path).map_err(writing)?;
            }
            self.records
                .note_report(study, &hash, &format!("{own}/{name}"))?;
            return Ok(if there {
                Settled::Present
            } else {
                Settled::Taken
            });
        }
        unreachable!("a folder has an end")
    }
}

fn count(tally: &mut Tally, settled: Option<Settled>) {
    match settled {
        Some(one) => tally.count(one),
        None => tally.without_target += 1,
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

/// Of the names and contents.
fn hash_report(base: &Folder, from: &Path) -> std::io::Result<[u8; 32]> {
    let mut all = Vec::new();
    for (names, path) in report_files(base, from)? {
        // The names as they are stored, see `copy_tree`.
        let names: Vec<String> = names.iter().map(|n| safe_name(n)).collect();
        all.push(key(&[names.join("/").as_bytes()]));
        all.push(hash_file(&path)?);
    }
    let all: Vec<&[u8]> = all.iter().map(|h| &h[..]).collect();
    Ok(key(&all))
}

/// Whether a copy of an earlier, interrupted import holds the report.
fn is_same_report(path: &Path, hash: &[u8; 32]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let same = || {
        let folder = Folder::new(parent)?;
        hash_report(&folder, &path.canonicalize()?)
    };
    same().is_ok_and(|h| h == *hash)
}

fn copy_tree(base: &Folder, from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir(to)?;
    }
    for (names, path) in report_files(base, from)? {
        let target = names
            .iter()
            .fold(to.to_owned(), |p, n| p.join(safe_name(n)));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        copy_file(&path, &target)?;
    }
    Ok(())
}

/// A file name that Windows takes, too.
fn safe_name(name: &str) -> String {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let bad = |c: char| {
        c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    };
    let name: String = name
        .nfc()
        .map(|c| {
            if bad(c) || ('\u{F000}'..='\u{F0FF}').contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim_matches(' ').trim_end_matches(['.', ' ']);
    let (stem, end) = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 10 => name.split_at(dot),
        _ => (name, ""),
    };
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let is_port = ["COM", "LPT"].iter().any(|p| {
        device
            .strip_prefix(p)
            .is_some_and(|n| n.chars().count() == 1)
    });
    let mark = if RESERVED.contains(&device.as_str()) || is_port || stem.is_empty() {
        "_"
    } else {
        ""
    };
    let stem: String = stem.chars().take(100).collect();
    format!("{mark}{}{end}", stem.trim_end())
}

fn numbered(name: &str, number: u32) -> String {
    if number == 1 {
        return name.to_owned();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({number}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({number})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_reports() {
        for (name, expected) in [
            ("U\u{308}bung 1.rtf", "Übung 1.rtf"),
            ("a:b/c?.odt", "a_b_c_.odt"),
            ("con.rtf", "_con.rtf"),
            ("COM1.x.rtf", "_COM1.x.rtf"),
            ("", "_"),
            ("..", "_"),
            ("name. ", "name"),
        ] {
            assert_eq!(safe_name(name), expected);
        }
        let long = safe_name(&("ä".repeat(400) + ".pages"));
        assert_eq!(long.chars().count(), 106);
        assert_eq!(numbered("a.b.rtf", 2), "a.b (2).rtf");
        assert_eq!(numbered("a", 3), "a (3)");
    }
}
