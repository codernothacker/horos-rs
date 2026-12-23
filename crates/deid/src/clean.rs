//! Applies the profile to a data set.
//!
//! Attributes in Table E.1-1 follow the table. Everything else is kept only
//! when its value can be checked: numbers, code strings with legal characters,
//! codes of public coding schemes, and binary attributes that are known to
//! hold samples. Other text is replaced.

use std::borrow::Cow;

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry, VirtualVr};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::{StandardDataDictionary, tags};

use crate::data::{self, Element, PIXEL_DATA, Value, dictionary_vr, find, is_text, trim};
use crate::dates;
use crate::error::Result;
use crate::mapping::{Mapping, Patient};
use crate::profile::{Dates, Profile, is_age, is_code, is_number};
use crate::table::{Base, Opt, TABLE};

const DUMMY: &str = "REMOVED";
const DUMMY_SCHEME: &str = "99DEID";

/// Not in the table, but they hold or describe removed data, or are set anew
/// for the copy.
const ALWAYS_REMOVED: &[Tag] = &[
    Tag(0x0008, 0x0001), // Length to End
    tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
    tags::PATIENT_IDENTITY_REMOVED,
    tags::DEIDENTIFICATION_METHOD,
    tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE,
    tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED,
    tags::PIXEL_DATA_PROVIDER_URL,
    tags::ENCRYPTED_ATTRIBUTES_SEQUENCE,
    tags::MAC_PARAMETERS_SEQUENCE,
];

/// Coding schemes that anyone can look up, so the codes name no person or
/// place.
const PUBLIC_SCHEMES: &[&[u8]] = &[
    b"DCM",
    b"SRT",
    b"SNM3",
    b"SNM",
    b"99SDM",
    b"SCT",
    b"UCUM",
    b"LN",
    b"RADLEX",
    b"FMA",
    b"UMLS",
    b"NCIt",
    b"MDC",
    b"I9C",
    b"I10",
    b"I10P",
    b"ICDO3",
    b"BI",
    b"NEU",
    b"ITIS_TSN",
];

/// Values of text attributes that software depends on: units of the rescaled
/// values, nuclei and document types.
const SAFE_TEXT: &[&[u8]] = &[
    b"HU",
    b"US",
    b"OD",
    b"HU_MOD",
    b"MGML",
    b"PCT",
    b"Z_EFF",
    b"ED",
    b"EDW",
    b"1H",
    b"3HE",
    b"7LI",
    b"13C",
    b"19F",
    b"23NA",
    b"31P",
    b"129XE",
    b"application/pdf",
    b"application/zip",
    b"text/xml",
    b"model/stl",
    b"model/obj",
    b"model/mtl",
];

/// Equipment text outside the table, kept by Retain Device Identity.
const DEVICE_TEXT: &[Tag] = &[
    tags::MANUFACTURER,
    tags::MANUFACTURER_MODEL_NAME,
    tags::SOFTWARE_VERSIONS,
    tags::DEVICE_ID,
    tags::GRID_ID,
    tags::SECONDARY_CAPTURE_DEVICE_MANUFACTURER,
    tags::SECONDARY_CAPTURE_DEVICE_MANUFACTURER_MODEL_NAME,
    tags::SECONDARY_CAPTURE_DEVICE_SOFTWARE_VERSIONS,
    tags::SEQUENCE_NAME,
    tags::PULSE_SEQUENCE_NAME,
    tags::RECEIVE_COIL_NAME,
    tags::TRANSMIT_COIL_NAME,
    tags::RECEIVE_COIL_MANUFACTURER_NAME,
    tags::TRANSMIT_COIL_MANUFACTURER_NAME,
    tags::FILTER_TYPE,
    tags::TYPE_OF_FILTERS,
    tags::COLLIMATOR_GRID_NAME,
    tags::PLATE_TYPE,
    tags::PHOSPHOR_TYPE,
    tags::CONVOLUTION_KERNEL,
    tags::IMAGE_FILTER,
    tags::DETECTOR_MANUFACTURER_NAME,
    tags::DETECTOR_MANUFACTURER_MODEL_NAME,
    tags::APPLICATION_NAME,
    tags::APPLICATION_VERSION,
    tags::APPLICATION_MANUFACTURER,
    tags::ATTENUATION_CORRECTION_METHOD,
    tags::RECONSTRUCTION_METHOD,
    tags::SCATTER_CORRECTION_METHOD,
];

/// One page without content.
const BLANK_PDF: &[u8] = b"%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>endobj
trailer<</Root 1 0 R/Size 4>>
%%EOF
";

/// What to do with an attribute, after the options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Remove,
    Empty,
    /// Replace by a dummy value; an empty value may stay empty.
    Dummy,
    /// As `Dummy`, but there must be a value.
    Required,
    /// Empty for sequences, dummy for others.
    Shortest,
    Uid,
    /// Keep a checked value, or clean what is inside a sequence.
    Keep,
    Shift,
    /// Not in the table.
    Unlisted,
}

/// Without knowing the object definition, the form that is valid for every
/// attribute type is taken: Z of X/Z, and D of X/D, Z/D and X/Z/D.
fn action(tag: Tag, profile: &Profile) -> Action {
    let Ok(i) = TABLE.binary_search_by_key(&tag, |r| r.tag) else {
        return Action::Unlisted;
    };
    let row = &TABLE[i];
    // C for device and patient attributes means free text: removed.
    let kept = row.uid && profile.retain_uids
        || row.device == Opt::Keep && profile.retain_device_identity
        || row.patient == Opt::Keep && profile.retain_patient_characteristics;
    match profile.dates {
        Dates::Keep if row.date => return Action::Keep,
        Dates::Shift if row.date => return Action::Shift,
        _ if kept => return Action::Keep,
        _ => {}
    }
    base_action(row.base)
}

fn base_action(base: Base) -> Action {
    match base {
        Base::X => Action::Remove,
        Base::Z | Base::Xz => Action::Empty,
        Base::D => Action::Required,
        Base::Zd | Base::Xd => Action::Dummy,
        Base::Xzd => Action::Shortest,
        Base::U => Action::Uid,
        // References stay, with new UIDs inside.
        Base::Xzu => Action::Keep,
    }
}

/// The value may be read as the dictionary says.
fn compatible(known: VirtualVr, found: VR) -> bool {
    match known {
        VirtualVr::Exact(VR::OB | VR::OW) | VirtualVr::Ox | VirtualVr::Px => {
            matches!(found, VR::OB | VR::OW)
        }
        VirtualVr::Xs | VirtualVr::Lt => matches!(found, VR::US | VR::SS | VR::OW),
        VirtualVr::Exact(vr) => vr == found || is_text(vr) && is_text(found),
        _ => false,
    }
}

/// Bytes of one value, 0 for text and sequences.
fn unit(vr: VR) -> usize {
    match vr {
        VR::US | VR::SS => 2,
        VR::UL | VR::SL | VR::FL | VR::AT | VR::OF | VR::OL => 4,
        VR::FD | VR::OD | VR::OV | VR::SV | VR::UV => 8,
        _ => 0,
    }
}

/// OB and OW attributes that hold samples or tables of numbers.
fn holds_samples(tag: Tag) -> bool {
    matches!(
        tag,
        Tag(0x0028, 0x1201..=0x1224 | 0x1408 | 0x2000 | 0x3006)
            | Tag(0x5400, 0x0110 | 0x0112 | 0x100A | 0x1010)
            | Tag(0x0066, 0x0023..=0x0029)
            | Tag(0x0070, 0x1808)
            | Tag(0x6000..=0x60FF, 0x3000)
    )
}

/// UIDs that name a definition, not an instance.
fn names_definition(tag: Tag) -> bool {
    let entry = StandardDataDictionary.by_tag(tag);
    entry.is_some_and(|e| {
        let alias = e.alias();
        alias.contains("SOPClass")
            || alias.contains("TransferSyntaxUID")
            || matches!(
                alias,
                "CodingSchemeUID" | "ContextUID" | "MappingResourceUID"
            )
    })
}

/// Names and numbers that identify the patient or staff, in lower case.
fn identity(set: &[Element], out: &mut Vec<Vec<u8>>) {
    for e in set {
        if let Value::Items(items) = &e.value {
            items.iter().for_each(|i| identity(i, out));
            continue;
        }
        let known = dictionary_vr(e.tag).map(VirtualVr::relaxed);
        let whole = matches!(
            e.tag,
            tags::PATIENT_ID
                | Tag(0x0010, 0x1000) // Other Patient IDs
                | tags::ACCESSION_NUMBER
                | tags::ADMISSION_ID
                | tags::INSTITUTION_NAME
        );
        let separator = |b: &u8| match whole {
            true => *b == b'\\',
            false => matches!(b, b'\\' | b'^' | b'=' | b' ' | b',' | b'.'),
        };
        if whole || known == Some(VR::PN) {
            out.extend(
                e.bytes()
                    .split(separator)
                    .map(|p| trim(p).to_ascii_lowercase())
                    .filter(|p| p.len() >= 3),
            );
        }
    }
}

enum Check {
    Good,
    /// Good after some of its values were replaced.
    Changed(String),
    Bad,
}

pub(crate) struct Cleaner<'s> {
    profile: &'s Profile,
    mapping: &'s mut Mapping,
    patient: Patient,
    identity: Vec<Vec<u8>>,
    /// The copy is in UTF-8, so text in other encodings cannot stay.
    unicode: bool,
}

impl<'s> Cleaner<'s> {
    pub fn new(profile: &'s Profile, mapping: &'s mut Mapping, set: &[Element]) -> Result<Self> {
        let patient = mapping.patient(patient_key(set))?;
        let mut names = Vec::new();
        identity(set, &mut names);
        names.sort();
        names.dedup();
        Ok(Self {
            profile,
            mapping,
            patient,
            identity: names,
            unicode: profile.replacements().any(|(_, v)| !v.is_ascii()),
        })
    }

    /// The main data set.
    pub fn main<'a>(&mut self, set: Vec<Element<'a>>) -> Result<Vec<Element<'a>>> {
        let mut out = Vec::with_capacity(set.len() + 8);
        for e in set {
            let pixels = matches!(e.tag, PIXEL_DATA | Tag(0x7FE0, 0x0001 | 0x0002));
            if pixels && !matches!(e.value, Value::Items(_)) {
                let vr = match e.vr {
                    VR::OB | VR::OV => e.vr,
                    _ => VR::OW,
                };
                out.push(Element { vr, ..e });
            } else {
                out.extend(self.element(e)?);
            }
        }
        for (tag, value) in self.profile.replacements() {
            if let Some(vr) = dictionary_vr(tag) {
                put(&mut out, Element::text(tag, vr.relaxed(), value));
            }
        }
        if self.unicode {
            let tag = tags::SPECIFIC_CHARACTER_SET;
            put(&mut out, Element::text(tag, VR::CS, "ISO_IR 192"));
        }
        Ok(out)
    }

    fn item<'a>(&mut self, mut set: Vec<Element<'a>>) -> Result<Vec<Element<'a>>> {
        data::sort(&mut set);
        // The scheme makes the other parts of a code safe to keep.
        let public = find(&set, tags::CODING_SCHEME_DESIGNATOR)
            .is_some_and(|e| PUBLIC_SCHEMES.contains(&trim(e.bytes())));
        let mut out = Vec::with_capacity(set.len());
        for e in set {
            let code = matches!(e.tag, Tag(0x0008, 0x0100 | 0x0102..=0x0104));
            if public && code && e.bytes().len() <= 64 {
                let value = trim(e.bytes());
                let plain = value.iter().all(u8::is_ascii_graphic);
                if self.is_clean(value) && (plain || e.tag == tags::CODE_MEANING) {
                    out.push(e);
                } else {
                    out.push(self.dummy(e)?);
                }
            } else {
                out.extend(self.element(e)?);
            }
        }
        Ok(out)
    }

    fn items<'a>(&mut self, items: Vec<Vec<Element<'a>>>) -> Result<Value<'a>> {
        let items: Result<_> = items.into_iter().map(|i| self.item(i)).collect();
        items.map(Value::Items)
    }

    fn element<'a>(&mut self, mut e: Element<'a>) -> Result<Option<Element<'a>>> {
        let Some(known) = dictionary_vr(e.tag) else {
            return Ok(None); // private or unknown
        };
        let overlay = matches!(e.tag.0, 0x6000..=0x60FF);
        if e.tag.1 == 0
            || matches!(e.tag.0, 0x0000..=0x0007 | 0x5000..=0x50FF)
            || overlay && (!self.profile.keep_overlays || e.tag.1 == 0x4000)
            || ALWAYS_REMOVED.contains(&e.tag)
            || e.tag == PIXEL_DATA
        {
            return Ok(None);
        }
        if e.tag == tags::SPECIFIC_CHARACTER_SET {
            let good = matches!(self.check(&e, VR::CS), Check::Good);
            return Ok((good && !self.unicode).then_some(e));
        }
        let fits = match (&e.value, known) {
            (Value::Items(_), VirtualVr::Exact(VR::SQ)) => true,
            (Value::Bytes(_), VirtualVr::Exact(VR::SQ)) => false,
            (Value::Bytes(_), _) => compatible(known, e.vr),
            _ => false,
        };
        if !fits {
            e.vr = known.relaxed();
        }
        let vr = known.relaxed();
        if e.tag == tags::PATIENT_ID && !e.is_empty() {
            let id = self.mapping.patient(id_key(e.bytes()))?;
            return Ok(Some(Element::text(e.tag, e.vr, id.pseudonym)));
        }
        if e.tag == tags::PATIENT_NAME {
            let name = self.patient.pseudonym.clone();
            return Ok(Some(Element::text(e.tag, e.vr, name)));
        }
        let mut action = action(e.tag, self.profile);
        let sequence = vr == VR::SQ;
        if action == Action::Shift && !matches!(vr, VR::DA | VR::DT | VR::TM) {
            action = Action::Remove; // Timezone Offset From UTC tells the place
        }
        if action == Action::Shortest {
            action = if sequence {
                Action::Empty
            } else {
                Action::Dummy
            };
        }
        match action {
            Action::Remove => Ok(None),
            Action::Empty => {
                e.value = if sequence {
                    Value::Items(Vec::new())
                } else {
                    Value::Bytes(Cow::Borrowed(&[]))
                };
                Ok(Some(e))
            }
            Action::Dummy if e.is_empty() => Ok(fits.then_some(e)),
            Action::Dummy | Action::Required => self.dummy(e).map(Some),
            _ if !fits => Ok(None),
            Action::Uid => self.map_uids(e).map(Some),
            Action::Shift => self.shift(e, vr).map(Some),
            Action::Unlisted if e.tag.0 == 0x0010 => {
                // Everything about the patient that the table does not list.
                match self.profile.retain_patient_characteristics {
                    true => self.unlisted(e, vr),
                    false => Ok(None),
                }
            }
            Action::Unlisted => self.unlisted(e, vr),
            Action::Keep | Action::Shortest => self.keep(e, vr),
        }
    }

    fn unlisted<'a>(&mut self, mut e: Element<'a>, vr: VR) -> Result<Option<Element<'a>>> {
        match vr {
            VR::UI => {
                let bytes = e.bytes();
                let definition = names_definition(e.tag)
                    || bytes
                        .split(|b| *b == b'\\')
                        .all(|u| u.starts_with(b"1.2.840.10008."));
                if definition || self.profile.retain_uids {
                    self.keep(e, vr)
                } else {
                    self.map_uids(e).map(Some)
                }
            }
            VR::DA | VR::DT | VR::TM => match self.profile.dates {
                Dates::Keep => self.keep(e, vr),
                Dates::Shift => self.shift(e, vr).map(Some),
                Dates::Remove if e.is_empty() => Ok(Some(e)),
                Dates::Remove => self.dummy(e).map(Some),
            },
            VR::PN | VR::AE | VR::UR if e.is_empty() => Ok(Some(e)),
            VR::PN | VR::AE | VR::UR => self.dummy(e).map(Some),
            VR::LO | VR::SH | VR::ST | VR::LT | VR::UT | VR::UC => {
                let text = trim(e.bytes());
                let short_number = text.len() <= 3 && text.iter().all(u8::is_ascii_digit);
                let device = self.profile.retain_device_identity && DEVICE_TEXT.contains(&e.tag);
                if short_number || SAFE_TEXT.contains(&text) {
                    // Written anew, without what may follow the padding.
                    let text = text.to_vec();
                    e.value = Value::Bytes(Cow::Owned(text));
                    return Ok(Some(e));
                }
                if device || !self.profile.clean_descriptors {
                    return self.keep(e, vr);
                }
                self.dummy(e).map(Some)
            }
            _ => self.keep(e, vr),
        }
    }

    /// Keep what passes the check for its VR.
    fn keep<'a>(&mut self, mut e: Element<'a>, vr: VR) -> Result<Option<Element<'a>>> {
        if let Value::Items(items) = e.value {
            e.value = self.items(items)?;
            return Ok(Some(e));
        }
        match self.check(&e, vr) {
            Check::Good => Ok(Some(e)),
            Check::Changed(text) => Ok(Some(Element::text(e.tag, e.vr, text))),
            Check::Bad if vr == VR::UI => self.map_uids(e).map(Some),
            // A wrong number is worse than none.
            Check::Bad if !is_text(vr) || matches!(vr, VR::DS | VR::IS) => Ok(None),
            Check::Bad => self.dummy(e).map(Some),
        }
    }

    fn check(&self, e: &Element, vr: VR) -> Check {
        let bytes = e.bytes();
        let good = |ok| if ok { Check::Good } else { Check::Bad };
        if !is_text(vr) {
            let whole = unit(e.vr) > 0 && bytes.len().is_multiple_of(unit(e.vr));
            let samples = matches!(e.vr, VR::OB | VR::OW) && holds_samples(e.tag);
            // In implicit VR a name can stand where numbers belong.
            return good((whole || samples) && !self.contains_identity(bytes, 5));
        }
        if e.tag == tags::TIMEZONE_OFFSET_FROM_UTC {
            let zone = matches!(trim(bytes), [b'+' | b'-', hhmm @ ..]
                if hhmm.len() == 4 && hhmm.iter().all(u8::is_ascii_digit));
            return good(zone);
        }
        if matches!(
            vr,
            VR::LO | VR::SH | VR::ST | VR::LT | VR::UT | VR::UC | VR::PN | VR::AE | VR::UR
        ) {
            return good(self.is_clean(bytes));
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            return Check::Bad;
        };
        let text = text.trim_end_matches('\0');
        let valid = |v: &str| {
            v.is_empty()
                || match vr {
                    VR::CS => is_code(v) && !self.names_someone(e.tag, v),
                    VR::DS => is_number(v, false),
                    VR::IS => is_number(v, true),
                    VR::AS => is_age(v),
                    VR::DA => dates::is_date(v),
                    VR::TM => dates::is_time(v),
                    VR::DT => dates::is_date_time(v),
                    _ => v.len() <= 64 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'),
                }
        };
        let values: Vec<&str> = text.split('\\').map(|v| v.trim_matches(' ')).collect();
        if values.iter().all(|v| valid(v)) {
            return Check::Good;
        }
        if vr != VR::CS {
            return Check::Bad;
        }
        let values: Vec<&str> = values
            .into_iter()
            .map(|v| if valid(v) { v } else { DUMMY })
            .collect();
        Check::Changed(values.join("\\"))
    }

    /// Free text that may stay: it repeats nothing that identifies somebody.
    fn is_clean(&self, text: &[u8]) -> bool {
        let foreign = |b: &u8| !b.is_ascii() || *b == 0x1B;
        !(self.unicode && text.iter().any(foreign)) && !self.contains_identity(text, 3)
    }

    fn contains_identity(&self, text: &[u8], shortest: usize) -> bool {
        let text = text.to_ascii_lowercase();
        self.identity
            .iter()
            .filter(|n| n.len() >= shortest)
            .any(|n| text.windows(n.len()).any(|w| w == n.as_slice()))
    }

    /// Code strings are rarely misused, and phantoms have names like
    /// "HEAD^MR", so attributes that describe the pixels are left alone.
    fn names_someone(&self, tag: Tag, code: &str) -> bool {
        tag.0 != 0x0028 && tag != tags::MODALITY && self.contains_identity(code.as_bytes(), 4)
    }

    fn map_uids<'a>(&mut self, e: Element<'a>) -> Result<Element<'a>> {
        let mut new = Vec::new();
        for uid in e.bytes().split(|b| *b == b'\\') {
            new.push(match trim(uid) {
                [] => String::new(),
                known if is_standard_uid(known) => String::from_utf8_lossy(known).into_owned(),
                other => self.mapping.uid(other)?,
            });
        }
        Ok(Element::text(e.tag, e.vr, new.join("\\")))
    }

    fn shift<'a>(&mut self, e: Element<'a>, vr: VR) -> Result<Element<'a>> {
        if vr == VR::TM {
            // Whole days are shifted, so the time of day stays.
            return match self.check(&e, vr) {
                Check::Good => Ok(e),
                _ => self.dummy(e),
            };
        }
        let days = self.patient.shift_days;
        let shifted = std::str::from_utf8(e.bytes()).ok().and_then(|text| {
            let values =
                text.trim_end_matches('\0')
                    .split('\\')
                    .map(|v| match (v.trim_matches(' '), vr) {
                        ("", _) => Some(String::new()),
                        (v, VR::DA) => dates::shift_date(v, days),
                        (v, _) => dates::shift_date_time(v, days),
                    });
            Some(values.collect::<Option<Vec<_>>>()?.join("\\"))
        });
        match shifted {
            Some(text) => Ok(Element::text(e.tag, e.vr, text)),
            None => self.dummy(e),
        }
    }

    /// Replace the value by one that says nothing.
    fn dummy<'a>(&mut self, mut e: Element<'a>) -> Result<Element<'a>> {
        if e.vr == VR::SQ {
            // The first item stays as a frame, so that required attributes
            // inside are present.
            let first = match e.value {
                Value::Items(items) => items.into_iter().next(),
                _ => None,
            };
            let mut blank = Vec::new();
            for inner in self.item(first.unwrap_or_default())? {
                blank.push(match inner.vr {
                    VR::CS | VR::UI | VR::AT | VR::US | VR::SS | VR::UL | VR::SL => inner,
                    VR::SQ if inner.is_empty() => inner,
                    _ => self.dummy(inner)?,
                });
            }
            e.value = Value::Items(vec![blank]);
            return Ok(e);
        }
        let text = match e.vr {
            VR::UI => {
                if e.is_empty() {
                    e.value = Value::Bytes(Cow::Owned(crate::mapping::new_uid()?.into_bytes()));
                    return Ok(e);
                }
                return self.map_uids(e);
            }
            VR::DA => "19000101",
            VR::TM => "000000",
            VR::DT => "19000101000000",
            VR::AS => "000Y",
            VR::DS | VR::IS => "0",
            VR::UR => "about:blank",
            VR::SH if e.tag == tags::CODING_SCHEME_DESIGNATOR => DUMMY_SCHEME,
            vr if is_text(vr) => DUMMY,
            vr => {
                let len = match unit(vr) {
                    0 => 2,
                    n => (e.bytes().len() / n * n).max(n),
                };
                e.value = Value::Bytes(Cow::Owned(vec![0; len]));
                return Ok(e);
            }
        };
        Ok(Element::text(e.tag, e.vr, text))
    }
}

fn is_standard_uid(uid: &[u8]) -> bool {
    uid.strip_prefix(b"1.2.840.10008.").is_some_and(|rest| {
        uid.len() <= 64 && rest.iter().all(|b| b.is_ascii_digit() || *b == b'.')
    })
}

/// Insert or replace.
pub(crate) fn put<'a>(set: &mut Vec<Element<'a>>, e: Element<'a>) {
    set.retain(|old| old.tag != e.tag);
    set.push(e);
}

fn id_key(id: &[u8]) -> Vec<u8> {
    [b"id:", trim(id)].concat()
}

/// What tells patients apart: the ID; without one the name and birth date;
/// without those the study.
fn patient_key(set: &[Element]) -> Vec<u8> {
    let get = |tag| find(set, tag).map_or(&[][..], |e| trim(e.bytes()));
    let id = get(tags::PATIENT_ID);
    let (name, birth) = (get(tags::PATIENT_NAME), get(tags::PATIENT_BIRTH_DATE));
    if !id.is_empty() {
        id_key(id)
    } else if !name.is_empty() {
        [b"name:", name, b"\0", birth].concat()
    } else {
        [b"study:", get(tags::STUDY_INSTANCE_UID)].concat()
    }
}

/// Swap the value of Encapsulated Document for a blank one of its type.
pub(crate) fn blank_document(set: &mut [Element]) {
    let mime = find(set, tags::MIME_TYPE_OF_ENCAPSULATED_DOCUMENT);
    let pdf = mime.is_some_and(|e| trim(e.bytes()) == b"application/pdf");
    let blank: &'static [u8] = if pdf { BLANK_PDF } else { b"\0\0" };
    for e in set {
        if e.tag == tags::ENCAPSULATED_DOCUMENT {
            e.value = Value::Bytes(Cow::Borrowed(blank));
        }
    }
}

#[cfg(test)]
#[path = "clean_tests.rs"]
mod tests;
