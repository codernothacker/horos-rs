//! Studies and series of the library as a folder, a disc image or a zip file with a DICOMDIR.
//! Nothing here draws. The work is in `viewer-media`.
//!
//! De-identified copies get a name that says that they are not finished. They lose that part
//! when the user has looked at the files that may still name the patient, as in PACS.

use crate::browser;
use crate::pacs::export::{check_mapping, is_inside};
use crate::roi::copies;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use viewer_deid::{Profile, Session};
use viewer_library::{ImageId, Library, SeriesId, StoredFile, StudyId, display_name};
use viewer_media::{
    Added, Container, Error, Forbidden, LeftOut, MediaProfile, Note, Progress, Report, Request,
    Room, syntax_name,
};
use viewer_roi_store::{Preview, RoiCopies, Summary};

const NOT_FINISHED: &str = " - not finished";

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Studies(Vec<StudyId>),
    Series(Vec<SeriesId>),
}

impl What {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Studies(ids) => ids.is_empty(),
            Self::Series(ids) => ids.is_empty(),
        }
    }
}

/// A file of the library. The numbers of study, series and file are used instead of names.
#[derive(Clone)]
pub struct Source {
    pub path: PathBuf,
    pub numbers: [u32; 3],
    /// For showing it.
    pub study: StudyId,
    pub series: SeriesId,
}

/// What the library has of the chosen studies or series.
#[derive(Clone, Default)]
pub struct Chosen {
    /// Name, date and description, and the number of files.
    pub studies: Vec<(String, usize)>,
    pub files: Vec<Source>,
    /// Files with the ID of one of these, about which the user has not decided. They are not
    /// exported.
    pub undecided: usize,
}

pub fn collect(library: &Library, what: &What) -> Result<Chosen, String> {
    let failed = |e: viewer_library::Error| format!("The library cannot be read: {e}.");
    let mut studies: Vec<(StudyId, Vec<StoredFile>)> = Vec::new();
    match what {
        What::Studies(ids) => {
            for id in ids {
                studies.extend(library.files_by_study(*id).map_err(failed)?);
            }
        }
        What::Series(ids) => {
            for id in ids {
                for file in library.series_files(*id).map_err(failed)? {
                    match studies.iter_mut().find(|s| s.0 == file.study) {
                        Some(study) => study.1.push(file),
                        None => studies.push((file.study, vec![file])),
                    }
                }
            }
        }
    }
    let mut out = Chosen::default();
    let mut images: Vec<ImageId> = Vec::new();
    for (n, (id, files)) in studies.into_iter().enumerate() {
        let row = library.separate_study(id).map_err(failed)?;
        let title = row.map_or_else(String::new, |r| {
            let date = browser::date(&r.study_date);
            let parts = [display_name(&r.patient_name), date, r.description];
            let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
            parts.join(", ")
        });
        out.studies.push((title, files.len()));
        let mut series: HashMap<SeriesId, (u32, u32)> = HashMap::new();
        for file in files {
            let next = series.len() as u32 + 1;
            let (number, count) = series.entry(file.series).or_insert((next, 0));
            *count += 1;
            images.push(file.image);
            out.files.push(Source {
                path: file.path,
                numbers: [n as u32 + 1, *number, *count],
                study: file.study,
                series: file.series,
            });
        }
    }
    images.sort();
    let conflicts = library.conflicts().map_err(failed)?;
    let ours = conflicts
        .iter()
        .filter(|c| images.binary_search(&c.image).is_ok());
    out.undecided = ours.count();
    Ok(out)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Folder,
    Iso,
    Zip,
}

impl Kind {
    pub fn ending(self) -> &'static str {
        match self {
            Self::Folder => "",
            Self::Iso => ".iso",
            Self::Zip => ".zip",
        }
    }
}

#[derive(Clone)]
pub struct Order {
    pub what: What,
    pub kind: Kind,
    /// Only for a zip file.
    pub password: Option<String>,
    pub profile: MediaProfile,
    pub forbidden: Forbidden,
    /// None for copies as they are, with the names of the patients.
    pub deidentify: Option<Profile>,
    /// ROIs in de-identified copies. Others have all files anyway.
    pub rois: copies::Wanted,
    /// A folder that exists.
    pub folder: PathBuf,
    /// Of what is made in it, without the ending.
    pub name: String,
    /// Where to write what links de-identified copies to the patients.
    pub mapping: Option<PathBuf>,
}

impl Order {
    pub fn target(&self, finished: bool) -> PathBuf {
        let mark = if finished { "" } else { NOT_FINISHED };
        let name = format!("{}{mark}{}", self.name, self.kind.ending());
        self.folder.join(name)
    }

    /// The name while it is made and until it is finished.
    fn first_target(&self) -> PathBuf {
        self.target(self.deidentify.is_none())
    }

    fn request(&self, files: &[Source]) -> Request {
        Request {
            sources: files.iter().map(|f| f.path.clone()).collect(),
            target: self.first_target(),
            container: match self.kind {
                Kind::Folder => Container::Folder,
                Kind::Iso => Container::Iso,
                Kind::Zip => Container::Zip {
                    password: self.password.clone(),
                },
            },
            profile: self.profile,
            forbidden: self.forbidden,
            added: 0,
        }
    }
}

/// The ROIs of the studies, for files that are made for the copies.
#[derive(Default)]
struct Rois {
    copies: Vec<RoiCopies>,
    /// SOP Instance UIDs of what is copied, by path.
    uids: HashMap<PathBuf, String>,
}

impl Rois {
    /// Takes the files that are made anew out of the chosen ones, and returns them. The ROIs
    /// of a study are also found when only some of its series are chosen.
    fn find(&mut self, library: &Library, chosen: &mut Vec<Source>) -> Result<Vec<Source>, String> {
        let mut studies: Vec<StudyId> = chosen.iter().map(|f| f.study).collect();
        studies.dedup();
        let mut replaced = Vec::new();
        for study in studies {
            let files = library.study_files(study);
            let mut files = files.map_err(|e| format!("The library cannot be read: {e}."))?;
            // What is merged into it comes on its own.
            files.retain(|f| f.study == study);
            let rois = copies::find(&files);
            if rois.is_empty() {
                continue;
            }
            let of_study = chosen.iter().filter(|f| f.study == study);
            let [mut number, mut last] = [0; 2];
            for file in of_study {
                (number, last) = (file.numbers[0], last.max(file.numbers[1]));
            }
            let mut count = 0;
            for file in files {
                let Some(uid) = file.sop_instance_uid else {
                    continue;
                };
                if !rois.replaces(&uid) {
                    self.uids.insert(file.path, uid);
                    continue;
                }
                let place = chosen.iter().position(|f| f.path == file.path);
                replaced.push(match place {
                    Some(place) => chosen.remove(place),
                    None => {
                        count += 1;
                        Source {
                            path: file.path,
                            numbers: [number, last + 1, count],
                            study,
                            series: file.series,
                        }
                    }
                });
            }
            self.copies.push(rois);
        }
        Ok(replaced)
    }

    /// The new files, when it is known which images have a copy.
    fn make(
        &self,
        session: &mut Session,
        copied: &[&Path],
        texts: &HashSet<String>,
        summary: &mut Summary,
    ) -> Vec<Added> {
        let uid = |path: &&Path| Some((self.uids.get(*path)?.clone(), path.to_path_buf()));
        let sources: HashMap<String, PathBuf> = copied.iter().filter_map(uid).collect();
        let mut out = Vec::new();
        for rois in &self.copies {
            let (files, found) = rois.make(session, &sources, texts);
            summary.add(found);
            out.extend(files.into_iter().map(|f| Added {
                source: f.source,
                bytes: f.bytes,
            }));
        }
        out
    }
}

/// The ROIs that can go along, before the export is started.
pub fn look_for_rois(library: &Library, what: &What) -> Result<Preview, String> {
    match what {
        What::Studies(ids) => copies::look(library, ids, |_| true),
        What::Series(ids) => {
            let mut studies: Vec<StudyId> = Vec::new();
            for file in collect(library, what)?.files {
                if !studies.contains(&file.study) {
                    studies.push(file.study);
                }
            }
            copies::look(library, &studies, |f| ids.contains(&f.series))
        }
    }
}

/// Whether Windows and other systems can use this as the name of a file.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    let bad = |c: char| c.is_control() || "\\/:*?\"<>|".contains(c);
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    let numbered = port.is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    match () {
        _ if name.is_empty() => Err("Give the export a name."),
        _ if name.contains(bad) => {
            Err("The name must not have any of these characters: \\ / : * ? \" < > |")
        }
        _ if name.starts_with('.') || name.ends_with(['.', ' ']) => {
            Err("The name must not begin with a point, or end with a point or space.")
        }
        _ if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) => {
            Err("Windows keeps this name for itself. Choose another one.")
        }
        _ if name.chars().count() > 100 => Err("The name is too long."),
        _ => Ok(()),
    }
}

/// Room for the export, before it is started. `go_on` is asked for every file.
pub fn measure(order: &Order, files: &[Source], go_on: impl Fn() -> bool) -> Result<Room, String> {
    let mut progress = |_: Progress| match go_on() {
        true => ControlFlow::Continue(()),
        false => ControlFlow::Break(()),
    };
    viewer_media::space(&order.request(files), &mut progress).map_err(|e| why(&e))
}

/// For the user.
fn why(e: &Error) -> String {
    match e {
        Error::TargetExists => {
            "There is a file or folder with this name already. Choose another name.".into()
        }
        Error::BadTarget => "This folder does not exist or cannot be used.".into(),
        Error::DiskFull { needed, available } => format!(
            "There is not enough room: up to {} are needed and {} are free.",
            size(*needed),
            size(*available)
        ),
        Error::NothingToExport(_) => "None of the files can be exported.".into(),
        Error::Cancelled => "Cancelled. Nothing is left of the export.".into(),
        e => {
            let text = e.to_string();
            let mut letters = text.chars();
            let first = letters.next().map(|c| c.to_uppercase().to_string());
            format!("{}{}.", first.unwrap_or_default(), letters.as_str())
        }
    }
}

/// `1.5 GB`, with the same units as Windows Explorer.
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut units = ["bytes", "KB", "MB", "GB", "TB"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    while value >= 1000.0
        && let Some(next) = units.next()
    {
        (value, unit) = (value / 1024.0, next);
    }
    if unit == "bytes" || value >= 100.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// In this order in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Remark {
    LeftOut,
    /// A de-identified copy that a person has to look at.
    Look,
    /// The file is not as in the library: converted, or with a new header.
    Changed,
    /// Only a value in the DICOMDIR is not that of the file.
    Listed,
    /// Left out, and nothing is lost.
    Duplicate,
}

#[derive(Clone)]
pub struct Item {
    pub remark: Remark,
    pub source: Source,
    pub why: String,
}

impl Item {
    /// Says nothing about the patient.
    pub fn place(&self) -> String {
        let [study, series, file] = self.source.numbers;
        format!("Study {study}, series {series}, file {file}")
    }

    pub fn text(&self) -> String {
        match self.remark {
            Remark::LeftOut | Remark::Duplicate => format!("left out: {}", self.why),
            _ => self.why.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Fine,
    Warn,
    Bad,
}

#[derive(Clone, Default)]
pub struct Outcome {
    /// None when nothing was made.
    pub made: Option<PathBuf>,
    /// The name that it gets at the end, when that is another one.
    pub finished: Option<PathBuf>,
    pub report: Report,
    pub items: Vec<Item>,
    pub rois: Summary,
    /// Files that were asked for.
    pub total: usize,
    pub undecided: usize,
    /// Why nothing was made.
    pub stopped: Option<String>,
    /// Whether the mapping was written, if one was wanted.
    pub mapping: Option<Result<(), String>>,
}

fn files(n: usize) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}

fn is_or_are(n: usize) -> &'static str {
    if n == 1 { "is" } else { "are" }
}

impl Outcome {
    fn refused(why: impl Into<String>) -> Self {
        Self {
            stopped: Some(why.into()),
            ..Self::default()
        }
    }

    pub fn count(&self, remark: Remark) -> usize {
        self.items.iter().filter(|i| i.remark == remark).count()
    }

    /// Something that the user has to know before the copies are given away.
    pub fn to_look_at(&self) -> bool {
        self.count(Remark::LeftOut) + self.count(Remark::Look) + self.undecided > 0
    }

    /// What has happened, the most important first.
    pub fn lines(&self) -> Vec<(String, Level)> {
        let mut lines = Vec::new();
        let mut say = |level, text: String| lines.push((text, level));
        let r = &self.report;
        let left_out = self.count(Remark::LeftOut);
        if self.made.is_some() {
            let text = format!(
                "{} of {} {} written: {}, {}, {} series, {}.",
                r.files,
                files(self.total),
                is_or_are(r.files as usize),
                crate::pacs::widgets::count(r.patients as usize, "patient", "patients"),
                crate::pacs::widgets::count(r.studies as usize, "study", "studies"),
                r.series,
                size(r.bytes)
            );
            say(Level::Fine, text);
        }
        if left_out > 0 {
            let text = format!("{} {} left out.", files(left_out), is_or_are(left_out));
            say(Level::Bad, text);
        }
        if self.undecided > 0 {
            let n = self.undecided;
            let text = format!(
                "{} with the ID of one of these images but different content {} not included. \
                 Decide about them in the study list.",
                files(n),
                is_or_are(n)
            );
            say(Level::Warn, text);
        }
        for (text, warn) in copies::lines(&self.rois) {
            say(if warn { Level::Warn } else { Level::Fine }, text);
        }
        match self.count(Remark::Look) {
            0 => {}
            n => {
                let text = format!("{} may still show who the patient is.", files(n));
                say(Level::Warn, text);
            }
        }
        if !r.beyond_profiles.is_empty() {
            let kinds = r.beyond_profiles.iter();
            let kinds: Vec<_> = kinds
                .map(|(uid, n)| format!("{} in {}", files(*n as usize), syntax_name(uid)))
                .collect();
            let text = format!(
                "Beyond the profiles of the DICOM standard for discs: {}. Another viewer may not \
                 open them.",
                kinds.join(", ")
            );
            say(Level::Warn, text);
        }
        match self.count(Remark::Changed) {
            0 => {}
            n => {
                let text = format!(
                    "{} {} not written as in the library.",
                    files(n),
                    is_or_are(n)
                );
                say(Level::Warn, text);
            }
        }
        match self.count(Remark::Listed) {
            0 => {}
            n => {
                let values = crate::pacs::widgets::count(n, "value", "values");
                let text = format!(
                    "{values} in the DICOMDIR {} made up or shortened, because the files have \
                     none that is allowed there. The files do not have this change.",
                    is_or_are(n)
                );
                say(Level::Fine, text);
            }
        }
        match self.count(Remark::Duplicate) {
            0 => {}
            n => {
                let text = format!("{} came twice and {} written once.", files(n), is_or_are(n));
                say(Level::Fine, text);
            }
        }
        lines
    }

    /// The whole report without names, for pasting it somewhere.
    pub fn text(&self) -> String {
        let mut out = String::from("DICOM export\n");
        if let Some(why) = &self.stopped {
            out += &format!("Nothing was exported. {why}\n");
        }
        for (line, _) in self.lines() {
            out += &format!("{line}\n");
        }
        if let Some(Err(why)) = &self.mapping {
            out += &format!("The file that links the copies to the patients is missing: {why}\n");
        }
        if !self.items.is_empty() {
            out += "\n";
        }
        for item in &self.items {
            out += &format!("{}: {}\n", item.place(), item.text());
        }
        out
    }
}

fn items(files: &[Source], report: &Report, rois: &Summary) -> Vec<Item> {
    let mut places: HashMap<_, _> = HashMap::new();
    for file in files {
        places.entry(&file.path).or_insert(file);
    }
    let mut out = Vec::new();
    let mut add = |path: &PathBuf, remark, why: String| {
        // All paths come from `files`.
        if let Some(source) = places.get(path) {
            out.push(Item {
                remark,
                source: (*source).clone(),
                why,
            });
        }
    };
    for (path, reason) in &report.left_out {
        let remark = match reason {
            LeftOut::Duplicate => Remark::Duplicate,
            _ => Remark::LeftOut,
        };
        add(path, remark, reason.to_string());
    }
    for (path, note) in &report.notes {
        let remark = match note {
            Note::Warning(_) => Remark::Look,
            Note::Value(..) => Remark::Listed,
            _ => Remark::Changed,
        };
        add(path, remark, note.to_string());
    }
    for (path, why) in &rois.failed {
        let why = format!("the ROIs could not be copied: {why}");
        add(path, Remark::LeftOut, why);
    }
    out.sort_by_key(|i| (i.remark, i.source.numbers));
    // One line for a file with several reasons to look at it.
    out.dedup_by(|next, first| {
        let same = next.remark == Remark::Look
            && (first.remark, first.source.numbers) == (next.remark, next.source.numbers);
        if same {
            first.why += "; ";
            first.why += &next.why;
        }
        same
    });
    out
}

/// Makes the export. `progress` says whether to go on.
pub fn run(
    library: &Library,
    order: &Order,
    mut progress: impl FnMut(Progress) -> bool,
) -> Outcome {
    match is_inside(&order.folder, library.root()) {
        Ok(false) => {}
        Ok(true) => {
            let why = "This folder belongs to the library. Choose one outside of it.";
            return Outcome::refused(why);
        }
        Err(_) => return Outcome::refused(why(&Error::BadTarget)),
    }
    if let Err(why) = check_name(&order.name) {
        return Outcome::refused(why);
    }
    if order.target(true).symlink_metadata().is_ok() {
        return Outcome::refused(why(&Error::TargetExists));
    }
    if let Some(Err(why)) = order.mapping.as_ref().map(|m| check_mapping(m, library)) {
        return Outcome::refused(why);
    }
    let _held = library.hold_files();
    let mut chosen = match collect(library, &order.what) {
        Ok(chosen) => chosen,
        Err(e) => return Outcome::refused(e),
    };
    let mut rois = Rois::default();
    let mut replaced = Vec::new();
    if order.deidentify.is_some() && order.rois.along {
        replaced = match rois.find(library, &mut chosen.files) {
            Ok(replaced) => replaced,
            Err(e) => return Outcome::refused(e),
        };
    }
    let mut out = Outcome {
        undecided: chosen.undecided,
        ..Outcome::default()
    };
    let mut request = order.request(&chosen.files);
    request.added = rois.copies.iter().map(RoiCopies::size).sum();
    let mut progress = |p| match progress(p) {
        true => ControlFlow::Continue(()),
        false => ControlFlow::Break(()),
    };
    let mut session = order.deidentify.clone().map(Session::new);
    let mut summary = Summary::default();
    let mut made_anew = 0;
    let made = match &mut session {
        Some(session) => {
            let mut add = |session: &mut Session, copied: &[&Path]| {
                let files = rois.make(session, copied, &order.rois.texts, &mut summary);
                made_anew = files.len();
                files
            };
            viewer_media::export_and_add(&request, session, &mut add, &mut progress)
        }
        None => viewer_media::export(&request, None, &mut progress),
    };
    out.total = chosen.files.len() + made_anew + summary.failed.len();
    out.rois = summary;
    chosen.files.extend(replaced);
    let stopped = match made {
        Ok(report) => {
            out.report = report;
            false
        }
        Err(e) => {
            out.stopped = Some(why(&e));
            if let Error::NothingToExport(reasons) = e {
                out.report.left_out = reasons.0;
            }
            true
        }
    };
    out.items = items(&chosen.files, &out.report, &out.rois);
    if stopped {
        return out;
    }
    out.made = Some(request.target);
    if let Some(session) = session {
        out.finished = Some(order.target(true));
        let mapping = order.mapping.as_ref();
        out.mapping = mapping.map(|m| session.save_mapping(m).map_err(|e| e.to_string()));
    }
    out
}

/// Gives de-identified copies their final name.
pub fn finish(made: &Path, finished: &Path) -> Result<(), String> {
    viewer_media::rename(made, finished).map_err(|e| match e {
        Error::TargetExists => "There is something with the final name already.".into(),
        e => format!(
            "The name cannot be changed: {e}. Close programs that show the files, and try again."
        ),
    })
}
