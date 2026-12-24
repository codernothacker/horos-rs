//! Finished reports: a PDF in a DICOM object (Encapsulated PDF, PS3.3 A.45.1).
//!
//! Every version is an object of its own that names the ones before it. It is marked as not
//! verified, because nobody has signed it.

use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use viewer_roi_store::Software;

use crate::Day;

type Obj = InMemDicomObject;

pub const ENCAPSULATED_PDF: &str = "1.2.840.10008.5.1.4.1.1.104.1";
const IMPLEMENTATION_CLASS_UID: &str = "2.25.213965017412648193571236095541870116287";
/// Marks our objects. Others leave it out when they change one.
const CREATOR: Tag = Tag(0x0009, 0x0010);
const OWNER: &str = "VIEWER REPORT 1";
/// Explicit VR has 32 bits for the length, and nobody writes a report of this size.
pub const MAX_PDF: usize = 256 << 20;

/// Shared with the images. Those of the first list are there even without a value (type 2).
const REQUIRED: [(Tag, VR); 9] = [
    (tags::PATIENT_NAME, VR::PN),
    (tags::PATIENT_ID, VR::LO),
    (tags::PATIENT_BIRTH_DATE, VR::DA),
    (tags::PATIENT_SEX, VR::CS),
    (tags::STUDY_DATE, VR::DA),
    (tags::STUDY_TIME, VR::TM),
    (tags::REFERRING_PHYSICIAN_NAME, VR::PN),
    (tags::STUDY_ID, VR::SH),
    (tags::ACCESSION_NUMBER, VR::SH),
];
const OPTIONAL: [(Tag, VR); 3] = [
    (tags::ISSUER_OF_PATIENT_ID, VR::LO),
    (tags::STUDY_DESCRIPTION, VR::LO),
    (tags::TIMEZONE_OFFSET_FROM_UTC, VR::SH),
];

/// Why there is no object. Nothing of the patient is in the texts.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ObjectError {
    #[error("this is not a complete PDF file")]
    NotPdf,
    #[error("the PDF is larger than 256 MB")]
    TooLarge,
    #[error("the image has no Study Instance UID")]
    NoStudy,
    #[error("an earlier version is not of the same study")]
    OtherStudy,
    #[error("this is no time of the day")]
    Time,
    #[error("the system gave no random numbers")]
    NoRandomNumbers,
    #[error("the DICOM file could not be written: {0}")]
    Write(String),
}

/// An object of the study, by its UIDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    pub series_instance_uid: String,
}

/// A finished report as it was read.
#[derive(Clone, PartialEq, Eq)]
pub struct Version {
    pub study_instance_uid: String,
    pub object: Reference,
    /// `None` when it cannot be read.
    pub number: Option<u32>,
    pub title: String,
    /// `YYYYMMDD` and `HHMMSS`, or empty.
    pub made: [String; 2],
    /// SOP Instance UIDs of the versions that this one follows.
    pub before: Vec<String>,
    /// Written by this program, so a new version may go into its series.
    pub ours: bool,
}

impl std::fmt::Debug for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Version")
            .field("object", &self.object)
            .field("number", &self.number)
            .field("before", &self.before)
            .finish_non_exhaustive()
    }
}

pub struct NewReport<'a> {
    /// Any image of the study.
    pub image: &'a DicomFile,
    pub pdf: &'a [u8],
    pub title: &'a str,
    /// The images that the report is about.
    pub sources: &'a [Reference],
    /// The versions that this one replaces: none for the first, all heads after a conflict.
    pub before: &'a [Version],
    pub software: &'a Software,
    /// Local date, and hour, minute and second.
    pub now: (Day, [u8; 3]),
}

fn text(data: &Obj, tag: Tag) -> Option<String> {
    let text = data.get(tag)?.to_str().ok()?;
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!text.is_empty()).then(|| text.to_owned())
}

fn put(data: &mut Obj, tag: Tag, vr: VR, value: impl Into<PrimitiveValue>) {
    data.put(DataElement::new(tag, vr, value.into()));
}

fn put_items(data: &mut Obj, tag: Tag, items: Vec<Obj>) {
    data.put(DataElement::new(tag, VR::SQ, DataSetSequence::from(items)));
}

/// One short line without a backslash.
fn line(text: &str) -> String {
    let clean = |c: char| if c.is_control() || c == '\\' { ' ' } else { c };
    let line: String = text.trim().chars().map(clean).take(64).collect();
    line.trim_end().to_owned()
}

/// `None` if the system gives no random numbers.
fn new_uid() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    // Marked as a random UUID, as PS3.5 B.2 asks.
    bytes[6] = bytes[6] & 0x0F | 0x40;
    bytes[8] = bytes[8] & 0x3F | 0x80;
    Some(format!("2.25.{}", u128::from_be_bytes(bytes)))
}

/// A PDF begins and ends in a known way. Whether a reader can show it is not known.
pub fn check_pdf(pdf: &[u8]) -> Result<(), ObjectError> {
    if pdf.len() > MAX_PDF {
        return Err(ObjectError::TooLarge);
    }
    let end = &pdf[pdf.len().saturating_sub(1024)..];
    let ends = end.windows(5).any(|w| w == b"%%EOF");
    if pdf.starts_with(b"%PDF-") && ends {
        Ok(())
    } else {
        Err(ObjectError::NotPdf)
    }
}

fn reference(object: &Reference) -> Obj {
    let mut item = Obj::new_empty();
    let class = object.sop_class_uid.as_str();
    put(&mut item, tags::REFERENCED_SOP_CLASS_UID, VR::UI, class);
    let instance = object.sop_instance_uid.as_str();
    put(
        &mut item,
        tags::REFERENCED_SOP_INSTANCE_UID,
        VR::UI,
        instance,
    );
    item
}

impl Version {
    /// `None` when it is no report in a PDF.
    pub fn of(file: &DicomFile) -> Option<Self> {
        let data = file.data_set();
        let class = text(data, tags::SOP_CLASS_UID)?;
        if class != ENCAPSULATED_PDF {
            return None;
        }
        let mut before = Vec::new();
        let items = |data: &Obj, tag| -> Vec<Obj> {
            let items = data.get(tag).and_then(|e| e.items());
            items.unwrap_or_default().to_vec()
        };
        for study in items(data, tags::PREDECESSOR_DOCUMENTS_SEQUENCE) {
            for series in items(&study, tags::REFERENCED_SERIES_SEQUENCE) {
                for object in items(&series, tags::REFERENCED_SOP_SEQUENCE) {
                    before.extend(text(&object, tags::REFERENCED_SOP_INSTANCE_UID));
                }
            }
        }
        let get = |tag| text(data, tag).unwrap_or_default();
        Some(Self {
            study_instance_uid: text(data, tags::STUDY_INSTANCE_UID)?,
            object: Reference {
                sop_class_uid: class,
                sop_instance_uid: text(data, tags::SOP_INSTANCE_UID)?,
                series_instance_uid: get(tags::SERIES_INSTANCE_UID),
            },
            number: get(tags::INSTANCE_NUMBER).parse().ok(),
            title: get(tags::DOCUMENT_TITLE),
            made: [get(tags::CONTENT_DATE), get(tags::CONTENT_TIME)],
            before,
            ours: text(data, CREATOR).is_some_and(|c| c == OWNER),
        })
    }
}

/// The PDF, without the byte that DICOM may add to its end.
pub fn pdf_of(file: &DicomFile) -> Option<Vec<u8>> {
    let data = file.data_set();
    let mut pdf = data
        .get(tags::ENCAPSULATED_DOCUMENT)?
        .to_bytes()
        .ok()?
        .into_owned();
    let length = data.get(tags::ENCAPSULATED_DOCUMENT_LENGTH);
    let length = length.and_then(|l| l.to_int::<usize>().ok());
    if length.is_some_and(|l| l + 1 == pdf.len()) {
        pdf.pop();
    }
    check_pdf(&pdf).ok()?;
    Some(pdf)
}

/// Puts a PDF into a new object. Its SOP Instance UID is new, so nothing is overwritten.
pub fn finish(report: &NewReport) -> Result<(Reference, Vec<u8>), ObjectError> {
    check_pdf(report.pdf)?;
    let image = report.image.data_set();
    let study = text(image, tags::STUDY_INSTANCE_UID).ok_or(ObjectError::NoStudy)?;
    if report.before.iter().any(|v| v.study_instance_uid != study) {
        return Err(ObjectError::OtherStudy);
    }
    let uid = || new_uid().ok_or(ObjectError::NoRandomNumbers);
    let instance = uid()?;
    // A series of another program is not ours to add to.
    let old = report.before.iter().filter(|v| v.ours);
    let old = old.map(|v| &v.object.series_instance_uid);
    let series = match old.filter(|s| !s.is_empty()).next_back() {
        Some(series) => series.clone(),
        None => uid()?,
    };
    let number = report.before.iter().filter_map(|v| v.number).max();
    let number = number.unwrap_or(0).saturating_add(1).min(2_000_000);

    let mut data = Obj::new_empty();
    let d = &mut data;
    let (day, [hour, minute, second]) = report.now;
    if hour > 23 || minute > 59 || second > 59 {
        return Err(ObjectError::Time);
    }
    let date = day.dicom();
    let time = format!("{hour:02}{minute:02}{second:02}");
    put(d, tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192");
    for (tag, vr) in REQUIRED {
        put(d, tag, vr, text(image, tag).unwrap_or_default());
    }
    for (tag, vr) in OPTIONAL {
        if let Some(value) = text(image, tag) {
            put(d, tag, vr, value);
        }
    }
    put(d, tags::STUDY_INSTANCE_UID, VR::UI, study.as_str());
    put(d, tags::SOP_CLASS_UID, VR::UI, ENCAPSULATED_PDF);
    put(d, tags::SOP_INSTANCE_UID, VR::UI, instance.as_str());
    for tag in [
        tags::INSTANCE_CREATION_DATE,
        tags::SERIES_DATE,
        tags::CONTENT_DATE,
    ] {
        put(d, tag, VR::DA, date.as_str());
    }
    for tag in [
        tags::INSTANCE_CREATION_TIME,
        tags::SERIES_TIME,
        tags::CONTENT_TIME,
    ] {
        put(d, tag, VR::TM, time.as_str());
    }
    // Not known for a text. Type 2, so it is there without a value.
    put(
        d,
        tags::ACQUISITION_DATE_TIME,
        VR::DT,
        PrimitiveValue::Empty,
    );
    put(d, CREATOR, VR::LO, OWNER);
    put(d, tags::MODALITY, VR::CS, "DOC");
    put(d, tags::CONVERSION_TYPE, VR::CS, "WSD");
    put(d, tags::SERIES_INSTANCE_UID, VR::UI, series.as_str());
    put(d, tags::SERIES_NUMBER, VR::IS, "9000");
    put(d, tags::SERIES_DESCRIPTION, VR::LO, "Reports");
    put(d, tags::INSTANCE_NUMBER, VR::IS, number.to_string());
    let made_by = [
        (tags::MANUFACTURER, &report.software.manufacturer),
        (tags::MANUFACTURER_MODEL_NAME, &report.software.name),
        (tags::SOFTWARE_VERSIONS, &report.software.version),
    ];
    for (tag, value) in made_by {
        put(d, tag, VR::LO, line(value));
    }
    // The document shows who the patient is.
    put(d, tags::BURNED_IN_ANNOTATION, VR::CS, "YES");
    put(d, tags::DOCUMENT_TITLE, VR::ST, line(report.title));
    put_items(d, tags::CONCEPT_NAME_CODE_SEQUENCE, Vec::new());
    put(d, tags::VERIFICATION_FLAG, VR::CS, "UNVERIFIED");
    if !report.sources.is_empty() {
        let sources = report.sources.iter().map(reference).collect();
        put_items(d, tags::SOURCE_INSTANCE_SEQUENCE, sources);
    }
    if !report.before.is_empty() {
        let mut item = Obj::new_empty();
        put(&mut item, tags::STUDY_INSTANCE_UID, VR::UI, study.as_str());
        let old = report.before.iter().map(|v| {
            let mut old = Obj::new_empty();
            let series = v.object.series_instance_uid.as_str();
            put(&mut old, tags::SERIES_INSTANCE_UID, VR::UI, series);
            put_items(
                &mut old,
                tags::REFERENCED_SOP_SEQUENCE,
                vec![reference(&v.object)],
            );
            old
        });
        put_items(&mut item, tags::REFERENCED_SERIES_SEQUENCE, old.collect());
        put_items(d, tags::PREDECESSOR_DOCUMENTS_SEQUENCE, vec![item]);
    }
    put(
        d,
        tags::MIME_TYPE_OF_ENCAPSULATED_DOCUMENT,
        VR::LO,
        "application/pdf",
    );
    let length = report.pdf.len() as u32;
    put(d, tags::ENCAPSULATED_DOCUMENT_LENGTH, VR::UL, length);
    let mut pdf = report.pdf.to_vec();
    pdf.resize(pdf.len().next_multiple_of(2), 0);
    put(d, tags::ENCAPSULATED_DOCUMENT, VR::OB, pdf);

    let meta = FileMetaTableBuilder::new()
        .media_storage_sop_class_uid(ENCAPSULATED_PDF)
        .media_storage_sop_instance_uid(instance.as_str())
        .implementation_class_uid(IMPLEMENTATION_CLASS_UID)
        .implementation_version_name("VIEWER_REPORT_1")
        .transfer_syntax("1.2.840.10008.1.2.1");
    let failed = |e: &dyn std::error::Error| ObjectError::Write(e.to_string());
    let file = data.with_meta(meta).map_err(|e| failed(&e))?;
    let mut bytes = Vec::new();
    file.write_all(&mut bytes).map_err(|e| failed(&e))?;
    let object = Reference {
        sop_class_uid: ENCAPSULATED_PDF.into(),
        sop_instance_uid: instance,
        series_instance_uid: series,
    };
    Ok((object, bytes))
}
