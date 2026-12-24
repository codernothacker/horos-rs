use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use viewer_library::{Library, StudyFilter};

use crate::error::{Error, Result};
use crate::files::{Files, not_taken};
use crate::folder::Folder;
use crate::migrate::{self, notes};
use crate::predicate::{Context, Moment, NotExact, Rule, offset};
use crate::report::*;
use crate::rois::{self, Rois};
use crate::source::{Album, Source, StudyText};

/// What an album will become.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlbumPlan {
    /// An ordinary album stays one.
    Album,
    /// A smart album stays one, unless the last check fails: [`NotExact::OtherResult`].
    Smart,
    /// A smart album becomes an ordinary one.
    Snapshot(NotExact),
    /// Only the rule is kept: it is not understood, would find nothing now, or goes by the
    /// current time, so that a list of what it finds now would be wrong tomorrow.
    OnlyRule(NotExact),
}

/// What an import would do. Nothing has been changed.
#[derive(Clone, Debug)]
pub struct Preview {
    pub studies: u64,
    pub series: u64,
    /// With all files that were found counted as `not_done`.
    pub files: FileTally,
    pub strays: Strays,
    /// Size of all files that were found. The library needs less when it has some of them.
    pub bytes: u64,
    /// Free on the disk of the library.
    pub free_bytes: u64,
    /// Name in Horos, what it becomes, and the number of studies in it now.
    pub albums: Vec<(String, AlbumPlan, u64)>,
    pub study_comments: u64,
    pub series_comments: u64,
    /// Comments 2 to 4 of studies and series.
    pub more_comments: u64,
    pub statuses: u64,
    pub locks: u64,
    pub key_images: u64,
    pub roi_files: u64,
    /// The single ROIs in these files, as they would be after the import.
    pub rois: RoiTally,
    /// Studies with a report.
    pub reports: u64,
    pub not_taken: Vec<(NotTaken, u64)>,
    pub issues: Issues,
}

pub(crate) enum Plan {
    Album,
    Smart(Box<StudyFilter>),
    /// The studies are `None` when the rule is not understood or goes by the current time.
    Refused(NotExact, Option<Vec<usize>>),
}

/// Reads the rules of smart albums.
pub(crate) struct Planner<'a> {
    source: &'a Source,
    context: Context,
    at: Moment,
}

impl<'a> Planner<'a> {
    pub fn new(source: &'a Source, files: &Files) -> Self {
        let mut planner = Self {
            source,
            context: Context::default(),
            at: moment(),
        };
        let modalities = source
            .tables
            .series
            .iter()
            .filter_map(|s| s.modality.clone());
        planner.context.modalities = modalities.filter(|m| m.len() <= 16).collect();
        let needs_offsets = |a: &Album| {
            let rule = Rule::parse(&a.predicate).and_then(|r| r.to_filter(&planner.context));
            a.smart && rule == Err(NotExact::TimeZone)
        };
        if source.tables.albums.iter().any(needs_offsets) {
            planner.context.offsets = offsets(source, files);
        }
        planner
    }

    /// The studies in the database that a rule finds now.
    pub fn ask(&self, predicate: &str) -> Option<Vec<usize>> {
        let tables = &self.source.tables;
        let rule = Rule::parse(predicate).ok()?;
        let studies = tables.studies.iter().enumerate();
        let found = studies.filter(|(_, s)| rule.matches(s, tables, self.at));
        Some(found.map(|(i, _)| i).collect())
    }

    pub fn plan(&self, album: &Album) -> Plan {
        if !album.smart {
            return Plan::Album;
        }
        match Rule::parse(&album.predicate).and_then(|r| r.to_filter(&self.context)) {
            Ok(filter) => Plan::Smart(Box::new(filter)),
            Err(why) => self.refuse(album, why),
        }
    }

    pub fn refuse(&self, album: &Album, why: NotExact) -> Plan {
        let relative = Rule::parse(&album.predicate).is_ok_and(|r| r.is_relative());
        let studies = (!relative).then(|| self.ask(&album.predicate));
        Plan::Refused(why, studies.flatten())
    }
}

/// Now, and midnight here.
fn moment() -> Moment {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = since.map_or(0.0, |d| d.as_secs_f64());
    // SQLite knows the time zone of the computer.
    let midnight = rusqlite::Connection::open_in_memory().and_then(|db| {
        let sql = "SELECT CAST(strftime('%s', ?1, 'unixepoch', 'localtime', 'start of day',
                   'utc') AS INTEGER)";
        db.query_row(sql, [now as i64], |r| r.get::<_, i64>(0))
    });
    let midnight = midnight.map_or(now - now % 86_400.0, |m| m as f64);
    const REFERENCE: f64 = 978_307_200.0;
    Moment {
        now: now - REFERENCE,
        last_midnight: midnight - REFERENCE,
    }
}

/// Horos stores moments, but DICOM has local times. The files tell the difference.
fn offsets(source: &Source, files: &Files) -> Vec<i64> {
    const ENOUGH: usize = 500;
    let tables = &source.tables;
    let mut found = HashMap::<i64, usize>::new();
    let step = tables.studies.len().div_ceil(ENOUGH).max(1);
    for study in tables.studies.iter().step_by(step) {
        let Some(date) = study.date else { continue };
        let images = study.series.iter().flat_map(|s| &tables.series[*s].images);
        let Some(file) = images.filter_map(|i| files.of_image[*i]).next() else {
            continue;
        };
        let path = files.paths[file].clone();
        let read = move || {
            let file = viewer_dicom_core::DicomFile::open(path).ok()?;
            let meta = file.metadata();
            let trimmed = |v: &Option<String>| v.as_deref().map(|v| v.trim().to_owned());
            Some((trimmed(&meta.study_date)?, trimmed(&meta.study_time)?))
        };
        let offset = std::panic::catch_unwind(read)
            .ok()
            .flatten()
            .and_then(|(day, time)| offset(date, &day, &time));
        if let Some(offset) = offset {
            *found.entry(offset).or_default() += 1;
        }
    }
    // Studies whose first file has another time than Horos took.
    let all: usize = found.values().sum();
    let mut offsets: Vec<i64> = found
        .into_iter()
        .filter(|(_, n)| n * 10 >= all)
        .map(|(o, _)| o)
        .collect();
    offsets.sort_unstable();
    offsets
}

impl Source {
    /// Looks for all files and counts what there is. Blocks: it lists every folder of the
    /// database once, but reads next to nothing of the images.
    pub fn preview(
        &self,
        library: &Library,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Preview> {
        let mut issues = self.issues.clone();
        let mut files = Files::find(self, &mut issues, cancel, progress)?;
        files.tally.not_done = files.paths.len() as u64;
        let planner = Planner::new(self, &files);
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let tables = &self.tables;
        let albums = tables.albums.iter().map(|album| {
            let (plan, studies) = match planner.plan(album) {
                Plan::Album => (AlbumPlan::Album, album.studies.len()),
                Plan::Smart(_) => {
                    let studies = planner.ask(&album.predicate).unwrap_or_default();
                    (AlbumPlan::Smart, studies.len())
                }
                Plan::Refused(why, Some(s)) if !s.is_empty() => (AlbumPlan::Snapshot(why), s.len()),
                Plan::Refused(why, _) => (AlbumPlan::OnlyRule(why), 0),
            };
            (album.name.clone(), plan, studies as u64)
        });
        let albums = albums.collect();
        let studies = |has: &dyn Fn(&crate::source::Study) -> bool| {
            tables.studies.iter().filter(|s| has(s)).count() as u64
        };
        let filled = |t: Option<&str>| t.is_some_and(|t| !t.is_empty());
        let free = fs4::available_space(library.root());
        let roi_files = rois::rows(self);
        let rois = self.rois(library, &files, &roi_files, &mut issues, cancel)?;
        files.strays.reports = reports_below(&files.base, self);
        Ok(Preview {
            studies: tables.studies.len() as u64,
            series: tables.series.len() as u64,
            files: files.tally,
            strays: files.strays,
            bytes: files.bytes,
            free_bytes: free.map_err(Error::io("ask for the free space"))?,
            albums,
            study_comments: studies(&|s| filled(s.text(StudyText::Comment))),
            series_comments: tables
                .series
                .iter()
                .filter(|s| filled(s.comment.as_deref()))
                .count() as u64,
            more_comments: notes(self).len() as u64,
            statuses: studies(&|s| s.state.unwrap_or(0) != 0),
            locks: studies(&|s| s.locked.unwrap_or(0) != 0),
            key_images: tables.images.iter().filter(|i| i.key).count() as u64,
            roi_files: roi_files.len() as u64,
            rois,
            reports: studies(&|s| filled(s.text(StudyText::ReportUrl))),
            not_taken: not_taken(self, &files.base),
            issues,
        })
    }
}

impl Source {
    fn rois(
        &self,
        library: &Library,
        files: &Files,
        rows: &[usize],
        issues: &mut Issues,
        cancel: &AtomicBool,
    ) -> Result<RoiTally> {
        let tables = &self.tables;
        let mut all = RoiTally::default();
        let mut seen = HashSet::new();
        // The images of the study that was asked for last.
        let mut images = (None, HashSet::new());
        for row in rows {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let image = &tables.images[*row];
            let Some(file) = files.of_image[*row].filter(|f| seen.insert(*f)) else {
                continue;
            };
            let path = &files.paths[file];
            let rois = match Rois::read(path) {
                Ok(rois) => rois,
                Err(why) => {
                    issues.add_path(IssueKind::RoiFile(why), path.clone());
                    continue;
                }
            };
            let study = image.series.and_then(|s| tables.series[s].study);
            if images.0 != Some(study) {
                let series = study.into_iter().flat_map(|s| &tables.studies[s].series);
                let own = series.flat_map(|s| &tables.series[*s].images);
                let own = own.filter(|i| files.of_image[**i].is_some());
                let uids = own.map(|i| &*tables.images[*i].sop_uid).collect();
                images = (Some(study), uids);
            }
            // The study as the library has it, when it has the file already.
            let uid = study.and_then(|s| tables.studies[s].text(StudyText::Uid));
            let there = library.files_by_sop_instance_uid(&image.sop_uid)?;
            let there = there
                .iter()
                .find(|f| f.study_instance_uid.as_deref() == uid);
            let there = there.map(|f| f.study);
            let changed = rois::is_changed(library, there, &image.sop_uid, path)?;
            all.add(&rois.count(changed, |asked| {
                if images.1.contains(asked) {
                    return Ok(true);
                }
                let found = library.files_by_sop_instance_uid(asked)?;
                Ok(found.iter().any(|f| Some(f.study) == there))
            })?);
        }
        Ok(all)
    }
}

/// Reports that no study names.
pub(crate) fn reports_below(base: &Folder, source: &Source) -> u64 {
    let all = match base.find(&["REPORTS"]) {
        crate::folder::Lookup::Dir(dir) => base.list(&dir).unwrap_or_default(),
        _ => Vec::new(),
    };
    let named: std::collections::HashSet<_> = source
        .tables
        .studies
        .iter()
        .filter_map(|s| s.text(StudyText::ReportUrl))
        .filter_map(|url| migrate::find_report(base, url).ok())
        .collect();
    let path = |l: crate::folder::Lookup| match l {
        crate::folder::Lookup::File { path, .. } | crate::folder::Lookup::Dir(path) => Some(path),
        _ => None,
    };
    let all = all.into_iter().filter_map(|(_, l)| path(l));
    all.filter(|p| !named.contains(p)).count() as u64
}
