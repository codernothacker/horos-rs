//! Conditions of a search that a node may leave out of its answer.
//!
//! DICOM lets a node ignore them: it then answers with studies that nobody asked for. So what
//! comes back is compared with what was asked, and what a node has not checked is told.

use std::fmt;

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::{StandardDataDictionary, tags};
use dicom_object::InMemDicomObject;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::matching::matches;

pub(crate) const STUDY_COMMENTS: Tag = Tag(0x0032, 0x4000);
pub(crate) const INTERPRETATION_STATUS_ID: Tag = Tag(0x4008, 0x0212);

/// Which days a birth date stands for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Born {
    #[default]
    On,
    /// That day included.
    Before,
    /// That day included.
    After,
}

/// An attribute that the user has chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnKey {
    group: u16,
    element: u16,
}

/// Kinds of values that are text, which is all that can be typed.
const TEXTS: [VR; 16] = [
    VR::AE,
    VR::AS,
    VR::CS,
    VR::DA,
    VR::DS,
    VR::DT,
    VR::IS,
    VR::LO,
    VR::LT,
    VR::PN,
    VR::SH,
    VR::ST,
    VR::TM,
    VR::UC,
    VR::UI,
    VR::UT,
];

impl OwnKey {
    /// From `0010,1010`, `(0010,1010)`, `00101010` or a keyword such as `PatientAge`.
    pub fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        let digits: String = text.chars().filter(|c| !"(), ".contains(*c)).collect();
        let number = |from: usize| u16::from_str_radix(digits.get(from..from + 4)?, 16).ok();
        let tag = match digits.len() == 8 && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            true => Tag(number(0)?, number(4)?),
            false => StandardDataDictionary.by_name(text)?.tag(),
        };
        Self::of(tag)
    }

    /// `None` when it cannot be searched for.
    pub fn of(tag: Tag) -> Option<Self> {
        // These say how the question is written, or are counted by the node.
        const NOT: [Tag; 6] = [
            tags::SPECIFIC_CHARACTER_SET,
            tags::QUERY_RETRIEVE_LEVEL,
            tags::RETRIEVE_AE_TITLE,
            tags::INSTANCE_AVAILABILITY,
            tags::NUMBER_OF_STUDY_RELATED_SERIES,
            tags::NUMBER_OF_STUDY_RELATED_INSTANCES,
        ];
        let known = tag.0 >= 8 && tag.0.is_multiple_of(2) && tag.1 != 0 && !NOT.contains(&tag);
        let entry = StandardDataDictionary.by_tag(tag).filter(|_| known)?;
        TEXTS.contains(&entry.vr().relaxed()).then_some(Self {
            group: tag.0,
            element: tag.1,
        })
    }

    pub fn tag(self) -> Tag {
        Tag(self.group, self.element)
    }

    /// The keyword of the standard.
    pub fn name(self) -> String {
        let entry = StandardDataDictionary.by_tag(self.tag());
        entry.map_or_else(|| self.to_string(), |e| e.alias().to_owned())
    }
}

/// `0010,1010`
impl fmt::Display for OwnKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04X},{:04X}", self.group, self.element)
    }
}

/// What a node may have ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    BirthDate,
    Physician,
    Institution,
    Comments,
    Status,
    Own(OwnKey),
}

/// What was asked for in one of these attributes.
#[derive(Clone)]
pub(crate) struct Asked {
    condition: Condition,
    tag: Tag,
    value: String,
}

impl Asked {
    /// The node has not said this of the study, or says something else.
    fn is_open(&self, object: &InMemDicomObject) -> bool {
        let element = object.get(self.tag);
        let values = element.and_then(|e| e.to_multi_str().ok());
        let values: Vec<String> = values
            .iter()
            .flat_map(|all| all.iter())
            .map(|v| v.trim_matches([' ', '\0']).to_owned())
            .collect();
        let vr = StandardDataDictionary.by_tag(self.tag);
        let vr = vr.map_or(VR::LO, |e| e.vr().relaxed());
        !matches(vr, &self.value, &values)
    }
}

/// The conditions among `keys` that a node may ignore.
pub(crate) fn optional(keys: &[(Tag, String)], own: Option<OwnKey>) -> Vec<Asked> {
    let condition = |tag: Tag| match tag {
        _ if own.is_some_and(|o| o.tag() == tag) => own.map(Condition::Own),
        tags::PATIENT_BIRTH_DATE => Some(Condition::BirthDate),
        tags::REFERRING_PHYSICIAN_NAME => Some(Condition::Physician),
        tags::INSTITUTION_NAME => Some(Condition::Institution),
        STUDY_COMMENTS => Some(Condition::Comments),
        INTERPRETATION_STATUS_ID => Some(Condition::Status),
        _ => None,
    };
    let asked = keys.iter().filter_map(|(tag, value)| {
        Some(Asked {
            condition: condition(*tag)?,
            tag: *tag,
            value: value.clone(),
        })
    });
    asked.collect()
}

/// Those that this answer does not show to hold.
pub(crate) fn unchecked(asked: &[Asked], object: &InMemDicomObject) -> Vec<Condition> {
    let open = asked.iter().filter(|a| a.is_open(object));
    open.map(|a| a.condition).collect()
}

/// The own condition has to be about something that no other field asks for.
pub(crate) fn add_own(keys: &mut Vec<(Tag, String)>, key: OwnKey, value: String) -> Result<()> {
    // It may come from a file, and the dictionary may have changed.
    if OwnKey::of(key.tag()).is_none() {
        return Err(Error::Invalid("this attribute cannot be searched for"));
    }
    if keys.iter().any(|(tag, _)| *tag == key.tag()) {
        return Err(Error::Invalid(
            "there is a condition for this attribute already",
        ));
    }
    keys.push((key.tag(), value));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_are_read_as_they_are_written() {
        for text in [
            "0010,1010",
            "(0010,1010)",
            " 0010 1010 ",
            "00101010",
            "PatientAge",
        ] {
            let key = OwnKey::read(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(key.tag(), tags::PATIENT_AGE);
            assert_eq!(
                (key.to_string(), key.name()),
                ("0010,1010".into(), "PatientAge".into())
            );
        }
        for text in [
            "",
            "0010",
            "patient",
            "0009,0010",
            "0011,1010",
            // The level, the letters, a sequence, pixels and a binary number.
            "0008,0052",
            "SpecificCharacterSet",
            "0008,1140",
            "7FE0,0010",
            "0028,0010",
            "0010\u{e9}101",
            "\u{e9}\u{e9}\u{e9}\u{e9}",
        ] {
            assert_eq!(OwnKey::read(text), None, "{text}");
        }
    }
}
