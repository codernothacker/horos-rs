//! ROIs in the library: reading them with their versions, and saving a new one. Everything
//! here waits for files, so it runs on another thread, or at the very end of the program.
//!
//! # A save that is cut off
//! The files of a version belong together. They are written to a folder `NAME.part` below
//! [`FOLDER`], which then becomes `NAME.ready`, and are imported from there: first the
//! brushes, then the report that names them. A `part` is worth nothing and is removed. A
//! `ready` has all of the version and is imported again, which does no harm to what the
//! library has already. So a version is there as a whole or not at all, and the one before
//! stays in any case.

use super::images::{self, Facts, Place};
use super::paper::Sheet;
use super::settings::Settings;
use crate::films;
use crate::tasks::lock;
use chrono::{Datelike, Local, Timelike};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use viewer_engine::{CancelToken, FrameSource};
use viewer_library::{ImageId, Library, Received, StoredFile, StudyId, write_whole};
use viewer_roi::horos::ConvertError;
use viewer_roi::{Channel, Roi, Stats};
use viewer_roi_store::{
    CsvOptions, Fidelity, ImageRois, Origin, Problem, Report, RoiEntry, RoiError, RoiSet, Software,
    Timestamp, Version, csv, is_roi_file, lineages, read, restore_later_kinds, save,
};
use viewer_roi_tools::{ImageKey, RoiId};
use viewer_types::FrameRef;

const SEGMENTATION: &str = "1.2.840.10008.5.1.4.1.1.66.4";
/// In the library folder.
const FOLDER: &str = "roi-saving";

/// One save at a time. A folder that is `ready` while this is held was left behind.
static SAVING: Mutex<()> = Mutex::new(());

/// An ROI of a file, and the image it is on.
#[derive(Clone, Debug)]
pub struct Found {
    pub place: Place,
    pub roi: Roi,
    pub uid: Option<String>,
}

/// One of several states of the same set of ROIs.
#[derive(Clone, Debug)]
pub struct Choice {
    /// When and how many. Names nobody.
    pub title: String,
    pub rois: Vec<Found>,
}

/// Everything that the files of a study say.
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub rois: Vec<Found>,
    /// Two people changed the same set. One of these is to be chosen, or all are.
    pub choices: Vec<Choice>,
    /// The versions that the next save follows.
    pub before: Vec<Version>,
    /// For the user, in one notice.
    pub notes: Vec<String>,
    /// ROIs that exist in the files and cannot be shown. The next version would not have them.
    pub left_out: usize,
    /// All files that were looked at.
    pub files: HashSet<ImageId>,
    pub facts: Vec<(Place, Arc<Facts>)>,
}

/// What is to be saved: all of it, as the user sees it.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub images: Vec<ImageSnapshot>,
    /// Any image of the study, for its header when no ROI is left.
    pub any: Option<Place>,
    pub before: Vec<Version>,
    /// The files with ROIs that the user has seen. A save that finds others does nothing.
    /// `None` saves in any case, so that both are there as versions in conflict.
    pub known: Option<HashSet<ImageId>>,
}

#[derive(Clone)]
pub struct ImageSnapshot {
    pub key: ImageKey,
    pub place: Place,
    pub facts: Option<Arc<Facts>>,
    pub rois: Vec<RoiSnapshot>,
}

#[derive(Clone)]
pub struct RoiSnapshot {
    pub id: RoiId,
    pub roi: Arc<Roi>,
    pub uid: Option<String>,
    pub stats: Option<Stats>,
}

#[derive(Clone, Debug, Default)]
pub struct Saved {
    /// One, or of merged studies one for each that has ROIs.
    pub versions: Vec<Version>,
    /// The identity that each ROI has in all versions.
    pub uids: Vec<(RoiId, String)>,
    /// ROIs that lie partly outside their image.
    pub clipped: usize,
    pub files: Vec<ImageId>,
}

/// Why nothing was saved. The texts name nobody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveFailure {
    Locked,
    /// The library has ROIs of somebody else that nobody has seen here.
    Outdated,
    Other(String),
}

impl std::fmt::Display for SaveFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Locked => "the study is locked",
            Self::Outdated => "somebody else has saved ROIs of this study",
            Self::Other(why) => why,
        })
    }
}

fn other(e: impl ToString) -> SaveFailure {
    SaveFailure::Other(e.to_string())
}

/// The ROIs of one study in the library.
#[derive(Clone)]
pub struct Store {
    pub library: Library,
    pub study: StudyId,
}

/// The measurements of a study as they were saved last.
#[derive(Default)]
pub struct SavedRois {
    /// With the values, if they were asked for.
    pub set: Option<RoiSet>,
    /// The same ROIs, to be drawn.
    pub sheet: Sheet,
    /// What is not among them.
    pub notes: Vec<String>,
    /// How many are on other images than those that were asked for.
    pub elsewhere: usize,
}

/// Reads the ROIs for a document, and measures them if that is wanted. Only those on the images
/// that are given, or all.
pub fn measured(
    library: &Library,
    study: StudyId,
    values: bool,
    images: Option<&HashSet<ImageId>>,
) -> Result<SavedRois, String> {
    let store = Store {
        library: library.clone(),
        study,
    };
    let mut loaded = store.load()?;
    let mut notes = std::mem::take(&mut loaded.notes);
    let mut choices = std::mem::take(&mut loaded.choices);
    let mut elsewhere = 0;
    if let Some(images) = images {
        let all = loaded.rois.len();
        loaded.rois.retain(|r| images.contains(&r.place.image));
        loaded.facts.retain(|f| images.contains(&f.0.image));
        elsewhere = all - loaded.rois.len();
        for choice in &mut choices {
            choice.rois.retain(|r| images.contains(&r.place.image));
        }
        choices.retain(|c| !c.rois.is_empty());
    }
    if !choices.is_empty() {
        let numbers: Vec<String> = choices.iter().map(|c| c.rois.len().to_string()).collect();
        notes.push(format!(
            "There are {} versions of the same ROIs, with {} of them. None of these is in the \
             document. Open the study and choose one, then begin a new report.",
            numbers.len(),
            numbers.join(" and ")
        ));
    }
    let settings = Settings {
        shown: true,
        values: true,
        ..Settings::default()
    };
    let sheet = Sheet::of(loaded.clone(), &settings);
    if loaded.rois.is_empty() || !values {
        return Ok(SavedRois {
            set: None,
            sheet,
            notes,
            elsewhere,
        });
    }
    let mut images: Vec<ImageSnapshot> = Vec::new();
    // Only to have ids.
    let mut ids = viewer_roi_tools::Document::new(Default::default());
    for found in loaded.rois {
        let at = images.iter().position(|i| i.place == found.place);
        let at = at.unwrap_or_else(|| {
            let known = loaded.facts.iter().find(|f| f.0 == found.place);
            images.push(ImageSnapshot {
                key: ImageKey(images.len() as _),
                facts: known.map(|f| Arc::clone(&f.1)),
                place: found.place,
                rois: Vec::new(),
            });
            images.len() - 1
        });
        let key = images[at].key;
        images[at]
            .rois
            .extend(
                ids.load(key, [found.roi.clone()])
                    .into_iter()
                    .map(|id| RoiSnapshot {
                        id,
                        roi: Arc::new(found.roi.clone()),
                        uid: found.uid.clone(),
                        stats: None,
                    }),
            );
    }
    let snapshot = Snapshot {
        images,
        ..Snapshot::default()
    };
    let mut set = store.set(&snapshot).map_err(|e| e.to_string())?;
    // As on the image, where an open line has no values of what it would enclose.
    let all = set.images.iter_mut().flat_map(|i| &mut i.rois);
    for entry in all.filter(|e| !super::values::shows_pixels(&e.roi.shape)) {
        entry.stats = None;
    }
    Ok(SavedRois {
        set: Some(set),
        sheet,
        notes,
        elsewhere,
    })
}

/// By file and frame. Of ROIs with several versions, those of all of them.
pub fn images_with_rois(
    library: &Library,
    study: StudyId,
) -> Result<HashSet<(ImageId, u32)>, String> {
    let store = Store {
        library: library.clone(),
        study,
    };
    let loaded = store.load()?;
    let of_choices = loaded.choices.iter().flat_map(|c| &c.rois);
    let places = loaded.rois.iter().chain(of_choices).map(|f| &f.place);
    Ok(places.map(|p| (p.image, p.source.frame)).collect())
}

struct Files {
    all: Vec<StoredFile>,
    by_uid: HashMap<String, usize>,
}

impl Files {
    fn new(all: Vec<StoredFile>) -> Self {
        let uid = |(i, f): (usize, &StoredFile)| Some((f.sop_instance_uid.clone()?, i));
        let by_uid = all.iter().enumerate().filter_map(uid).collect();
        Self { all, by_uid }
    }

    fn get(&self, uid: &str) -> Option<&StoredFile> {
        self.all.get(*self.by_uid.get(uid)?)
    }

    fn is_roi(file: &StoredFile) -> bool {
        file.sop_class_uid.as_deref().is_some_and(is_roi_file)
    }
}

impl Store {
    /// The files that can hold ROIs. Quick enough to look whether there are new ones.
    pub fn files(&self) -> Result<HashSet<ImageId>, String> {
        let files = self.library.study_files(self.study);
        let files = files.map_err(|e| e.to_string())?;
        let found = files.iter().filter(|f| Files::is_roi(f));
        Ok(found.map(|f| f.image).collect())
    }

    pub fn load(&self) -> Result<Loaded, String> {
        {
            let _one = lock(&SAVING);
            // What is left goes on waiting when it cannot be imported now.
            let _ = self.recover();
        }
        let files = self.library.study_files(self.study);
        let files = Files::new(files.map_err(|e| e.to_string())?);
        let mut out = Loaded::default();
        let mut asked = HashSet::new();
        let mut reports = Vec::new();
        let mut unreadable = 0;
        let (masks, texts): (Vec<_>, Vec<_>) = (files.all.iter())
            .filter(|f| Files::is_roi(f))
            .partition(|f| f.sop_class_uid.as_deref() == Some(SEGMENTATION));
        out.files = masks.iter().chain(&texts).map(|f| f.image).collect();
        for file in &texts {
            let mut fetch = |uid: &str| {
                asked.insert(uid.to_owned());
                std::fs::read(&files.get(uid)?.path).ok()
            };
            let Ok(bytes) = std::fs::read(&file.path) else {
                unreadable += 1;
                continue;
            };
            match read(bytes, &mut fetch) {
                Ok(report) => reports.push(report),
                Err(_) => unreadable += 1,
            }
        }
        let ours: HashSet<String> = (reports.iter())
            .filter(|r| r.version.written_here)
            .filter_map(|r| r.version.segmentation_series_uid.clone())
            .collect();
        for file in &masks {
            // Those that belong to a report came with it.
            let uid = file.sop_instance_uid.as_deref().unwrap_or_default();
            if asked.contains(uid) {
                continue;
            }
            let report = std::fs::read(&file.path).ok();
            match report.map(|bytes| read(bytes, &mut |_| None)) {
                Some(Ok(r)) if ours.contains(&r.version.series_instance_uid) => {}
                Some(Ok(report)) => reports.push(report),
                _ => unreadable += 1,
            }
        }
        if unreadable > 0 {
            let text = "could not be read. They stay in the library as they are.";
            let what = count(
                unreadable,
                "file that may hold ROIs",
                "files that may hold ROIs",
            );
            out.notes.push(format!("{what} {text}"));
        }
        // Reports of other kinds, for example about the dose.
        reports
            .retain(|r| r.version.written_here || !r.images.is_empty() || !r.problems.is_empty());
        self.sort_out(reports, &files, &mut out);
        Ok(out)
    }

    /// Takes the newest version of each set.
    fn sort_out(&self, mut reports: Vec<Report>, files: &Files, out: &mut Loaded) {
        let versions: Vec<Version> = reports.iter().map(|r| r.version.clone()).collect();
        let mut finder = Finder {
            files,
            images: films::source(),
            known: HashMap::new(),
            missing: 0,
        };
        let mut told = Told::default();
        let mut choices: Vec<Choice> = Vec::new();
        let mut restored = 0;
        for set in lineages(&versions) {
            restored += restore_later_kinds(&mut reports, &set);
            out.before
                .extend(set.heads.iter().map(|i| versions[*i].clone()));
            let mut heads = Vec::new();
            for i in &set.heads {
                let rois = finder.place(&reports[*i]);
                told.hear(&reports[*i]);
                heads.push(Choice {
                    title: title(&reports[*i], rois.len()),
                    rois,
                });
            }
            if set.is_conflict() {
                // Several sets in conflict at once are one question. That is very rare.
                choices.append(&mut heads);
            } else if let Some(head) = heads.pop() {
                out.rois.extend(head.rois);
            }
        }
        out.choices = choices;
        if restored > 0 {
            let what = count(restored, "ROI is", "ROIs are");
            out.notes.push(format!(
                "{what} here as drawn. An earlier release of this program had saved only the \
                 lines of it."
            ));
        }
        out.left_out = finder.missing + told.lost;
        if finder.missing > 0 {
            let text = "on an image that is not in the library, so nothing is shown of";
            let them = if finder.missing == 1 { "it" } else { "them" };
            let what = count(finder.missing, "ROI is", "ROIs are");
            out.notes.push(format!("{what} {text} {them}."));
        }
        told.say(&mut out.notes);
        let known = finder.known.into_values().flatten();
        out.facts = known.collect();
    }

    /// Saves everything as a new version. The files that were there stay as they are.
    ///
    /// Of merged studies each keeps the ROIs on its own images, as if they were not merged:
    /// then they stay with them when the studies are parted again, and never get into a file
    /// of another patient.
    pub fn save(&self, snapshot: &Snapshot) -> Result<Saved, SaveFailure> {
        let files = self.library.study_files(self.study).map_err(other)?;
        let owner: HashMap<ImageId, StudyId> = files.iter().map(|f| (f.image, f.study)).collect();
        let mut parts: Vec<StudyId> = Vec::new();
        for file in &files {
            if !parts.contains(&file.study) {
                parts.push(file.study);
            }
        }
        if parts.iter().all(|p| *p == self.study) {
            return self.save_until(snapshot, Stop::Never);
        }
        let row = self.library.study(self.study).map_err(other)?;
        if row.is_some_and(|r| r.locked) {
            return Err(SaveFailure::Locked);
        }
        let uids: HashMap<&str, StudyId> = files
            .iter()
            .filter_map(|f| Some((f.sop_instance_uid.as_deref()?, f.study)))
            .collect();
        let mut all: Option<Saved> = None;
        for part in parts {
            let own = |image: &ImageId| owner.get(image).copied().unwrap_or(self.study) == part;
            let mut wanted = snapshot.clone();
            wanted.images.retain(|i| own(&i.place.image));
            let of_part = |v: &Version| uids.get(v.sop_instance_uid.as_str()) == Some(&part);
            wanted.before.retain(of_part);
            if let Some(known) = &mut wanted.known {
                known.retain(own);
            }
            wanted.any = wanted
                .images
                .first()
                .map(|i| i.place.clone())
                .or(wanted.any.filter(|p| own(&p.image)))
                .or_else(|| {
                    let first = files.iter().find(|f| f.study == part && f.has_pixels)?;
                    Some(Place {
                        image: first.image,
                        source: FrameRef {
                            path: first.path.clone(),
                            frame: 0,
                        },
                    })
                });
            let store = Self {
                library: self.library.clone(),
                study: part,
            };
            let saved = store.save_changed(&wanted)?;
            match &mut all {
                None => all = Some(saved),
                Some(all) => {
                    all.versions.extend(saved.versions);
                    all.uids.extend(saved.uids);
                    all.clipped += saved.clipped;
                    all.files.extend(saved.files);
                }
            }
        }
        Ok(all.unwrap_or_default())
    }

    /// Writes nothing when the library has exactly this already.
    fn save_changed(&self, snapshot: &Snapshot) -> Result<Saved, SaveFailure> {
        let there = self.load().map_err(SaveFailure::Other)?;
        let wanted = snapshot.images.iter().flat_map(|i| {
            let place = |r| (&i.place, r);
            i.rois.iter().map(place)
        });
        let wanted: Vec<(&Place, &RoiSnapshot)> = wanted.collect();
        let same = |(place, roi): &(&Place, &RoiSnapshot)| {
            there.rois.iter().any(|f| {
                f.place == **place && f.uid.is_some() && f.uid == roi.uid && f.roi == *roi.roi
            })
        };
        let same = there.choices.is_empty()
            && there.left_out == 0
            && there.rois.len() == wanted.len()
            && wanted.iter().all(same);
        if !same {
            return self.save_until(snapshot, Stop::Never);
        }
        let known = snapshot.known.as_ref();
        if known.is_some_and(|known| there.files.iter().any(|f| !known.contains(f))) {
            return Err(SaveFailure::Outdated);
        }
        let uids = wanted.iter();
        Ok(Saved {
            versions: there.before,
            uids: uids
                .filter_map(|w| Some((w.1.id, w.1.uid.clone()?)))
                .collect(),
            clipped: 0,
            files: Vec::new(),
        })
    }

    pub(super) fn save_until(&self, snapshot: &Snapshot, stop: Stop) -> Result<Saved, SaveFailure> {
        let _one = lock(&SAVING);
        let row = self.library.study(self.study).map_err(other)?;
        if row
            .ok_or(other("the study is not in the library any more"))?
            .locked
        {
            return Err(SaveFailure::Locked);
        }
        let mut before = snapshot.before.clone();
        // A save that failed may have left a version that nobody knows yet.
        let (versions, mut files) = self.recover()?;
        if let Some(known) = &snapshot.known {
            let now = self.files().map_err(SaveFailure::Other)?;
            if now.iter().any(|f| !known.contains(f) && !files.contains(f)) {
                return Err(SaveFailure::Outdated);
            }
        }
        for version in versions {
            if !before
                .iter()
                .any(|b| b.sop_instance_uid == version.sop_instance_uid)
            {
                before.retain(|b| !version.predecessors.contains(&b.sop_instance_uid));
                before.push(version);
            }
        }
        let set = self.set(snapshot)?;
        let saved = save(&set, &before, &software(), now()?).map_err(other)?;
        // Read again before anything is kept: it has to be exactly what the user drew.
        let masks: HashMap<&str, &[u8]> = saved
            .segmentations
            .iter()
            .map(|f| (f.sop_instance_uid.as_str(), &f.bytes[..]))
            .collect();
        let again = read(saved.report.bytes.clone(), &mut |uid| {
            masks.get(uid).map(|b| b.to_vec())
        });
        let again = again.map_err(other)?;
        let uids = same(snapshot, &again).ok_or(other("the ROIs were not written correctly"))?;

        let new = saved.segmentations.iter().chain([&saved.report]);
        let new: Vec<&[u8]> = new.map(|f| &f.bytes[..]).collect();
        let folder = self.folder();
        let part = folder.join(format!("{}.part", saved.report.sop_instance_uid));
        let ready = part.with_extension("ready");
        let written = write_files(&part, &new, stop).and_then(|()| {
            if stop == Stop::Written {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            std::fs::rename(&part, &ready)
        });
        if let Err(e) = written {
            if stop == Stop::Never {
                let _ = std::fs::remove_dir_all(&part);
            }
            return Err(SaveFailure::Other(match e.kind() {
                std::io::ErrorKind::StorageFull => "the disk is full".into(),
                kind => format!("the files could not be written: {kind}"),
            }));
        }
        files.extend(self.take_in(&ready, stop)?);
        Ok(Saved {
            versions: vec![again.version],
            uids,
            clipped: saved.clipped.len(),
            files,
        })
    }

    fn folder(&self) -> PathBuf {
        self.library.root().join(FOLDER)
    }

    /// Gives a folder that is ready to the library, and removes it.
    fn take_in(&self, ready: &Path, stop: Stop) -> Result<Vec<ImageId>, SaveFailure> {
        let entries = std::fs::read_dir(ready).map_err(|e| other(e.kind()))?;
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        // By number, and the report comes last.
        files.sort();
        let mut images = Vec::new();
        for (n, file) in files.iter().enumerate() {
            if stop == Stop::Imported(n) {
                return Err(other("stopped"));
            }
            match self.library.import_received(file).map_err(other)? {
                Received::Imported { image, .. }
                | Received::Duplicate { image, .. }
                | Received::Conflict { image, .. } => images.push(image),
                Received::Quarantined(problem) => return Err(other(problem)),
                Received::AlreadyTaken => return Err(other("a file of the ROIs is gone")),
            }
        }
        if stop == Stop::Imported(files.len()) {
            return Err(other("stopped"));
        }
        let _ = std::fs::remove_dir_all(ready);
        Ok(images)
    }

    /// Finishes what was cut off. Returns the versions of this study among it, and all files.
    /// Call it only with [`SAVING`] locked.
    fn recover(&self) -> Result<(Vec<Version>, Vec<ImageId>), SaveFailure> {
        let mut found = Vec::new();
        let mut files = Vec::new();
        let study = self.library.study(self.study).ok().flatten();
        let study = study.and_then(|s| s.study_instance_uid);
        let Ok(entries) = std::fs::read_dir(self.folder()) else {
            return Ok((found, files));
        };
        for path in entries.flatten().map(|e| e.path()) {
            match path.extension().and_then(|e| e.to_str()) {
                Some("part") => {
                    let _ = std::fs::remove_dir_all(&path);
                }
                Some("ready") => {
                    let Ok(report) = std::fs::read(path.join(REPORT)) else {
                        // It was the last one, and the library has it.
                        let _ = std::fs::remove_dir_all(&path);
                        continue;
                    };
                    let version = read(report, &mut |_| None).ok().map(|r| r.version);
                    let here = |v: &Version| Some(&v.study_instance_uid) == study.as_ref();
                    let version = version.filter(here);
                    match self.take_in(&path, Stop::Never) {
                        Ok(images) => files.extend(images),
                        // Those of another study are no reason to refuse this one.
                        Err(_) if version.is_none() => continue,
                        Err(e) => return Err(e),
                    }
                    found.extend(version);
                }
                _ => {}
            }
        }
        Ok((found, files))
    }

    /// Writes the values of the ROIs as a table. Another file of this name is replaced only
    /// when the new one is complete.
    pub fn write_table(
        &self,
        snapshot: &Snapshot,
        options: CsvOptions,
        path: &Path,
    ) -> Result<usize, String> {
        let set = self.set(snapshot).map_err(|e| e.to_string())?;
        let bytes = csv(&set, options);
        write_whole(path, &bytes).map_err(|e| e.kind().to_string())?;
        Ok(set.images.iter().map(|i| i.rois.len()).sum())
    }

    fn set(&self, snapshot: &Snapshot) -> Result<RoiSet, SaveFailure> {
        let images = films::source();
        let mut header = None;
        let mut out = Vec::new();
        for image in &snapshot.images {
            let facts = match &image.facts {
                Some(facts) => Arc::clone(facts),
                None => Arc::new(Facts::read(image.key, &image.place, &images).map_err(other)?),
            };
            header = header.or_else(|| facts.study.clone());
            let missing =
                |r: &RoiSnapshot| r.stats.is_none() && super::values::has_pixels(&r.roi.shape);
            let frame = (image.rois.iter().any(missing))
                .then(|| {
                    images
                        .decode(&image.place.source, &CancelToken::default())
                        .ok()
                })
                .flatten();
            let entry = |r: &RoiSnapshot| {
                let made = || (r.roi.statistics(&frame.as_ref()?.frame, Channel::Value)).ok();
                RoiEntry {
                    roi: Roi::clone(&r.roi),
                    uid: r.uid.clone(),
                    stats: r.stats.or_else(made),
                }
            };
            out.push(ImageRois {
                image: facts.source.clone(),
                rois: image.rois.iter().map(entry).collect(),
            });
        }
        if let (None, Some(any)) = (&header, &snapshot.any) {
            let facts = Facts::read(ImageKey(0), any, &images).map_err(other)?;
            header = facts.study.clone();
        }
        let missing = "the images have no Study Instance UID, so ROIs cannot belong to them";
        Ok(RoiSet {
            header: header.ok_or(other(missing))?,
            images: out,
        })
    }
}

/// For the tests: where a save is cut off, as if the program had been killed.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Stop {
    Never,
    /// With this many files written.
    Writing(usize),
    /// Before they count as ready.
    Written,
    /// With this many files in the library.
    Imported(usize),
}

/// Behind the numbers in the order of the names.
const REPORT: &str = "report.dcm";

fn write_files(folder: &Path, files: &[&[u8]], stop: Stop) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let last = files.len() - 1;
    for (i, bytes) in files.iter().enumerate() {
        if stop == Stop::Writing(i) {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let name = if i == last {
            REPORT.into()
        } else {
            format!("{i:06}.dcm")
        };
        let mut file = std::fs::File::create(folder.join(name))?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    Ok(())
}

/// The tracking UIDs, if the file has the same ROIs on the same images.
fn same(snapshot: &Snapshot, report: &Report) -> Option<Vec<(RoiId, String)>> {
    if !report.problems.is_empty() {
        return None;
    }
    let with_rois = snapshot.images.iter().filter(|i| !i.rois.is_empty());
    let with_rois: Vec<_> = with_rois.collect();
    if with_rois.len() != report.images.len() {
        return None;
    }
    let mut uids = Vec::new();
    for (ours, theirs) in with_rois.iter().zip(&report.images) {
        if ours.rois.len() != theirs.rois.len() || ours.place.source.frame != theirs.image.frame {
            return None;
        }
        for (ours, loaded) in ours.rois.iter().zip(&theirs.rois) {
            if loaded.fidelity != Fidelity::Exact || loaded.roi != *ours.roi {
                return None;
            }
            uids.push((ours.id, loaded.uid.clone()?));
        }
    }
    Some(uids)
}

fn software() -> Software {
    Software {
        name: "Viewer".into(),
        manufacturer: "Viewer".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn now() -> Result<Timestamp, SaveFailure> {
    let t = Local::now();
    let small = |v: u32| v as u8;
    let year = u16::try_from(t.year()).unwrap_or_default();
    // A leap second counts as 59.
    Timestamp::new(
        year,
        small(t.month()),
        small(t.day()),
        small(t.hour()),
        small(t.minute()),
        small(t.second().min(59)),
    )
    .ok_or(other("the clock of the computer is wrong"))
}

fn title(report: &Report, rois: usize) -> String {
    let t = &report.version.created;
    let part = |from: usize, to: usize| t.get(from..to).unwrap_or("??");
    let when = format!(
        "{}-{}-{} {}:{}",
        part(0, 4),
        part(4, 6),
        part(6, 8),
        part(8, 10),
        part(10, 12)
    );
    format!("Of {when}, {}", count(rois, "ROI", "ROIs"))
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

type Known = (Place, Arc<Facts>);

/// Finds the images that ROIs belong to.
struct Finder<'a> {
    files: &'a Files,
    images: films::Source,
    known: HashMap<(ImageId, u32), Option<Known>>,
    /// ROIs whose image is not there.
    missing: usize,
}

impl Finder<'_> {
    fn place(&mut self, report: &Report) -> Vec<Found> {
        let mut out = Vec::new();
        for image in &report.images {
            let frame = image.image.frame;
            let file = self.files.get(&image.image.sop_instance_uid);
            let place = file.map(|f| Place {
                image: f.image,
                source: FrameRef {
                    path: f.path.clone(),
                    frame,
                },
            });
            let images = &self.images;
            let known = place.and_then(|place| {
                let known = self.known.entry((place.image, frame)).or_insert_with(|| {
                    // The key is given by whoever takes the facts over.
                    let facts = Facts::read(ImageKey(u64::MAX), &place, images).ok()?;
                    Some((place.clone(), Arc::new(facts)))
                });
                known.as_ref().map(|k| k.0.clone())
            });
            match known {
                Some(place) => out.extend(image.rois.iter().map(|r| Found {
                    place: place.clone(),
                    roi: r.roi.clone(),
                    uid: r.uid.clone(),
                })),
                None => self.missing += image.rois.len(),
            }
        }
        out
    }
}

/// Collects what is not as it was drawn, for one notice about all files.
#[derive(Default)]
struct Told {
    /// Horos kinds that we do not have, and how many.
    kinds: Vec<(String, usize)>,
    /// By their text.
    problems: Vec<(String, usize)>,
    fidelity: HashMap<&'static str, usize>,
    unknown_smoothing: usize,
    lost: usize,
}

fn add(list: &mut Vec<(String, usize)>, text: String) {
    match list.iter_mut().find(|p| p.0 == text) {
        Some(p) => p.1 += 1,
        None => list.push((text, 1)),
    }
}

impl Told {
    fn hear(&mut self, report: &Report) {
        for problem in &report.problems {
            match problem {
                Problem::Roi {
                    error: RoiError::Convert(ConvertError::UnsupportedKind(kind)),
                    ..
                } => {
                    self.lost += 1;
                    add(&mut self.kinds, super::horos_file::kind_name(*kind));
                }
                Problem::Roi { error, .. } => {
                    self.lost += 1;
                    add(&mut self.problems, format!("ROI left out: {error}"));
                }
                Problem::OnWholeSeries { .. } => {
                    let text =
                        "ROI was shown on all images of its series in Horos, and is on one here";
                    add(&mut self.problems, text.into());
                }
                Problem::Unsupported { .. } => {
                    self.lost += 1;
                    let text = "ROI left out: its kind of region is not supported";
                    add(&mut self.problems, text.into());
                }
                Problem::NoImage { .. } => {
                    self.lost += 1;
                    let text = "ROI left out: it does not say which image it belongs to";
                    add(&mut self.problems, text.into());
                }
                Problem::SegmentMissing { .. } => {
                    self.lost += 1;
                    let text = "ROI left out: its brush was not found";
                    add(&mut self.problems, text.into());
                }
                Problem::SeveralFrames { .. } => {
                    let text = "ROI belongs to several images, and is shown on the first";
                    add(&mut self.problems, text.into());
                }
                // Part of the file was not read, and nobody knows how much.
                Problem::TooLarge => {
                    self.lost += 1;
                    add(&mut self.problems, problem.to_string());
                }
                Problem::SegmentationMissing { .. } => {
                    let text = "file with brush ROIs is missing or cannot be read";
                    add(&mut self.problems, text.into());
                }
                other => add(&mut self.problems, other.to_string()),
            }
        }
        for roi in report.images.iter().flat_map(|i| &i.rois) {
            let text = match roi.fidelity {
                Fidelity::Exact if roi.text_changed => {
                    "has a name or comment that another program changed"
                }
                Fidelity::Exact => "",
                Fidelity::Changed => "was changed by another program; its outline is shown",
                Fidelity::NewerFormat => {
                    "was written by a newer version of this program; colour and curve are not known"
                }
                Fidelity::PublicOnly => {
                    "comes from another program; colour and curve are not known"
                }
                Fidelity::SegmentationMissing => "has no brush file; its pixels were not checked",
                Fidelity::Imported => "was taken over from Horos or OsiriX",
            };
            if !text.is_empty() {
                *self.fidelity.entry(text).or_default() += 1;
            }
            if roi.roi.smoothing_unknown() && report.origin == Origin::Horos {
                self.unknown_smoothing += 1;
            }
        }
    }

    fn say(self, notes: &mut Vec<String>) {
        if !self.kinds.is_empty() {
            let kinds: Vec<_> = self
                .kinds
                .iter()
                .map(|(k, n)| format!("{k} ({n})"))
                .collect();
            let all = self.kinds.iter().map(|k| k.1).sum();
            notes.push(format!(
                "{} of Horos cannot be shown, because this program does not have the kind: {}. \
                 The Horos file stays in the library.",
                count(all, "ROI", "ROIs"),
                kinds.join(", ")
            ));
        }
        let mut fidelity: Vec<_> = self.fidelity.into_iter().collect();
        fidelity.sort_unstable();
        for (text, n) in fidelity {
            notes.push(format!("{}: each {text}.", count(n, "ROI", "ROIs")));
        }
        if self.unknown_smoothing > 0 {
            notes.push(format!(
                "{}: Horos did not note whether the outline is a smooth curve. It is taken as \
                 one, so length and area can differ a little from Horos.",
                count(self.unknown_smoothing, "outline", "outlines")
            ));
        }
        notes.extend(
            self.problems
                .into_iter()
                .map(|(text, n)| format!("{n} x {text}.")),
        );
    }
}

impl Loaded {
    /// The facts, with the key that the image has in the open study.
    pub fn take_facts(&mut self, images: &mut images::Images) {
        for (place, facts) in self.facts.drain(..) {
            let key = images.key(&place);
            if images.facts(key).is_some() {
                continue;
            }
            let facts = Arc::try_unwrap(facts).unwrap_or_else(|f| Facts {
                source: f.source.clone(),
                info: f.info.clone(),
                header: f.header.clone(),
                study: f.study.clone(),
                in_file: f.in_file,
            });
            let mut facts = facts;
            facts.info.key = key;
            images.learn(key, images::Known::Yes(Arc::new(facts)));
        }
    }
}
