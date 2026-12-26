//! What is done away from the UI thread: finding the documents of a study, reading one, and
//! looking where the images are that it names.

use crate::roi::{Place, is_roi_series};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use viewer_dicom_core::{DicomFile, LineKind, Link, Report, Whose, is_report};
use viewer_library::{FilesHeld, Library, PatientId, SeriesId, StudyId};
use viewer_report::{ENCAPSULATED_PDF, pdf_of};

/// More documents of a study are not listed.
const MOST: usize = 2000;
/// Letters of one line on the screen. A longer paragraph goes on in the next one.
const LETTERS: usize = 1000;
/// Lines on the screen. All of the document is in what "Copy" takes.
const MOST_ROWS: usize = 100_000;

pub struct Paper {
    /// Of the file, also when that study is merged into the one that is shown.
    pub study: StudyId,
    pub series: SeriesId,
    /// Of the series, for the list.
    pub name: String,
    pub path: PathBuf,
}

/// The documents of a study.
pub struct Papers {
    pub all: Vec<Paper>,
    /// There are more.
    pub cut: bool,
    /// They stay where they are while the window knows them, also when they get compressed.
    _held: FilesHeld,
}

/// Reports and PDFs, but no ROIs of this program or of Horos: those are drawn on the images.
pub fn papers(library: &Library, study: StudyId) -> Result<Papers, String> {
    let failed = |e: viewer_library::Error| e.to_string();
    let _held = library.hold_files();
    let series = library.series(study).map_err(failed)?;
    let mut all = Vec::new();
    let mut cut = false;
    for file in library.study_files(study).map_err(failed)? {
        let kind = file.sop_class_uid.as_deref().unwrap_or_default();
        let of = series.iter().find(|s| s.id == file.series);
        let Some(of) = of.filter(|s| !is_roi_series(s) && is_document(kind)) else {
            continue;
        };
        if all.len() == MOST {
            cut = true;
            break;
        }
        all.push(Paper {
            study: file.study,
            series: file.series,
            name: crate::browser::series_title(of),
            path: file.path,
        });
    }
    Ok(Papers { all, cut, _held })
}

/// An image that a document leads to.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    pub study: StudyId,
    pub series: SeriesId,
    pub place: Place,
}

/// One line on the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub depth: usize,
    pub kind: LineKind,
    pub name: String,
    pub text: String,
    pub way: Option<Way>,
}

pub struct Read {
    /// By the file of the document.
    pub whose: Whose,
    /// The patient of the study in the list, when the file is of another one. It happens when
    /// studies were merged by hand. Empty without a name.
    pub in_list: Option<String>,
    pub what: What,
}

pub enum What {
    Text {
        report: Box<Report>,
        rows: Vec<Row>,
        /// Why the end is missing on the screen.
        cut: Option<&'static str>,
    },
    Pdf {
        title: String,
        pdf: Arc<Vec<u8>>,
    },
}

fn is_document(sop_class_uid: &str) -> bool {
    is_report(sop_class_uid) || sop_class_uid == ENCAPSULATED_PDF
}

/// What the file calls the document, on one line.
fn title_of(title: &str) -> String {
    let one = |c: char| if c.is_whitespace() { ' ' } else { c };
    let title: String = title.chars().map(one).filter(|c| !c.is_control()).collect();
    match title.trim() {
        "" => "PDF".into(),
        title => title.chars().take(200).collect(),
    }
}

pub fn read(
    library: &Library,
    shown: StudyId,
    study: StudyId,
    paper: &Path,
    stop: &dyn Fn() -> bool,
) -> Result<Read, String> {
    let file = DicomFile::open(paper).map_err(|e| e.to_string())?;
    let whose = Whose::read(&file);
    let in_list = other_patient(library, shown, study)?;
    let made = |what| Read {
        whose,
        in_list,
        what,
    };
    if let Some(version) = viewer_report::Version::of(&file) {
        let pdf = pdf_of(&file).ok_or("There is no complete PDF in the file.")?;
        return Ok(made(What::Pdf {
            title: title_of(&version.title),
            pdf: Arc::new(pdf),
        }));
    }
    let report = Report::read(&file).ok_or("The file has no report.")?;
    let mut ways = Ways::new(library, study);
    let (rows, cut) = rows(&report, stop, |link| ways.find(link))?;
    Ok(made(What::Text {
        report: Box::new(report),
        rows,
        cut,
    }))
}

/// Whose study is shown, when `study` is of another patient by its files.
fn other_patient(
    library: &Library,
    shown: StudyId,
    study: StudyId,
) -> Result<Option<String>, String> {
    let row = |id| match library.separate_study(id) {
        Ok(Some(row)) => Ok(row),
        Ok(None) => Err("The study is not in the library any more.".to_owned()),
        Err(e) => Err(e.to_string()),
    };
    let (shown, own) = (row(shown)?, row(study)?);
    let is_other = shown.patient_in_files != own.patient_in_files;
    Ok(is_other.then(|| {
        let name = viewer_library::display_name(&shown.patient_name);
        let parts = [name, shown.patient_id];
        let parts = parts.into_iter().filter(|p| !p.is_empty());
        parts.collect::<Vec<_>>().join(", ")
    }))
}

type Rows = (Vec<Row>, Option<&'static str>);

/// The lines for the screen, and why the end is missing.
fn rows(
    report: &Report,
    stop: &dyn Fn() -> bool,
    mut find: impl FnMut(&Link) -> (String, Option<Way>),
) -> Result<Rows, String> {
    let mut rows = Vec::new();
    for line in &report.lines {
        if stop() {
            return Err("Stopped.".into());
        }
        let row = |name: &str, text: String, way| Row {
            depth: line.depth,
            kind: line.kind,
            name: name.to_owned(),
            text,
            way,
        };
        if line.links.is_empty() {
            let mut name = line.name.as_str();
            for text in pieces(&line.value) {
                rows.push(row(name, text.to_owned(), None));
                name = "";
            }
        }
        for link in &line.links {
            let (text, way) = find(link);
            rows.push(row(&line.name, text, way));
        }
        if rows.len() > MOST_ROWS {
            rows.truncate(MOST_ROWS);
            let why = "too many lines for the screen, \u{201c}Copy text\u{201d} takes more";
            return Ok((rows, Some(why)));
        }
    }
    Ok((rows, report.cut))
}

/// Paragraphs, and long ones in parts that end between two words. At least one.
fn pieces(text: &str) -> Vec<&str> {
    let mut all = Vec::new();
    for mut rest in text.split('\n') {
        while rest.len() > LETTERS {
            let most = rest.floor_char_boundary(LETTERS);
            let at = rest[..most].rfind(' ').filter(|at| *at > 0).unwrap_or(most);
            all.push(&rest[..at]);
            rest = rest[at..].trim_start_matches(' ');
        }
        all.push(rest);
    }
    all
}

/// A copy for a file that the user has chosen. Not into the library: what is there belongs to
/// it.
pub fn save(library: &Library, pdf: &[u8], to: &Path) -> Result<(), String> {
    let folder = to.parent().and_then(|p| p.canonicalize().ok());
    let folder = folder.ok_or("The folder cannot be opened.")?;
    let own = library.root().canonicalize();
    if own.is_ok_and(|own| folder.starts_with(own)) {
        return Err("Choose a folder outside of the library.".into());
    }
    std::fs::write(to, pdf).map_err(|e| format!("The copy was not written: {}", e.kind()))
}

/// Finds images by their UIDs.
struct Ways<'a> {
    library: &'a Library,
    /// Of the file of the document.
    study: StudyId,
    /// Whose documents these are, as the files say it.
    patient: Option<PatientId>,
    /// The name of a series, and its images.
    known: HashMap<SeriesId, Arc<(String, Vec<Place>)>>,
}

impl<'a> Ways<'a> {
    fn new(library: &'a Library, study: StudyId) -> Self {
        let row = library.separate_study(study).ok().flatten();
        Self {
            library,
            study,
            patient: row.map(|r| r.patient_in_files),
            known: HashMap::new(),
        }
    }

    fn series(&mut self, study: StudyId, id: SeriesId) -> Arc<(String, Vec<Place>)> {
        let (library, own) = (self.library, self.study);
        let read = || {
            let rows = library.series(study).unwrap_or_default();
            let row = rows.iter().find(|r| r.id == id);
            let name = row.map_or(String::new(), |r| {
                let title = crate::browser::series_title(r);
                format!("{} {title}", r.modality).trim().to_owned()
            });
            let other = (study != own).then(|| library.study(study).ok().flatten());
            let name = match other.flatten() {
                Some(of) => format!("Study {}, {name}", crate::browser::date(&of.study_date)),
                None => name,
            };
            let frames = library.frame_entries(id).unwrap_or_default().into_iter();
            let place = |e: viewer_library::FrameEntry| Place {
                image: e.image,
                source: e.source,
            };
            Arc::new((name, frames.map(place).collect()))
        };
        Arc::clone(self.known.entry(id).or_insert_with(read))
    }

    fn find(&mut self, link: &Link) -> (String, Option<Way>) {
        let files = self
            .library
            .files_by_sop_instance_uid(&link.sop_instance_uid);
        let mut files = files.unwrap_or_default();
        files.retain(|f| f.has_pixels);
        if files.is_empty() {
            return ("Not in this library".into(), None);
        }
        // Of two copies that of the same study.
        files.sort_by_key(|f| f.study != self.study);
        let mine = files.into_iter().find(|f| {
            f.study == self.study
                || self.patient.is_some()
                    && self
                        .library
                        .study(f.study)
                        .ok()
                        .flatten()
                        .map(|s| s.patient_in_files)
                        == self.patient
        });
        let Some(file) = mine else {
            return ("Of another patient".into(), None);
        };
        let all = self.series(file.study, file.series);
        let (name, places) = &*all;
        let wanted = link.frames.first().map_or(0, |f| f.saturating_sub(1));
        let is_it = |p: &Place| p.image == file.image && p.source.frame == wanted;
        let Some(at) = places.iter().position(is_it) else {
            return ("Not an image that can be shown".into(), None);
        };
        let more = match link.frames.len() {
            0 | 1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        let text = format!("{name}, image {} of {}{more}", at + 1, places.len());
        let way = Way {
            study: file.study,
            series: file.series,
            place: places[at].clone(),
        };
        (text, Some(way))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paragraphs_are_cut_between_words() {
        assert_eq!(pieces(""), [""]);
        assert_eq!(pieces("a\n\nb"), ["a", "", "b"]);
        let words = "\u{e4}bc ".repeat(600);
        let words = words.trim_end();
        let parts = pieces(words);
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.len() <= LETTERS && p.ends_with('c')));
        assert_eq!(parts.join(" "), words);
        let one = "\u{5c71}".repeat(1000);
        assert_eq!(pieces(&one).concat(), one);
    }

    #[test]
    fn a_screen_that_is_full_says_so() {
        let line = viewer_dicom_core::Line {
            depth: 0,
            kind: LineKind::Text,
            name: "Finding".into(),
            value: "\n".repeat(MOST_ROWS),
            links: Vec::new(),
        };
        let mut report = Report {
            lines: vec![line],
            ..Report::default()
        };
        let rows = |r: &Report| rows(r, &|| false, |_| unreachable!()).unwrap();
        let (all, cut) = rows(&report);
        assert_eq!(all.len(), MOST_ROWS);
        assert!(cut.is_some_and(|c| c.contains("Copy text")));
        report.lines[0].value = "\n".repeat(MOST_ROWS - 1);
        let (all, cut) = rows(&report);
        assert_eq!((all.len(), cut), (MOST_ROWS, None));
    }
}
