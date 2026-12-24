//! The values of a study for the fields of a template.

use std::collections::BTreeMap;

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::{StandardDataDictionary, tags};
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::dicom_object::InMemDicomObject;

/// Places the measurements in the document. Ours, Horos has no such field.
pub const MEASUREMENTS: &str = "measurements";
/// Places the key images. Ours too.
pub const KEY_IMAGES: &str = "keyImages";
/// Any attribute of the file, such as `DICOM_FIELD:PatientID` or `DICOM_FIELD:0010,0020`.
/// Names with a colon between them lead into sequences.
pub(crate) const DICOM_FIELD: &str = "DICOM_FIELD:";

/// The names of the values that [`study_fields`] gives, as Horos calls them.
pub const FIELDS: [&str; 15] = [
    "name",
    "patientID",
    "dateOfBirth",
    "patientSex",
    "studyName",
    "date",
    "modality",
    "accessionNumber",
    "referringPhysician",
    "performingPhysician",
    "institutionName",
    "studyInstanceUID",
    "numberOfImages",
    "today",
    "longtoday",
];

/// A day of the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Day {
    year: u16,
    month: u8,
    day: u8,
}

impl Day {
    /// `None` if there is no such day.
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let days = match month {
            2 => 28 + u8::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => 0,
        };
        let fine = (1..=9999).contains(&year) && (1..=days).contains(&day);
        fine.then_some(Self { year, month, day })
    }

    /// Year, month and day.
    pub fn parts(self) -> (u16, u8, u8) {
        (self.year, self.month, self.day)
    }

    /// From DICOM: `YYYYMMDD`, or the old `YYYY.MM.DD`.
    pub fn parse(text: &str) -> Option<Self> {
        let digits: String = text.trim().split('.').collect();
        if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let number = |r: std::ops::Range<usize>| digits[r].parse().ok();
        Self::new(digits[..4].parse().ok()?, number(4..6)?, number(6..8)?)
    }

    pub(crate) fn dicom(self) -> String {
        format!("{:04}{:02}{:02}", self.year, self.month, self.day)
    }

    /// `2026-07-02`, which means the same in every country.
    pub fn short(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `2 July 2026`
    pub fn long(self) -> String {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let month = MONTHS[usize::from(self.month) - 1];
        format!("{} {month} {}", self.day, self.year)
    }
}

/// How dates are written. The year must have four digits: a date of birth has to be clear.
#[derive(Clone, Copy)]
pub struct DateFormat {
    pub short: fn(Day) -> String,
    pub long: fn(Day) -> String,
}

/// `2026-07-02` and `2 July 2026`.
impl Default for DateFormat {
    fn default() -> Self {
        Self {
            short: Day::short,
            long: Day::long,
        }
    }
}

/// The values of all [`FIELDS`]. Those that the file does not have are empty. `file` is any
/// image of the study.
pub fn study_fields(
    file: &DicomFile,
    images: usize,
    today: Day,
    dates: DateFormat,
) -> BTreeMap<String, String> {
    let data = file.data_set();
    let get = |tag| value(data, tag, dates).unwrap_or_default();
    let values = [
        get(tags::PATIENT_NAME),
        get(tags::PATIENT_ID),
        get(tags::PATIENT_BIRTH_DATE),
        get(tags::PATIENT_SEX),
        get(tags::STUDY_DESCRIPTION),
        get(tags::STUDY_DATE),
        get(tags::MODALITY),
        get(tags::ACCESSION_NUMBER),
        get(tags::REFERRING_PHYSICIAN_NAME),
        get(tags::PERFORMING_PHYSICIAN_NAME),
        get(tags::INSTITUTION_NAME),
        get(tags::STUDY_INSTANCE_UID),
        images.to_string(),
        (dates.short)(today),
        (dates.long)(today),
    ];
    let names = FIELDS.iter().map(|n| (*n).to_owned());
    names.zip(values).collect()
}

/// As it is read by people. `None` when there is nothing.
fn value(data: &InMemDicomObject, tag: Tag, dates: DateFormat) -> Option<String> {
    let element = data.get(tag)?;
    let vr = element.header().vr;
    if matches!(
        vr,
        VR::SQ | VR::OB | VR::OW | VR::OF | VR::OD | VR::OL | VR::OV | VR::UN
    ) {
        return None;
    }
    let text = if matches!(vr, VR::ST | VR::LT | VR::UT | VR::UR) {
        // A backslash is ordinary text in these.
        element.to_str().ok()?.trim_end().to_owned()
    } else {
        let parts = element.to_multi_str().ok()?;
        let parts = parts.iter().map(|part| {
            let part = part.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            match vr {
                VR::PN => name(part),
                VR::DA => Day::parse(part).map_or(part.to_owned(), dates.short),
                _ => part.to_owned(),
            }
        });
        let parts: Vec<_> = parts.filter(|p| !p.is_empty()).collect();
        parts.join(", ")
    };
    (!text.is_empty()).then_some(text)
}

/// `Family^Given=Ideographic` as `Family Given`, as in the study list.
fn name(text: &str) -> String {
    let groups = text.split('=').map(|group| {
        let parts = group.split(['^', ' ']).filter(|p| !p.is_empty());
        parts.collect::<Vec<_>>().join(" ")
    });
    groups
        .into_iter()
        .find(|g| !g.is_empty())
        .unwrap_or_default()
}

/// The attribute with this name or number.
fn tag(text: &str) -> Option<Tag> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let digits = text.trim_matches(['(', ')']);
    if let Some((group, element)) = digits.split_once(',') {
        let number = |s: &str| {
            let hex = s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit());
            hex.then(|| u16::from_str_radix(s, 16).ok()).flatten()
        };
        return Some(Tag(number(group)?, number(element)?));
    }
    let find = |name: &str| Some(StandardDataDictionary.by_name(name)?.tag());
    let text: String = text.chars().filter(char::is_ascii_alphanumeric).collect();
    // Horos has the names of an older edition, such as "PatientsName".
    let today = [
        ("Patients", "Patient"),
        ("Physicians", "Physician"),
        ("Operators", "Operators"),
        ("Manufacturers", "Manufacturer"),
    ];
    let older = || {
        let renamed = today.iter().filter(|(old, _)| text.contains(old));
        renamed
            .filter_map(|(old, new)| find(&text.replacen(old, new, 1)))
            .next()
    };
    find(&text).or_else(older)
}

/// The value for `DICOM_FIELD:path`. `None` when there is no such attribute at all, and an
/// empty text when the file has no value for it.
pub(crate) fn dicom_field(
    file: Option<&DicomFile>,
    path: &str,
    dates: DateFormat,
) -> Option<String> {
    let path = path.split(':').map(tag).collect::<Option<Vec<_>>>()?;
    let (last, sequences) = path.split_last()?;
    let mut data = file.map(DicomFile::data_set);
    for sequence in sequences {
        let items = data.and_then(|d| d.get(*sequence)).and_then(|e| e.items());
        data = items.and_then(|i| i.first());
    }
    Some(
        data.and_then(|d| value(d, *last, dates))
            .unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days() {
        let day = |t| Day::parse(t).map(|d| (d.short(), d.long()));
        let is = |short: &str, long: &str| Some((short.to_owned(), long.to_owned()));
        assert_eq!(day("20240229"), is("2024-02-29", "29 February 2024"));
        assert_eq!(day("2023.12.01 "), is("2023-12-01", "1 December 2023"));
        for bad in [
            "",
            "20230229",
            "19000229",
            "20231301",
            "20230100",
            "2023",
            "２0230101",
        ] {
            assert_eq!(day(bad), None, "{bad}");
        }
    }

    #[test]
    fn names_of_attributes() {
        for text in [
            "PatientID",
            "0010,0020",
            "(0010,0020)",
            " Patient ID",
            "Patient's ID",
        ] {
            assert_eq!(tag(text), Some(tags::PATIENT_ID), "{text}");
        }
        assert_eq!(tag("PatientsName"), Some(tags::PATIENT_NAME));
        for text in ["", "Nonsense", "0010", "0010,00", "0010,002g", "+010,0020"] {
            assert_eq!(tag(text), None, "{text}");
        }
    }

    #[test]
    fn names_of_people() {
        assert_eq!(name("Doe^Jane^^Dr"), "Doe Jane Dr");
        assert_eq!(name("=山田^太郎=やまだ"), "山田 太郎");
        assert_eq!(name("^^="), "");
    }
}
