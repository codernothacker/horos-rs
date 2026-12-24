//! Directory records made from files: which type, and which keys.
//!
//! The types and keys are those of PS3.3 Annex F, with the keys that the
//! General Purpose profiles add (PS3.11 Table D.3-2 and Table H.3-2).

use dicom_core::value::{DataSetSequence, PrimitiveValue, Value};
use dicom_core::{DataElement, Tag, VR};
use dicom_dictionary_std::tags;
use viewer_dicom_core::dicom_object::InMemDicomObject;

pub(crate) type Obj = InMemDicomObject;

/// A value in the DICOMDIR that is not as in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Change {
    /// The file has no value, or none that is valid, but the DICOMDIR must
    /// have one. A stated replacement is used.
    Replaced,
    /// Too long or with characters that are not allowed: shortened or
    /// cleaned.
    Adjusted,
}

/// The study date of a record when neither the file nor its series has one.
const NO_DAY: &str = "19000101";
/// How a Patient ID starts that was made up, because there was none.
const NO_ID: &str = "NO-ID-";
/// A private block in our records: which attributes were made up. Without it a
/// replacement looks like a value of the file.
const CREATOR_TAG: Tag = Tag(0x0009, 0x0010);
const OWNER: &str = "VIEWER MEDIA 1";
const MADE_UP: Tag = Tag(0x0009, 0x1001);

pub(crate) fn no_id(number: usize) -> String {
    format!("{NO_ID}{number}")
}

/// Notes in a record which of its values were made up.
pub(crate) fn mark(record: &mut Obj, made_up: &[Tag]) {
    if made_up.is_empty() {
        return;
    }
    let owner = PrimitiveValue::from(OWNER);
    record.put(DataElement::new(CREATOR_TAG, VR::LO, owner));
    let made_up = PrimitiveValue::Tags(made_up.iter().copied().collect());
    record.put(DataElement::new(MADE_UP, VR::AT, made_up));
}

/// Whether a value of a record was made up by this program. `ours` is whether
/// the program wrote the DICOMDIR.
pub(crate) fn is_made_up(record: &Obj, tag: Tag, ours: bool) -> bool {
    if text(record, CREATOR_TAG) == OWNER
        && let Some(element) = record.get(MADE_UP)
        && let Some(PrimitiveValue::Tags(tags)) = element.value().primitive()
        && tags.contains(&tag)
    {
        return true;
    }
    // The first versions did not note it.
    let value = || text(record, tag);
    ours && match tag {
        tags::STUDY_DATE => value() == NO_DAY,
        tags::PATIENT_ID => value().starts_with(NO_ID),
        _ => false,
    }
}

/// What an attribute gets when there is no value for it.
#[derive(Clone, Copy)]
enum Need {
    /// Type 1, with the replacement.
    Value(&'static str),
    /// Type 1, a day: that of the study.
    Day,
    /// Type 1, a number: the next one.
    Number,
    /// Type 2.
    Empty,
    /// Type 1C or 3: only when the file has it.
    Present,
}

use Need::{Day, Empty, Number, Present, Value as Or};

type Key = (Tag, VR, Need);

const PATIENT: &[Key] = &[
    (tags::PATIENT_NAME, VR::PN, Empty),
    (tags::PATIENT_BIRTH_DATE, VR::DA, Present),
    (tags::PATIENT_SEX, VR::CS, Present),
];
const STUDY: &[Key] = &[
    (tags::STUDY_TIME, VR::TM, Or("000000")),
    (tags::ACCESSION_NUMBER, VR::SH, Empty),
    (tags::STUDY_DESCRIPTION, VR::LO, Empty),
    (tags::STUDY_ID, VR::SH, Number),
];
const SERIES: &[Key] = &[
    (tags::MODALITY, VR::CS, Or("OT")),
    (tags::SERIES_NUMBER, VR::IS, Number),
    (tags::SERIES_DESCRIPTION, VR::LO, Present),
    (tags::INSTITUTION_NAME, VR::LO, Present),
    (tags::INSTITUTION_ADDRESS, VR::ST, Present),
    (tags::PERFORMING_PHYSICIAN_NAME, VR::PN, Present),
];
const NUMBER: Key = (tags::INSTANCE_NUMBER, VR::IS, Number);
const DATE: Key = (tags::CONTENT_DATE, VR::DA, Day);
const TIME: Key = (tags::CONTENT_TIME, VR::TM, Or("000000"));
const LABEL: Key = (tags::CONTENT_LABEL, VR::CS, Or("UNKNOWN"));
const DESCRIPTION: Key = (tags::CONTENT_DESCRIPTION, VR::LO, Empty);
const CREATOR: Key = (tags::CONTENT_CREATOR_NAME, VR::PN, Empty);
const TITLE: Key = (tags::CONCEPT_NAME_CODE_SEQUENCE, VR::SQ, Or(""));
const CONTENT: Key = (tags::CONTENT_SEQUENCE, VR::SQ, Present);
const FRAMES: Key = (tags::NUMBER_OF_FRAMES, VR::IS, Present);
/// For IMAGE and SPECTROSCOPY.
const PLACE: &[Key] = &[
    (tags::REFERENCED_IMAGE_SEQUENCE, VR::SQ, Present),
    (tags::FRAME_OF_REFERENCE_UID, VR::UI, Present),
    (
        tags::SYNCHRONIZATION_FRAME_OF_REFERENCE_UID,
        VR::UI,
        Present,
    ),
    (tags::ACQUISITION_TIME_SYNCHRONIZED, VR::CS, Present),
    (tags::ACQUISITION_DATE_TIME, VR::DT, Present),
    (tags::IMAGE_POSITION_PATIENT, VR::DS, Present),
    (tags::IMAGE_ORIENTATION_PATIENT, VR::DS, Present),
    (tags::PIXEL_SPACING, VR::DS, Present),
];
const LABELLED: &[Key] = &[NUMBER, DATE, TIME, LABEL, DESCRIPTION, CREATOR];

/// The keys of the records below a series.
fn keys(kind: &str) -> &'static [Key] {
    match kind {
        "IMAGE" => &[
            NUMBER,
            FRAMES,
            (tags::IMAGE_TYPE, VR::CS, Present),
            (tags::CALIBRATION_IMAGE, VR::CS, Present),
            (tags::LOSSY_IMAGE_COMPRESSION_RATIO, VR::DS, Present),
            (tags::ROWS, VR::US, Present),
            (tags::COLUMNS, VR::US, Present),
        ],
        "SPECTROSCOPY" => &[
            NUMBER,
            DATE,
            TIME,
            (tags::NUMBER_OF_FRAMES, VR::IS, Or("1")),
            (tags::IMAGE_TYPE, VR::CS, Or("DERIVED\\SECONDARY")),
            (tags::ROWS, VR::US, Or("1")),
            (tags::COLUMNS, VR::US, Or("1")),
            (tags::DATA_POINT_ROWS, VR::UL, Or("1")),
            (tags::DATA_POINT_COLUMNS, VR::UL, Or("1")),
            (tags::REFERENCED_IMAGE_EVIDENCE_SEQUENCE, VR::SQ, Present),
        ],
        "RT DOSE" => &[
            NUMBER,
            (tags::DOSE_SUMMATION_TYPE, VR::CS, Or("UNKNOWN")),
            (tags::DOSE_COMMENT, VR::LO, Present),
        ],
        "RT STRUCTURE SET" => &[
            NUMBER,
            (tags::STRUCTURE_SET_LABEL, VR::SH, Or("UNKNOWN")),
            (tags::STRUCTURE_SET_DATE, VR::DA, Empty),
            (tags::STRUCTURE_SET_TIME, VR::TM, Empty),
        ],
        "RT PLAN" => &[
            NUMBER,
            (tags::RT_PLAN_LABEL, VR::SH, Or("UNKNOWN")),
            (tags::RT_PLAN_DATE, VR::DA, Empty),
            (tags::RT_PLAN_TIME, VR::TM, Empty),
        ],
        "RT TREAT RECORD" => &[
            NUMBER,
            (tags::TREATMENT_DATE, VR::DA, Empty),
            (tags::TREATMENT_TIME, VR::TM, Empty),
        ],
        "PRESENTATION" => &[
            NUMBER,
            (tags::PRESENTATION_CREATION_DATE, VR::DA, Day),
            (tags::PRESENTATION_CREATION_TIME, VR::TM, Or("000000")),
            LABEL,
            DESCRIPTION,
            CREATOR,
            (tags::REFERENCED_SERIES_SEQUENCE, VR::SQ, Present),
            (tags::BLENDING_SEQUENCE, VR::SQ, Present),
        ],
        "SR DOCUMENT" => &[
            NUMBER,
            (tags::COMPLETION_FLAG, VR::CS, Or("PARTIAL")),
            (tags::VERIFICATION_FLAG, VR::CS, Or("UNVERIFIED")),
            DATE,
            TIME,
            TITLE,
            CONTENT,
        ],
        "KEY OBJECT DOC" => &[NUMBER, DATE, TIME, TITLE, CONTENT],
        "WAVEFORM" => &[NUMBER, DATE, TIME],
        "RAW DATA" => &[(tags::INSTANCE_NUMBER, VR::IS, Empty), DATE, TIME],
        "SURFACE SCAN" => &[DATE, TIME],
        "ENCAP DOC" => &[
            NUMBER,
            (tags::CONTENT_DATE, VR::DA, Empty),
            (tags::CONTENT_TIME, VR::TM, Empty),
            (tags::DOCUMENT_TITLE, VR::ST, Empty),
            (tags::HL7_INSTANCE_IDENTIFIER, VR::ST, Present),
            (tags::CONCEPT_NAME_CODE_SEQUENCE, VR::SQ, Empty),
            (
                tags::MIME_TYPE_OF_ENCAPSULATED_DOCUMENT,
                VR::LO,
                Or("application/octet-stream"),
            ),
        ],
        "ASSESSMENT" => &[
            NUMBER,
            (tags::INSTANCE_CREATION_DATE, VR::DA, Day),
            (tags::INSTANCE_CREATION_TIME, VR::TM, Empty),
        ],
        "RADIOTHERAPY" => &[
            NUMBER,
            (tags::USER_CONTENT_LABEL, VR::SH, Present),
            (tags::USER_CONTENT_LONG_LABEL, VR::LO, Present),
            DESCRIPTION,
            CREATOR,
        ],
        "STEREOMETRIC" | "PLAN" => &[],
        _ => LABELLED,
    }
}

/// The record type for a storage SOP class. `None` for one that needs a
/// record outside of patients or that nothing is known about.
pub(crate) fn kind(class: &str, has_pixels: bool) -> Option<&'static str> {
    let number = class
        .strip_prefix("1.2.840.10008.5.1.4.1.1.")
        .unwrap_or("private");
    let (family, member) = number.split_once('.').unwrap_or((number, ""));
    Some(match (family, member) {
        ("4", "2") => "SPECTROSCOPY",
        // Without a member these are the retired standalone curves and tables.
        ("9", m) if !m.is_empty() => "WAVEFORM",
        ("11", m) if !m.is_empty() => "PRESENTATION",
        ("66", "") => "RAW DATA",
        ("66", "1" | "3") => "REGISTRATION",
        ("66", "2") => "FIDUCIAL",
        ("66", "5") => "SURFACE",
        ("66", "6") => "TRACT",
        ("67", _) => "VALUE MAP",
        ("68", _) => "SURFACE SCAN",
        ("77", "1.5.3") => "STEREOMETRIC",
        ("78", "6") => "SR DOCUMENT",
        ("78", _) | ("80", "1") => "MEASUREMENT",
        ("79", "1") => "SR DOCUMENT",
        ("88", "59") => "KEY OBJECT DOC",
        ("88", _) => "SR DOCUMENT",
        ("90", "1") => "ASSESSMENT",
        ("91", "1") => "ANNOTATION",
        ("104", _) => "ENCAP DOC",
        ("131", _) => "PRESENTATION",
        ("481", "2") => "RT DOSE",
        ("481", "3") => "RT STRUCTURE SET",
        ("481", "5" | "8") => "RT PLAN",
        ("481", "4" | "6" | "7" | "9") => "RT TREAT RECORD",
        ("481", "10" | "11" | "12" | "13" | "14" | "15" | "16")
        | ("481", "17" | "18" | "19" | "20" | "21" | "22") => "RADIOTHERAPY",
        ("34", "7" | "10") => "PLAN",
        _ if has_pixels => "IMAGE",
        _ => return None,
    })
}

/// Collects one record.
pub(crate) struct Maker<'a> {
    pub source: &'a Obj,
    pub record: Obj,
    pub changes: Vec<(Tag, Change)>,
}

impl<'a> Maker<'a> {
    pub fn new(source: &'a Obj, kind: &str) -> Self {
        let mut record = Obj::new_empty();
        for tag in [
            tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
            tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
        ] {
            record.put(DataElement::new(tag, VR::UL, PrimitiveValue::from(0u32)));
        }
        let used = PrimitiveValue::from(0xFFFFu16);
        record.put(DataElement::new(tags::RECORD_IN_USE_FLAG, VR::US, used));
        let mut out = Self {
            source,
            record,
            changes: Vec::new(),
        };
        out.set(tags::DIRECTORY_RECORD_TYPE, VR::CS, kind);
        out
    }

    pub fn set(&mut self, tag: Tag, vr: VR, value: &str) {
        let value = match vr {
            VR::US => PrimitiveValue::from(value.parse::<u16>().unwrap_or(0)),
            VR::UL => PrimitiveValue::from(value.parse::<u32>().unwrap_or(0)),
            // A backslash is ordinary text in this one.
            VR::ST => PrimitiveValue::from(value),
            _ => PrimitiveValue::Strs(value.split('\\').map(str::to_owned).collect()),
        };
        self.record.put(DataElement::new(tag, vr, value));
    }

    /// The value in the file, made to fit. Notes when it had to be changed.
    pub fn text(&mut self, tag: Tag, vr: VR) -> Option<String> {
        let raw = text(self.source, tag);
        let fits = fit(vr, &raw)?;
        // Other ways to write a number, a day or a time are not worth a note.
        if fits != raw && matches!(vr, VR::CS | VR::SH | VR::LO | VR::PN | VR::ST) {
            self.changes.push((tag, Change::Adjusted));
        }
        Some(fits)
    }

    pub fn replace(&mut self, tag: Tag, vr: VR, value: &str) {
        self.changes.push((tag, Change::Replaced));
        self.set(tag, vr, value);
    }

    fn all(&mut self, keys: &[Key], day: &str, number: usize) {
        for (tag, vr, need) in keys {
            if *vr == VR::SQ {
                self.sequence(*tag, *need);
                continue;
            }
            match (self.text(*tag, *vr), need) {
                (Some(value), _) => self.set(*tag, *vr, &value),
                (None, Or(other)) => self.replace(*tag, *vr, other),
                (None, Day) => self.replace(*tag, *vr, day),
                (None, Number) => self.replace(*tag, *vr, &number.to_string()),
                (None, Empty) => self.set(*tag, *vr, ""),
                (None, Present) => {}
            }
        }
    }

    /// The attributes that got a replacement.
    pub fn made_up(&self) -> Vec<Tag> {
        let replaced = self.changes.iter().filter(|c| c.1 == Change::Replaced);
        replaced.map(|c| c.0).collect()
    }

    fn sequence(&mut self, tag: Tag, need: Need) {
        let mut items = nested(self.source, tag);
        match tag {
            // Only the modifiers of the title.
            tags::CONTENT_SEQUENCE => {
                items.retain(|i| text(i, tags::RELATIONSHIP_TYPE) == "HAS CONCEPT MOD");
            }
            tags::REFERENCED_IMAGE_SEQUENCE => {
                if items.is_empty() {
                    items = shared(self.source, tag);
                }
                let keep = [
                    tags::REFERENCED_SOP_CLASS_UID,
                    tags::REFERENCED_SOP_INSTANCE_UID,
                ];
                items
                    .iter_mut()
                    .for_each(|i| i.retain(|e| keep.contains(&e.header().tag)));
                items.retain(|i| i.iter().count() == keep.len());
            }
            _ => {}
        }
        if items.is_empty() {
            match need {
                Present => return,
                Or(_) => {
                    self.changes.push((tag, Change::Replaced));
                    let mut code = Obj::new_empty();
                    for (tag, vr, value) in [
                        (tags::CODE_VALUE, VR::SH, "UNKNOWN"),
                        (tags::CODING_SCHEME_DESIGNATOR, VR::SH, "99VIEWER"),
                        (tags::CODE_MEANING, VR::LO, "Unknown"),
                    ] {
                        code.put(DataElement::new(tag, vr, PrimitiveValue::from(value)));
                    }
                    items.push(code);
                }
                _ => {}
            }
        }
        let value: Value<Obj, Vec<u8>> = Value::from(DataSetSequence::from(items));
        self.record.put(DataElement::new(tag, VR::SQ, value));
    }

    pub fn patient(&mut self) {
        self.all(PATIENT, "", 0);
    }

    /// `number` is used when there is no Study ID.
    pub fn study(&mut self, number: usize) {
        let mut dates = [
            tags::STUDY_DATE,
            tags::SERIES_DATE,
            tags::ACQUISITION_DATE,
            tags::CONTENT_DATE,
        ]
        .into_iter()
        .map(|tag| fit(VR::DA, &text(self.source, tag)));
        let own = dates.next().flatten();
        let other = dates.flatten().next();
        let day = match own {
            Some(day) => {
                self.set(tags::STUDY_DATE, VR::DA, &day);
                day
            }
            None => {
                let day = other.unwrap_or_else(|| NO_DAY.into());
                self.replace(tags::STUDY_DATE, VR::DA, &day);
                day
            }
        };
        self.all(STUDY, &day, number);
    }

    pub fn series(&mut self, number: usize) {
        self.all(SERIES, "", number);
    }

    /// A record that names a file.
    pub fn leaf(&mut self, kind: &str, day: &str, number: usize) {
        self.all(keys(kind), day, number);
        if matches!(kind, "IMAGE" | "SPECTROSCOPY") {
            self.all(PLACE, day, number);
            for tag in [
                tags::IMAGE_POSITION_PATIENT,
                tags::IMAGE_ORIENTATION_PATIENT,
                tags::PIXEL_SPACING,
            ] {
                self.shared_geometry(tag);
            }
        }
        if kind == "SR DOCUMENT" && text(&self.record, tags::VERIFICATION_FLAG) == "VERIFIED" {
            let last = nested(self.source, tags::VERIFYING_OBSERVER_SEQUENCE).pop();
            let time = last.map(|i| text(&i, tags::VERIFICATION_DATE_TIME));
            match time.and_then(|t| fit(VR::DT, &t)) {
                Some(time) => self.set(tags::VERIFICATION_DATE_TIME, VR::DT, &time),
                None => self.replace(tags::VERIFICATION_DATE_TIME, VR::DT, day),
            }
        }
    }

    /// Enhanced images have it in the shared functional groups.
    fn shared_geometry(&mut self, tag: Tag) {
        if self.record.get(tag).is_some() {
            return;
        }
        let group = match tag {
            tags::IMAGE_POSITION_PATIENT => tags::PLANE_POSITION_SEQUENCE,
            tags::IMAGE_ORIENTATION_PATIENT => tags::PLANE_ORIENTATION_SEQUENCE,
            _ => tags::PIXEL_MEASURES_SEQUENCE,
        };
        let value = shared(self.source, group).first().map(|i| text(i, tag));
        if let Some(value) = value.and_then(|v| fit(VR::DS, &v)) {
            self.set(tag, VR::DS, &value);
        }
    }
}

/// A record that several files share.
#[derive(Clone, Copy)]
pub(crate) enum Shared {
    Patient,
    Study,
    Series,
}

/// Add what the earlier files of the same patient, study or series did not
/// have. `made_up` are the attributes that got a replacement.
pub(crate) fn complete(shared: Shared, source: &Obj, record: &mut Obj, made_up: &mut Vec<Tag>) {
    let date = (tags::STUDY_DATE, VR::DA, Day);
    let keys = match shared {
        Shared::Patient => PATIENT.to_vec(),
        Shared::Study => [&[date], STUDY].concat(),
        Shared::Series => SERIES.to_vec(),
    };
    for (tag, vr, _) in keys {
        let known = !text(record, tag).is_empty() && !made_up.contains(&tag);
        if known {
            continue;
        }
        if let Some(value) = fit(vr, &text(source, tag)) {
            record.put(DataElement::new(tag, vr, PrimitiveValue::from(value)));
            made_up.retain(|t| *t != tag);
        }
    }
}

/// Copies of the items, without a character set of their own: a record has one
/// for all its text.
fn nested(obj: &Obj, tag: Tag) -> Vec<Obj> {
    fn copy(obj: &Obj) -> Obj {
        let elements = obj.iter().filter_map(|e| {
            let tag = e.header().tag;
            if tag == tags::SPECIFIC_CHARACTER_SET {
                return None;
            }
            match e.items() {
                Some(items) => {
                    let items: Vec<_> = items.iter().map(copy).collect();
                    let value: Value<Obj, Vec<u8>> = Value::from(DataSetSequence::from(items));
                    Some(DataElement::new(tag, VR::SQ, value))
                }
                None => Some(e.clone()),
            }
        });
        Obj::from_element_iter(elements.collect::<Vec<_>>())
    }
    let items = obj.get(tag).and_then(|e| e.items()).unwrap_or_default();
    items.iter().map(copy).collect()
}

/// A sequence in the shared functional groups.
fn shared(obj: &Obj, tag: Tag) -> Vec<Obj> {
    let groups = obj.get(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE);
    let first = groups.and_then(|e| e.items()).and_then(|i| i.first());
    first.map_or(Vec::new(), |g| nested(g, tag))
}

pub(crate) fn text(obj: &Obj, tag: Tag) -> String {
    let element = obj.get(tag);
    let text = element.and_then(|e| e.to_str().ok()).unwrap_or_default();
    text.trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .to_owned()
}

/// The value as this VR allows it, or `None` when nothing is left.
pub(crate) fn fit(vr: VR, value: &str) -> Option<String> {
    let value = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let short = |s: &str, n: usize| s.chars().take(n).collect::<String>().trim().to_owned();
    let plain = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control())
            .map(|c| if c == '\\' { '/' } else { c })
            .collect::<String>()
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let each = |f: &dyn Fn(&str) -> Option<String>| {
        let parts: Option<Vec<_>> = value.split('\\').map(|v| f(v.trim())).collect();
        parts.map(|p| p.join("\\"))
    };
    let out = match vr {
        VR::DA => {
            let day = value.replace(['.', '-', '/'], "");
            let valid = day.len() == 8
                && digits(&day)
                && (1..=12).contains(&day[4..6].parse().unwrap_or(0))
                && (1..=31).contains(&day[6..].parse().unwrap_or(0));
            valid.then_some(day)?
        }
        VR::TM => {
            let time = value.replace(':', "");
            let (whole, part) = time.split_once('.').unwrap_or((&time, "0"));
            let valid = matches!(whole.len(), 2 | 4 | 6)
                && digits(whole)
                // 60 is a leap second.
                && whole.as_bytes().chunks(2).zip([23, 59, 60]).all(|(two, most)| {
                    (two[0] - b'0') * 10 + two[1] - b'0' <= most
                })
                && (whole.len() == 6 || !time.contains('.'))
                && matches!(part.len(), 1..=6)
                && digits(part);
            valid.then(|| time.clone())?
        }
        VR::DT => {
            let allowed = |b: u8| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-');
            let valid = (4..=26).contains(&value.len()) && value.bytes().all(allowed);
            valid.then(|| value.to_owned())?
        }
        VR::IS | VR::US | VR::UL => value.parse::<i32>().ok()?.to_string(),
        VR::DS => each(&|v| {
            let number: f64 = v.parse().ok()?;
            // Some writers give more digits than allowed.
            let number = if v.len() > 16 {
                [format!("{number}"), format!("{number:.8e}")]
                    .into_iter()
                    .find(|s| s.len() <= 16)?
            } else {
                v.to_owned()
            };
            Some(number)
        })?,
        VR::UI => {
            let allowed = |b: u8| b.is_ascii_digit() || b == b'.';
            let valid = value.len() <= 64 && value.bytes().all(allowed);
            valid.then(|| value.to_owned())?
        }
        VR::CS => each(&|v| {
            let code = v.to_uppercase();
            let allowed = |c: char| matches!(c, 'A'..='Z' | '0'..='9' | ' ' | '_');
            let code: String = code
                .chars()
                .map(|c| if allowed(c) { c } else { '_' })
                .collect();
            Some(short(&code, 16))
        })?,
        VR::SH => short(&plain(value), 16),
        VR::LO => short(&plain(value), 64),
        VR::PN => {
            let groups = value.split('=').take(3);
            groups
                .map(|g| short(&plain(g), 64))
                .collect::<Vec<_>>()
                .join("=")
        }
        VR::ST => value.chars().take(1024).collect(),
        _ => value.to_owned(),
    };
    (!out.is_empty()).then_some(out)
}
