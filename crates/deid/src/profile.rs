use std::collections::BTreeMap;

use dicom_core::dictionary::VirtualVr;
use dicom_core::{Tag, VR};

use crate::data::dictionary_vr;
use crate::dates;
use crate::error::{Error, Result};

/// What happens to dates and times.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dates {
    /// Removed, or set to a dummy where the standard needs a value.
    #[default]
    Remove,
    /// Retain Longitudinal Temporal Information with Modified Dates. All dates
    /// of a patient move back by the same random number of days, 1 to 3650.
    /// The time of day stays.
    Shift,
    /// Retain Longitudinal Temporal Information with Full Dates.
    Keep,
}

/// The Basic Application Level Confidentiality Profile of PS3.15 Annex E, and
/// which of its options apply. The default is the basic profile with all free
/// text removed.
#[derive(Clone, Debug)]
pub struct Profile {
    pub dates: Dates,
    /// Age, sex, size, weight and similar. Free text such as allergies is
    /// still removed.
    pub retain_patient_characteristics: bool,
    /// Station, serial numbers, and also manufacturer, model, software and
    /// acquisition names, which the standard's table does not list. AE titles
    /// are still removed.
    pub retain_device_identity: bool,
    pub retain_uids: bool,
    /// Clean Descriptors, by removal: free text that the standard's table does
    /// not list is replaced too, such as the manufacturer or a segment label.
    /// Without it such text stays unless it repeats a name or number that
    /// identifies the patient. On by default.
    pub clean_descriptors: bool,
    /// Keep overlay planes. They can show names. This departs from the
    /// profile, so the copy then does not claim to follow it.
    pub keep_overlays: bool,
    /// Structured reports are refused without this. Their content is replaced
    /// by one dummy item.
    pub allow_structured_reports: bool,
    /// Encapsulated documents are refused without this. The document is
    /// replaced by a blank one.
    pub allow_encapsulated_documents: bool,
    /// Videos are refused without this. The video itself is not changed: names in
    /// its pictures, its sound and the text inside it stay, and are not found.
    pub allow_videos: bool,
    replacements: BTreeMap<Tag, String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            dates: Dates::Remove,
            retain_patient_characteristics: false,
            retain_device_identity: false,
            retain_uids: false,
            clean_descriptors: true,
            keep_overlays: false,
            allow_structured_reports: false,
            allow_encapsulated_documents: false,
            allow_videos: false,
            replacements: BTreeMap::new(),
        }
    }
}

impl Profile {
    /// Write `value` in the main data set of every copy, also when the source
    /// lacks the attribute. Only standard text attributes that do not define
    /// how the object is read or identified can be chosen.
    pub fn replace(&mut self, tag: Tag, value: impl Into<String>) -> Result<()> {
        let value = value.into();
        let refuse = |reason| Err(Error::Replacement { tag, reason });
        let Some(VirtualVr::Exact(vr)) = dictionary_vr(tag) else {
            return refuse("not a standard text attribute");
        };
        // UIDs are mapped, group 0028 describes the pixels, and the last ones
        // say that and how the copy was de-identified.
        let fixed = matches!(tag.0, 0x0000..=0x0007 | 0x0028)
            || matches!(tag, Tag(0x0008, 0x0005) | Tag(0x0012, 0x0062..=0x0064));
        if fixed {
            return refuse("the attribute cannot be chosen");
        }
        let limit = match vr {
            VR::AE | VR::CS | VR::SH | VR::DS => 16,
            VR::LO => 64,
            VR::PN => 64 * 3 + 2,
            VR::IS => 12,
            VR::ST => 1024,
            VR::LT => 10_240,
            VR::DA | VR::TM | VR::DT | VR::AS | VR::UC | VR::UT => usize::MAX,
            _ => return refuse("not a text attribute"),
        };
        let breaks = matches!(vr, VR::ST | VR::LT | VR::UT);
        let plain = |c: char| !c.is_control() || breaks && matches!(c, '\r' | '\n' | '\t');
        let fits = value.chars().count() <= limit
            && value.chars().all(plain)
            && (breaks || !value.contains('\\'));
        let valid = value.is_empty()
            || match vr {
                VR::DA => dates::is_date(&value),
                VR::TM => dates::is_time(&value),
                VR::DT => dates::is_date_time(&value),
                VR::AS => is_age(&value),
                VR::CS => is_code(&value),
                VR::DS | VR::IS => is_number(&value, vr == VR::IS),
                VR::AE => value.is_ascii(),
                _ => true,
            };
        if !fits || !valid {
            return refuse("the value does not fit the attribute");
        }
        self.replacements.insert(tag, value);
        Ok(())
    }

    pub fn replacements(&self) -> impl Iterator<Item = (Tag, &str)> {
        self.replacements.iter().map(|(t, v)| (*t, v.as_str()))
    }
}

pub(crate) fn is_age(text: &str) -> bool {
    matches!(text.as_bytes(), [a, b, c, b'D' | b'W' | b'M' | b'Y']
        if [a, b, c].iter().all(|d| d.is_ascii_digit()))
}

pub(crate) fn is_code(text: &str) -> bool {
    let allowed = |b| matches!(b, b'A'..=b'Z' | b'0'..=b'9' | b' ' | b'_');
    text.len() <= 16 && text.bytes().all(allowed)
}

pub(crate) fn is_number(text: &str, integer: bool) -> bool {
    // Some writers give more digits than the 16 characters allowed.
    let allowed = |b| matches!(b, b'0'..=b'9' | b'+' | b'-');
    if integer {
        return text.len() <= 12 && text.bytes().all(allowed) && text.parse::<i64>().is_ok();
    }
    text.len() <= 32
        && text
            .bytes()
            .all(|b| allowed(b) || matches!(b, b'.' | b'e' | b'E'))
        && text.parse::<f64>().is_ok()
}
