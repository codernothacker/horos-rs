//! De-identified copies of studies in a folder. Nothing here draws.
//!
//! The copies go into a new folder whose name says that they are not finished. It loses that
//! part when the user has looked at the files that may still name the patient.

use crate::roi::copies;
use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use viewer_deid::{Dates, Error, NewPatient, Profile, Session, Warning};
use viewer_library::{Library, SeriesId, StoredFile, StudyId};
use viewer_roi_store::{RoiCopies, Summary};

const SEGMENTATION: &str = "1.2.840.10008.5.1.4.1.1.66.4";

const NOT_FINISHED: &str = " - not finished";

#[derive(Clone)]
pub struct Order {
    pub studies: Vec<StudyId>,
    pub profile: Profile,
    pub rois: copies::Wanted,
    /// The new folder is made in this one.
    pub folder: PathBuf,
    /// Where to write what links the copies to the patients. Only when the user wants it.
    pub mapping: Option<PathBuf>,
    /// What the copies call the patients. Those that are not here get a code.
    pub names: HashMap<StudyId, NewPatient>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Remark {
    /// A copy that a person has to look at.
    Look(Vec<Warning>),
    /// There is no copy, and why.
    LeftOut(String),
}

/// One file. Numbered as in the folder, so that nothing names the patient.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub study: u32,
    pub series: u32,
    pub file: u32,
    /// For showing the original.
    pub source: (StudyId, SeriesId),
    pub remark: Remark,
}

impl Item {
    pub fn path(&self) -> String {
        name(self.study, self.series, self.file)
    }

    pub fn text(&self) -> String {
        match &self.remark {
            Remark::Look(warnings) => {
                let texts: Vec<_> = warnings.iter().map(Warning::to_string).collect();
                texts.join("; ")
            }
            Remark::LeftOut(why) => format!("not exported: {why}"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// None when it did not even begin.
    pub folder: Option<PathBuf>,
    pub total: u32,
    pub written: u32,
    pub items: Vec<Item>,
    pub rois: Summary,
    /// Why it ended early.
    pub stopped: Option<String>,
    /// Whether the mapping was written, if one was wanted.
    pub mapping: Option<Result<(), String>>,
}

impl Outcome {
    fn refused(why: impl Into<String>) -> Self {
        Self {
            stopped: Some(why.into()),
            ..Self::default()
        }
    }

    /// Everything went well and no file needs a look.
    pub fn is_clean(&self) -> bool {
        self.stopped.is_none()
            && self.items.is_empty()
            && self.written > 0
            && self.mapping.as_ref().is_none_or(Result::is_ok)
    }
}

fn name(study: u32, series: u32, file: u32) -> String {
    format!("study{study:03}/series{series:03}/{file:05}.dcm")
}

/// What is taken out and what stays with these choices, for the user.
pub fn effects(p: &Profile) -> (Vec<&'static str>, Vec<&'static str>) {
    let mut removed = vec![
        "Name, ID and birth date of the patient. Name and ID are replaced by a made-up code, \
         or by what you type for them.",
        "Accession number, physicians, institution, addresses and telephone numbers",
        "Descriptions of study and series, comments, reasons and other free text",
        "Private attributes of the manufacturers",
    ];
    let mut kept = vec![
        "The pixels as they are, with any text burned into them. Screenshots and ultrasound \
         images often show the name.",
        "The shape of the face, which can be rebuilt from thin slices of the head",
        "Modality, and what is needed to show and measure the images",
    ];
    let mut either = |remove: bool, out: &'static str, keep: &'static str| {
        if remove {
            removed.push(out);
        } else {
            kept.push(keep);
        }
    };
    match p.dates {
        Dates::Remove => either(true, "All dates and times", ""),
        Dates::Shift => {
            let text =
                "The true dates. All dates of a patient move back by the same number of days";
            either(true, text, "");
            either(
                false,
                "",
                "The time between examinations, and the time of day",
            );
        }
        Dates::Keep => either(
            false,
            "",
            "All dates and times, which can identify a patient",
        ),
    }
    either(
        !p.retain_patient_characteristics,
        "Age, sex, size and weight",
        "Age, sex, size and weight",
    );
    either(
        !p.retain_device_identity,
        "Station, serial number and software of the scanner",
        "Station, serial number and software of the scanner",
    );
    either(
        !p.retain_uids,
        "The UIDs. New ones keep the images of a study together",
        "The UIDs, with which others can find the originals",
    );
    either(
        !p.keep_overlays,
        "Overlays",
        "Overlays, which can show the name",
    );
    either(
        !p.allow_structured_reports,
        "Structured reports, which are left out",
        "Structured reports, without their content",
    );
    either(
        !p.allow_encapsulated_documents,
        "Documents such as PDF files, which are left out",
        "Documents, replaced by a blank one",
    );
    either(
        !p.allow_videos,
        "Videos, which are left out",
        "Videos as they are. A name in their pictures, sound or embedded text is not removed and \
         cannot be found.",
    );
    (removed, kept)
}

fn io(e: &std::io::Error) -> String {
    // Without the path, which may name a patient.
    e.kind().to_string()
}

/// Whether one path is the other, or inside it. Both have to exist.
pub fn is_inside(path: &Path, folder: &Path) -> std::io::Result<bool> {
    Ok(fs::canonicalize(path)?.starts_with(fs::canonicalize(folder)?))
}

/// Whether the file that links copies to patients may be written there.
pub fn check_mapping(mapping: &Path, library: &Library) -> Result<(), &'static str> {
    if mapping.symlink_metadata().is_ok() {
        return Err("The file for the link to the patients exists already. Choose a new name.");
    }
    let inside = mapping.parent().map(|p| is_inside(p, library.root()));
    match inside {
        Some(Ok(false)) => Ok(()),
        _ => Err("The file for the link to the patients cannot be written there."),
    }
}

/// Makes a folder that did not exist before.
fn new_folder(parent: &Path) -> std::io::Result<PathBuf> {
    let time = chrono::Local::now().format("%Y-%m-%d %H.%M");
    for n in 1..1000 {
        let number = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let name = format!("De-identified {time}{number}");
        let (finished, folder) = (parent.join(&name), parent.join(name + NOT_FINISHED));
        if finished.symlink_metadata().is_ok() {
            continue;
        }
        match fs::create_dir(&folder) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|()| folder),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Problems of the disk stop everything. Others are about one file.
fn stops(e: &Error) -> bool {
    matches!(e, Error::Random)
        || matches!(e, Error::Io { action, .. } if *action != "read the source")
}

/// Makes the copies. `progress` is told how many files of all are done and says whether to go
/// on.
pub fn run(library: &Library, order: &Order, progress: impl FnMut(u32, u32) -> bool) -> Outcome {
    match is_inside(&order.folder, library.root()) {
        Ok(false) => {}
        Ok(true) => {
            let why = "This folder belongs to the library. Choose one outside of it.";
            return Outcome::refused(why);
        }
        Err(e) => return Outcome::refused(format!("The folder cannot be used: {}", io(&e))),
    }
    if let Some(Err(why)) = order.mapping.as_ref().map(|m| check_mapping(m, library)) {
        return Outcome::refused(why);
    }
    let folder = match new_folder(&order.folder) {
        Ok(folder) => folder,
        Err(e) => return Outcome::refused(format!("The folder cannot be made: {}", io(&e))),
    };
    copy(library, order, folder, progress)
}

fn copy(
    library: &Library,
    order: &Order,
    folder: PathBuf,
    mut progress: impl FnMut(u32, u32) -> bool,
) -> Outcome {
    let _held = library.hold_files();
    let mut out = Outcome::default();
    let mut files = Vec::new();
    for study in &order.studies {
        match library.files_by_study(*study) {
            Ok(found) => files.extend(found),
            Err(e) => {
                out.stopped = Some(format!("A study cannot be read: {e}"));
                out.folder = Some(folder);
                return out;
            }
        }
    }
    let files: Vec<_> = files
        .into_iter()
        .map(|(study, found)| {
            let rois = match order.rois.along {
                true => copies::find(&found),
                false => RoiCopies::default(),
            };
            let replaced = |uid: &String| rois.replaces(uid);
            let is_old = |f: &StoredFile| f.sop_instance_uid.as_ref().is_some_and(replaced);
            let (old, found): (Vec<_>, Vec<_>) = found.into_iter().partition(is_old);
            (study, found, old, rois)
        })
        .collect();
    out.total = files.iter().map(|f| f.1.len() as u32).sum();
    let mut session = Session::new(order.profile.clone());
    let mut done = 0;
    'all: for (n, (study, found, old, rois)) in files.iter().enumerate() {
        // Number and files so far of each series, in the order in which they come.
        let mut series: HashMap<(SeriesId, bool), (u32, u32)> = HashMap::new();
        let mut next = |of: SeriesId, new: bool, remark| {
            let next = series.len() as u32 + 1;
            let (number, count) = series.entry((of, new)).or_insert((next, 0));
            *count += 1;
            Item {
                study: n as u32 + 1,
                series: *number,
                file: *count,
                source: (*study, of),
                remark,
            }
        };
        let mut sources = HashMap::new();
        for file in found {
            if !progress(done, out.total) {
                out.stopped = Some("Cancelled".into());
                break 'all;
            }
            let mut item = next(file.series, false, Remark::Look(Vec::new()));
            let target = match place(&folder, &item) {
                Ok(target) => target,
                Err(why) => {
                    out.stopped = Some(why);
                    break 'all;
                }
            };
            let new = order.names.get(study);
            match session.deidentify_file_as(&file.path, &target, new) {
                Ok(report) => {
                    out.written += 1;
                    if let Some(uid) = &file.sop_instance_uid {
                        sources.insert(uid.clone(), file.path.clone());
                    }
                    if !report.warnings.is_empty() {
                        item.remark = Remark::Look(report.warnings);
                        out.items.push(item);
                    }
                }
                Err(e) if stops(&e) => {
                    out.stopped = Some(format!("The copies cannot be written: {e}"));
                    break 'all;
                }
                Err(e) => {
                    item.remark = Remark::LeftOut(e.to_string());
                    out.items.push(item);
                }
            }
            done += 1;
        }
        if rois.is_empty() {
            continue;
        }
        if !progress(done, out.total) {
            out.stopped = Some("Cancelled".into());
            break 'all;
        }
        let series_of = |path: &Path| {
            let old = old.iter().find(|f| f.path == path);
            // One of them, but not without a place.
            old.or(found.first()).map_or(SeriesId(0), |f| f.series)
        };
        let (new, summary) = rois.make(&mut session, &sources, &order.rois.texts);
        out.total += (new.len() + summary.failed.len()) as u32;
        for file in new {
            let is_mask = file.sop_class_uid == SEGMENTATION;
            let of = series_of(&file.source);
            let item = next(of, is_mask, Remark::Look(Vec::new()));
            let written = place(&folder, &item).and_then(|target| {
                let failed = |e| format!("The copies cannot be written: {}", io(&e));
                write_new(&target, &file.bytes).map_err(failed)
            });
            if let Err(why) = written {
                out.stopped = Some(why);
                break 'all;
            }
            out.written += 1;
            done += 1;
        }
        for (path, why) in &summary.failed {
            let remark = Remark::LeftOut(format!("the ROIs could not be copied: {why}"));
            out.items.push(next(series_of(path), false, remark));
            done += 1;
        }
        out.rois.add(summary);
    }
    if let Some(path) = order.mapping.as_ref().filter(|_| out.written > 0) {
        out.mapping = Some(session.save_mapping(path).map_err(|e| e.to_string()));
    }
    progress(done, out.total);
    out.folder = Some(folder);
    out
}

/// Where the copy goes, in a folder that exists.
fn place(folder: &Path, item: &Item) -> Result<PathBuf, String> {
    let target = folder.join(item.path());
    let made = target.parent().map_or(Ok(()), fs::create_dir_all);
    made.map_err(|e| format!("A folder cannot be made: {}", io(&e)))?;
    Ok(target)
}

/// All of it or nothing.
fn write_new(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::File::create_new(target)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = fs::remove_file(target);
    }
    written
}

/// Takes "not finished" from the name of the folder. Returns the new path.
pub fn finish(folder: &Path) -> Result<PathBuf, String> {
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned());
    let name = name.as_deref().and_then(|n| n.strip_suffix(NOT_FINISHED));
    let finished = folder.with_file_name(name.ok_or("This is not a folder of an export.")?);
    if finished.symlink_metadata().is_ok() {
        return Err("A folder with this name exists already.".into());
    }
    match fs::rename(folder, &finished) {
        Ok(()) => Ok(finished),
        Err(e) => Err(format!(
            "The folder cannot be renamed ({}). Close programs that show its files, and try again.",
            io(&e)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::make_test_data;
    use viewer_library::{ImportOptions, StudyQuery};

    fn library(folder: &Path) -> (Library, Vec<StudyId>) {
        let data = folder.join("data");
        make_test_data::pacs::make(&data).unwrap();
        let library = Library::open(folder.join("library")).unwrap();
        let import = library.import(vec![data], ImportOptions::default());
        assert_eq!(import.unwrap().wait().unwrap().failed, 0);
        let mut rows = library.studies(&StudyQuery::default()).unwrap().rows;
        rows.sort_by(|a, b| a.patient_id.cmp(&b.patient_id));
        (library, rows.iter().map(|r| r.id).collect())
    }

    fn order(studies: &[StudyId], folder: &Path) -> Order {
        fs::create_dir_all(folder).unwrap();
        Order {
            studies: studies.to_vec(),
            profile: Profile::default(),
            rois: copies::Wanted::default(),
            folder: folder.to_owned(),
            mapping: None,
            names: HashMap::new(),
        }
    }

    fn files(folder: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out.extend(files(&path));
            } else {
                out.push(path);
            }
        }
        out.sort();
        out
    }

    fn contains(bytes: &[u8], text: &str) -> bool {
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    }

    #[test]
    fn copies_name_nobody_and_burnt_in_text_has_to_be_looked_at() {
        let dir = tempfile::tempdir().unwrap();
        let (library, studies) = library(dir.path());
        let to = dir.path().join("out");
        let mut calls = Vec::new();
        let out = run(&library, &order(&studies, &to), |done, all| {
            calls.push((done, all));
            true
        });
        // Six slices, and a screenshot with burnt-in text and a report in the other study.
        assert_eq!((out.total, out.written, out.stopped.clone()), (8, 7, None));
        assert_eq!((calls[0], *calls.last().unwrap()), ((0, 8), (8, 8)));
        assert!(!out.is_clean());
        let folder = out.folder.clone().unwrap();
        assert!(folder.to_string_lossy().ends_with(NOT_FINISHED));
        let copies = files(&folder);
        assert_eq!(copies.len(), 7);
        for copy in &copies {
            let bytes = fs::read(copy).unwrap();
            for text in ["Example", "EX-2", "19750101", "Only here", "20260501"] {
                assert!(!contains(&bytes, text), "{text}");
                assert!(!copy.to_string_lossy().contains(text));
            }
            assert!(contains(&bytes, "DEID-"));
        }
        let look: Vec<_> = out.items.iter().map(|i| (i.path(), i.text())).collect();
        assert_eq!(look.len(), 2, "{look:?}");
        let burnt = look.iter().find(|l| l.1.contains("burn")).unwrap();
        assert!(folder.join(&burnt.0).exists());
        let report = look.iter().find(|l| l.1.contains("not exported")).unwrap();
        assert!(!folder.join(&report.0).exists());

        let finished = finish(&folder).unwrap();
        assert_eq!(files(&finished).len(), 7);
        assert!(!folder.exists() && !finished.to_string_lossy().contains("not finished"));
        // A second one in the same minute gets its own folder.
        let again = run(&library, &order(&studies, &to), |_, _| true);
        assert_ne!(again.folder.unwrap(), folder);
        assert_eq!(files(&finished).len(), 7);
    }

    #[test]
    fn copies_have_the_names_that_were_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let (library, studies) = library(dir.path());
        let mut order = order(&studies, &dir.path().join("out"));
        let new = |name, id| NewPatient::new(name, id).unwrap();
        order.names.insert(studies[0], new("Übung^Eins", "Case 12"));
        let out = run(&library, &order, |_, _| true);
        let copies = files(&out.folder.unwrap());
        let (one, two): (Vec<_>, Vec<_>) = copies
            .iter()
            .map(|f| viewer_dicom_core::DicomFile::open(f).unwrap())
            .partition(|f| f.metadata().patient_id.as_deref() == Some("Case 12"));
        assert!(!one.is_empty() && !two.is_empty());
        for file in &one {
            let name = file.metadata().patient_name.clone().unwrap();
            assert_eq!(name, "Übung^Eins");
        }
        // The other patient gets a code.
        for file in &two {
            let id = file.metadata().patient_id.clone().unwrap();
            assert!(id.starts_with("DEID-"));
        }

        // The ID of the patient is not taken for a new one: no copy, and it is said.
        order.names.insert(studies[0], new("Case", "ex-2000"));
        let out = run(&library, &order, |_, _| true);
        let refused = |i: &&Item| i.text().contains("says who the patient is");
        assert_eq!(out.items.iter().filter(refused).count(), one.len());
        for copy in files(&out.folder.unwrap()) {
            assert!(!contains(&fs::read(copy).unwrap(), "ex-2000"));
        }
    }

    #[test]
    fn the_library_and_existing_files_are_safe() {
        let dir = tempfile::tempdir().unwrap();
        let (library, studies) = library(dir.path());
        let before = files(library.root()).len();
        for inside in [library.root().to_owned(), library.root().join("new")] {
            let out = run(&library, &order(&studies, &inside), |_, _| true);
            assert!(out.folder.is_none() && out.stopped.unwrap().contains("library"));
        }
        assert_eq!(files(library.root()).len(), before);
        let mut missing = order(&studies, &dir.path().join("out"));
        missing.folder = dir.path().join("missing");
        assert!(run(&library, &missing, |_, _| true).folder.is_none());

        // The link to the patients: only on demand, never over a file, never beside the
        // library's files.
        let mut linked = order(&studies, &dir.path().join("out"));
        let mapping = dir.path().join("link.txt");
        for wrong in [
            library.root().join("link.txt"),
            dir.path().join("no/link.txt"),
        ] {
            linked.mapping = Some(wrong);
            assert!(run(&library, &linked, |_, _| true).folder.is_none());
        }
        linked.mapping = Some(mapping.clone());
        let out = run(&library, &linked, |_, _| true);
        assert_eq!(out.mapping, Some(Ok(())));
        let written = fs::read(&mapping).unwrap();
        assert!(run(&library, &linked, |_, _| true).folder.is_none());
        assert_eq!(fs::read(&mapping).unwrap(), written);
    }

    #[test]
    fn a_cancelled_export_stays_marked_as_not_finished() {
        let dir = tempfile::tempdir().unwrap();
        let (library, studies) = library(dir.path());
        let out = run(
            &library,
            &order(&studies, &dir.path().join("out")),
            |done, _| done < 3,
        );
        assert_eq!(out.stopped.as_deref(), Some("Cancelled"));
        assert!(!out.is_clean());
        let folder = out.folder.unwrap();
        assert!(folder.to_string_lossy().ends_with(NOT_FINISHED));
        assert!(finish(dir.path()).is_err());
    }

    #[test]
    fn what_is_removed_and_kept_follows_the_choices() {
        let has = |list: &[&str], text: &str| list.iter().any(|l| l.contains(text));
        let mut p = Profile::default();
        let (removed, kept) = effects(&p);
        assert!(has(&removed, "Name, ID") && has(&removed, "All dates") && has(&removed, "UIDs"));
        // Whatever is chosen, the pixels stay.
        assert!(has(&kept, "burned into") && has(&kept, "face"));
        assert!(!has(&kept, "dates") && !has(&kept, "UIDs"));
        p.dates = Dates::Keep;
        p.retain_uids = true;
        p.keep_overlays = true;
        p.retain_patient_characteristics = true;
        p.retain_device_identity = true;
        let (removed, kept) = effects(&p);
        for text in ["dates", "UIDs", "Overlays", "Age", "Station", "burned into"] {
            assert!(has(&kept, text), "{text}");
            assert!(!has(&removed, text) || text == "dates", "{text}");
        }
        p.dates = Dates::Shift;
        let (removed, kept) = effects(&p);
        assert!(has(&removed, "true dates") && has(&kept, "time between"));
        assert!(removed.iter().chain(&kept).all(|t| !t.is_empty()));
    }
}
