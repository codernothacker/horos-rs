//! What the library needs to know about a file.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};
use viewer_dicom_core::dicom_object::{InMemDicomObject, Tag};
use viewer_dicom_core::{DicomError, DicomFile};
use viewer_types::PlaneGeometry;

use crate::comment::{CommentRule, Made};
use crate::grouping::{self, Group, Placed, Traits};
use crate::import::FileProblem;
use crate::text;

/// Starts the stand-in for a missing SOP Instance UID.
pub(crate) const CONTENT_ID: &str = "sha256:";

const PERFORMING: Tag = Tag(0x0008, 0x1050);
const STUDY_ID: Tag = Tag(0x0020, 0x0010);

/// Text is empty when absent.
#[derive(Clone, Default)]
pub(crate) struct Parsed {
    pub patient_name: String,
    pub patient_id: String,
    pub birth_date: String,
    pub sex: String,
    pub study_uid: Option<String>,
    pub study_date: String,
    pub study_time: String,
    pub study_description: String,
    pub accession_number: String,
    pub referring_physician: String,
    pub performing_physician: String,
    pub study_id: String,
    pub institution: String,
    pub series_uid: Option<String>,
    pub series_number: Option<i32>,
    pub series_description: String,
    pub series_date: String,
    pub series_time: String,
    pub protocol: String,
    pub modality: String,
    pub image_type: String,
    pub scan_options: String,
    pub echo_time: Option<f64>,
    /// Made from the content when the file has none.
    pub sop_uid: String,
    pub sop_class_uid: String,
    pub instance_number: Option<i32>,
    pub transfer_syntax: String,
    /// 0 without pixels.
    pub frames: u32,
    pub rows: u32,
    pub columns: u32,
    pub plane: Option<PlaneGeometry>,
    /// Display order of the frames when it is not the order in the file.
    pub frame_order: Option<Vec<u32>>,
    /// For the study and the series, see comment.rs.
    pub comment: Made,
}

impl Parsed {
    pub fn patient_key(&self) -> String {
        text::patient_key(&self.patient_name, &self.patient_id, &self.birth_date)
    }

    /// Identifies the study within the patient.
    pub fn study_key(&self) -> String {
        match &self.study_uid {
            Some(uid) => uid.clone(),
            None => format!(
                "none\u{1f}{}\u{1f}{}\u{1f}{}",
                self.study_date, self.accession_number, self.study_description
            ),
        }
    }

    pub fn group(&self) -> Group {
        grouping::group(&Traits {
            series_uid: self.series_uid.as_deref(),
            series_number: self.series_number,
            description: &self.series_description,
            modality: &self.modality,
            sop_class_uid: &self.sop_class_uid,
            sop_instance_uid: &self.sop_uid,
            instance_number: self.instance_number,
            image_type: &self.image_type,
            scan_options: &self.scan_options,
            echo_time: self.echo_time,
            frames: self.frames,
        })
    }
}

/// `DicomError` text can quote values from the file, so only its kind is kept.
pub(crate) fn problem(e: &DicomError) -> FileProblem {
    match e {
        DicomError::Io(e) => match e.kind() {
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::InvalidData
            | io::ErrorKind::InvalidInput => FileProblem::Damaged,
            kind => FileProblem::Io(kind),
        },
        DicomError::NotDicom => FileProblem::NotDicom,
        DicomError::UnsupportedTransferSyntax(_)
        | DicomError::Unsupported(_)
        | DicomError::TooLarge { .. } => FileProblem::Unsupported,
        DicomError::Missing { .. } | DicomError::Invalid { .. } => FileProblem::BadImage,
        _ => FileProblem::Damaged,
    }
}

pub(crate) fn parse(path: &Path) -> Result<Parsed, FileProblem> {
    parse_with(path, &CommentRule::default())
}

/// With the comments that the rule wants.
pub(crate) fn parse_with(path: &Path, rule: &CommentRule) -> Result<Parsed, FileProblem> {
    // A fault in a parser must not end the import.
    std::panic::catch_unwind(|| parse_file(path, rule)).unwrap_or(Err(FileProblem::Damaged))
}

fn parse_file(path: &Path, rule: &CommentRule) -> Result<Parsed, FileProblem> {
    let file = DicomFile::open(path).map_err(|e| problem(&e))?;
    let (meta, set) = (file.metadata(), file.data_set());
    let image = match file.image() {
        Ok(image) => Some(image),
        Err(DicomError::NoPixelData) => None,
        Err(e) => return Err(problem(&e)),
    };
    let directory = set.get(Tag(0x0004, 0x1220)).is_some();
    let named = meta.sop_class_uid.is_some() || meta.study_instance_uid.is_some();
    if directory || (image.is_none() && !named) {
        return Err(FileProblem::NotAnObject);
    }
    let own = |v: &Option<String>| v.as_deref().map(clean).unwrap_or_default();
    let uid = |v: &Option<String>| Some(own(v)).filter(|v| !v.is_empty());
    let first_of = |tags: [u16; 3], form: fn(&str) -> String| {
        let mut values = tags.iter().map(|e| form(&value(set, Tag(0x0008, *e))));
        values.find(|v| !v.is_empty()).unwrap_or_default()
    };
    let sop_uid = match uid(&meta.sop_instance_uid) {
        Some(uid) => uid,
        None => content_id(path).map_err(|e| FileProblem::Io(e.kind()))?,
    };
    let frames = image.map_or(0, |i| i.frames);
    let geometry = |frame| {
        let info = file.frame_info(frame).ok()?;
        let plane = info.geometry.ok()?;
        plane.origin.iter().all(|v| v.is_finite()).then_some(plane)
    };
    // Along the normal. Reading it turns it round where the frames fall, see store.rs.
    let frame_order = (frames > 1)
        .then(|| {
            let placed: Vec<_> = (0..frames)
                .map(|f| Placed {
                    plane: geometry(f),
                    number: (None, None),
                })
                .collect();
            let order = grouping::display_order(&placed, grouping::Order::Before);
            order.into_iter().map(|i| i as u32).collect::<Vec<_>>()
        })
        .filter(|order| !order.is_sorted());
    Ok(Parsed {
        patient_name: own(&meta.patient_name),
        patient_id: own(&meta.patient_id),
        birth_date: text::date(&own(&meta.patient_birth_date)),
        sex: own(&meta.patient_sex),
        study_uid: uid(&meta.study_instance_uid),
        // Study, else series, else acquisition.
        study_date: first_of([0x0020, 0x0021, 0x0022], text::date),
        study_time: first_of([0x0030, 0x0031, 0x0032], text::time),
        study_description: own(&meta.study_description),
        accession_number: own(&meta.accession_number),
        referring_physician: value(set, Tag(0x0008, 0x0090)),
        performing_physician: value(set, PERFORMING),
        study_id: value(set, STUDY_ID),
        institution: value(set, Tag(0x0008, 0x0080)),
        series_uid: uid(&meta.series_instance_uid),
        series_number: meta.series_number,
        series_description: own(&meta.series_description),
        series_date: first_of([0x0021, 0x0020, 0x0022], text::date),
        series_time: first_of([0x0031, 0x0030, 0x0032], text::time),
        protocol: value(set, Tag(0x0018, 0x1030)),
        modality: own(&meta.modality).to_uppercase(),
        image_type: value(set, Tag(0x0008, 0x0008)),
        scan_options: value(set, Tag(0x0018, 0x0022)),
        echo_time: value(set, Tag(0x0018, 0x0081))
            .parse()
            .ok()
            .filter(|te: &f64| te.is_finite()),
        sop_uid,
        sop_class_uid: own(&meta.sop_class_uid),
        instance_number: meta.instance_number,
        transfer_syntax: meta.transfer_syntax_uid.clone(),
        frames,
        rows: image.map_or(0, |i| i.rows),
        columns: image.map_or(0, |i| i.columns),
        plane: (frames > 0).then(|| geometry(0)).flatten(),
        frame_order,
        comment: rule.comment(|tag| value(set, tag)),
    })
}

/// The performing physician and the Study ID, for a study that came before the library had
/// them. Empty when the file cannot be read.
pub(crate) fn later_values(path: &Path) -> [String; 2] {
    let read = || match DicomFile::open(path) {
        Ok(file) => [PERFORMING, STUDY_ID].map(|tag| value(file.data_set(), tag)),
        Err(_) => Default::default(),
    };
    std::panic::catch_unwind(read).unwrap_or_default()
}

/// The Frame of Reference UID, empty when there is none.
pub(crate) fn space(path: &Path) -> String {
    let read = || match DicomFile::open(path) {
        Ok(file) => value(file.data_set(), Tag(0x0020, 0x0052)),
        Err(_) => String::new(),
    };
    std::panic::catch_unwind(read).unwrap_or_default()
}

fn value(set: &InMemDicomObject, tag: Tag) -> String {
    let element = set.get(tag);
    let text = element.and_then(|e| e.to_str().ok());
    text.map(|s| clean(&s)).unwrap_or_default()
}

fn clean(s: &str) -> String {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .replace('\0', "")
}

/// Stands in for a missing SOP Instance UID, so that importing the same file
/// again finds it.
fn content_id(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{CONTENT_ID}{hex}"))
}
