//! What identifies the patient and staff in a source, and the search for it in the
//! finished copy.

use dicom_core::{Tag, VR};
use dicom_dictionary_std::tags;

use crate::clean::{BLANK_PDF, DUMMY, DUMMY_SCHEME, SAFE_TEXT};
use crate::counts::COUNTS;
use crate::data::{
    self, Element, PIXEL_DATA, Reader, Syntax, Value, dictionary_vr, is_text, trim, unit,
};
use crate::dates;
use crate::error::{Error, Result};
use crate::mapping::Mapping;
use crate::profile::{Profile, is_age, is_code, is_number};

/// Looked for inside of other values, where they get when a length is damaged.
const SWALLOWED: &[Tag] = &[
    tags::PATIENT_NAME,
    tags::PATIENT_ID,
    tags::PATIENT_BIRTH_DATE,
    Tag(0x0010, 0x1000), // Other Patient IDs
    tags::OTHER_PATIENT_NAMES,
    tags::PATIENT_BIRTH_NAME,
    tags::PATIENT_MOTHER_BIRTH_NAME,
    tags::ACCESSION_NUMBER,
    tags::INSTITUTION_NAME,
    tags::REFERRING_PHYSICIAN_NAME,
    tags::PERFORMING_PHYSICIAN_NAME,
    tags::OPERATORS_NAME,
    tags::ADMISSION_ID,
];

/// Names, numbers and birth dates, in lower case and of three bytes or more. Shorter
/// ones are in every text by chance.
#[derive(Default)]
pub(crate) struct Known(Vec<Vec<u8>>);

impl Known {
    /// Also from values of other elements, private ones too, that have swallowed one.
    pub fn of(set: &[Element]) -> Self {
        let mut out = Self::default();
        out.collect(set);
        out.0.sort();
        out.0.dedup();
        out
    }

    pub fn merge(&mut self, other: Self) {
        self.0.extend(other.0);
        self.0.sort();
        self.0.dedup();
    }

    fn collect(&mut self, set: &[Element]) {
        for e in set {
            match &e.value {
                Value::Items(items) => items.iter().for_each(|i| self.collect(i)),
                Value::Bytes(bytes) if e.tag != PIXEL_DATA => {
                    self.add(e.tag, bytes);
                    for (tag, bytes) in swallowed(bytes) {
                        self.add(tag, bytes);
                    }
                }
                _ => {}
            }
        }
    }

    fn add(&mut self, tag: Tag, value: &[u8]) {
        if tag == tags::PATIENT_BIRTH_DATE {
            return self.add_date(trim(value));
        }
        let whole = is_whole(tag);
        if !whole && dictionary_vr(tag).map(|v| v.relaxed()) != Some(VR::PN) {
            return;
        }
        // Control characters are not allowed in either. One begins a change of the
        // character set.
        let separator = |b: &u8| match b {
            b'\\' => true,
            b'^' | b'=' | b' ' | b',' | b'.' => !whole,
            _ => is_control(*b),
        };
        let parts = value.split(separator).map(trim);
        let parts = parts.filter(|p| p.len() >= 3);
        self.0.extend(parts.map(<[u8]>::to_ascii_lowercase));
    }

    /// As it is, and in the forms that people write.
    fn add_date(&mut self, date: &[u8]) {
        if let Some(date) = date.get(..8).filter(|d| d.iter().all(u8::is_ascii_digit)) {
            let ((y, m), d) = (date[..6].split_at(4), &date[6..]);
            self.0.push(date.to_vec());
            for (parts, between) in [
                ([y, m, d], b"-"),
                ([y, m, d], b"."),
                ([y, m, d], b"/"),
                ([d, m, y], b"."),
                ([d, m, y], b"/"),
                ([d, m, y], b"-"),
                ([m, d, y], b"/"),
            ] {
                self.0.push(parts.join(&between[..]));
            }
        }
    }

    pub fn is_in(&self, text: &[u8], shortest: usize) -> bool {
        let text = text.to_ascii_lowercase();
        let known = self.0.iter().filter(|n| n.len() >= shortest);
        known
            .into_iter()
            .any(|n| text.windows(n.len()).any(|w| w == n.as_slice()))
    }
}

/// Numbers and the institution, which count only in one piece. Other names are looked for by
/// their parts.
pub(crate) fn is_whole(tag: Tag) -> bool {
    matches!(
        tag,
        tags::PATIENT_ID
            | Tag(0x0010, 0x1000)
            | tags::ACCESSION_NUMBER
            | tags::ADMISSION_ID
            | tags::INSTITUTION_NAME
    )
}

/// Not allowed in any text on one line. Escape changes the character set.
fn is_control(b: u8) -> bool {
    b < 0x20 && b != 0x1B || b == 0x7F
}

/// Elements that identify somebody and stand, with their header, inside of a value. Read
/// in every encoding, as nobody knows how they came there. A value that is cut off counts
/// as far as it goes.
pub(crate) fn swallowed(bytes: &[u8]) -> impl Iterator<Item = (Tag, &[u8])> {
    bytes.windows(8).enumerate().filter_map(|(at, head)| {
        // Quick, as most positions fail here.
        if !matches!(head[0], 0x00 | 0x08 | 0x10 | 0x38) {
            return None;
        }
        let head: &[u8; 8] = head.try_into().ok()?;
        let [a, b, c, d, v, r, x, y] = *head;
        [false, true].into_iter().find_map(|big| {
            let two = |b| match big {
                true => u16::from_be_bytes(b),
                false => u16::from_le_bytes(b),
            };
            let tag = Tag(two([a, b]), two([c, d]));
            if !SWALLOWED.contains(&tag) {
                return None;
            }
            let explicit = VR::from_binary([v, r]).is_some_and(is_text);
            let len = match (explicit, big) {
                (true, _) => usize::from(two([x, y])),
                (false, true) => u32::from_be_bytes([v, r, x, y]) as usize,
                (false, false) => u32::from_le_bytes([v, r, x, y]) as usize,
            };
            let rest = &bytes[at + 8..];
            let value = &rest[..len.min(rest.len())];
            // Without a VR, numbers can look like a header.
            let text = !value.is_empty()
                && (explicit || len <= 1024 && !trim(value).iter().take(3).any(|b| is_control(*b)));
            text.then_some((tag, value))
        })
    })
}

/// Whether a value of numbers has no more of them than the attribute may have.
pub(crate) fn fits_count(tag: Tag, values: usize) -> bool {
    most_values(tag).is_none_or(|most| values <= most)
}

pub(crate) fn most_values(tag: Tag) -> Option<usize> {
    let group = if matches!(tag.0, 0x6000..=0x60FF) {
        0x6000
    } else {
        tag.0
    };
    let tag = u32::from(group) << 16 | u32::from(tag.1);
    let row = COUNTS.iter().find(|r| r.1.binary_search(&tag).is_ok());
    row.map(|r| r.0)
}

/// Whether text has the length and the characters that its VR allows. Characters of more
/// than one byte are not counted exactly, as that needs the character set.
pub(crate) fn fits_text(bytes: &[u8], vr: VR) -> bool {
    let bytes = trim(bytes);
    let lines = matches!(vr, VR::ST | VR::LT | VR::UT);
    let good = |b: &u8| !is_control(*b) || lines && matches!(b, b'\t' | b'\n' | 0x0C | b'\r');
    let limit = match vr {
        VR::AE | VR::CS | VR::SH => 16,
        VR::LO => 64,
        VR::PN => 64 * 3 + 2,
        VR::ST => 1024,
        VR::LT => 10_240,
        _ => usize::MAX,
    };
    let short = |value: &[u8]| {
        let bytes = if value.is_ascii() { 1 } else { 4 };
        value.len() <= limit.saturating_mul(bytes)
    };
    let separate = |b: &u8| !lines && *b == b'\\';
    bytes.iter().all(good) && bytes.split(separate).map(trim).all(short)
}

/// Attributes that say that and how the copy was de-identified.
pub(crate) fn says_method(tag: Tag) -> bool {
    matches!(
        tag,
        tags::PATIENT_IDENTITY_REMOVED
            | tags::DEIDENTIFICATION_METHOD
            | tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE
            | tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED
    )
}

/// The last look at a copy, at the bytes that will be written. The cleaning has removed
/// everything known, so this finds only its faults.
///
/// Not looked at: pixel data, UIDs, and numbers and dates in the form of their VR. A
/// number of a patient can be in them by chance, and whether they may stay is for the
/// profile to say. Nor are values that are `fixed`: words of the program that made them.
pub(crate) fn verify(
    set: &[Element],
    syntax: Syntax,
    known: &Known,
    mapping: &Mapping,
    profile: &Profile,
    fixed: &dyn Fn(Tag, &[u8]) -> bool,
) -> Result<()> {
    // Set by this software, so names in it are there by chance.
    let own = |e: &Element| {
        let value = trim(e.bytes());
        says_method(e.tag)
            || !value.is_empty()
                && profile
                    .replacements()
                    .any(|(t, v)| (t, trim(v.as_bytes())) == (e.tag, value))
    };
    let pixels = |e: &Element| matches!(e.tag, Tag(0x7FE0, 0x0008..=0x0010));
    let rest: Vec<_> = set.iter().filter(|e| !pixels(e)).cloned().collect();
    let mut bytes = Vec::new();
    data::write_set(&mut bytes, &rest, syntax).map_err(Error::io("write the copy"))?;
    let rest = Reader::new(&bytes, 0)?.data_set(syntax)?;
    rest.iter()
        .filter(|e| !own(e))
        .try_for_each(|e| verify_element(e, known, mapping, fixed))
}

fn verify_element(
    e: &Element,
    known: &Known,
    mapping: &Mapping,
    fixed: &dyn Fn(Tag, &[u8]) -> bool,
) -> Result<()> {
    if let Value::Items(items) = &e.value {
        let mut inner = items.iter().flatten();
        return inner.try_for_each(|e| verify_element(e, known, mapping, fixed));
    }
    let patient = matches!(e.tag, tags::PATIENT_NAME | tags::PATIENT_ID);
    if !patient && fixed(e.tag, trim(e.bytes())) {
        return Ok(());
    }
    let vr = dictionary_vr(e.tag).map_or(e.vr, |v| v.relaxed());
    let bytes = e.bytes();
    let clean = if !is_text(vr) {
        let count = unit(e.vr) == 0 || fits_count(e.tag, bytes.len() / unit(e.vr));
        count && swallowed(bytes).next().is_none() && !known.is_in(bytes, 5)
    } else if patient {
        let value = trim(bytes);
        value.is_empty() || value == DUMMY.as_bytes() || mapping.is_pseudonym(value)
    } else {
        let mut values = bytes.split(|b| *b == b'\\').map(trim);
        let short = if vr == VR::CS { 4 } else { 3 };
        // The whole value too, because text on several lines is not divided.
        values.all(|v| is_harmless(e.tag, vr, v) || !known.is_in(v, short)) && fits_text(bytes, vr)
            || bytes == BLANK_PDF
    };
    match clean {
        true => Ok(()),
        false => Err(Error::IdentityLeft { tag: e.tag }),
    }
}

/// A value that this software puts in, or one that only holds a number.
pub(crate) fn is_harmless(tag: Tag, vr: VR, value: &[u8]) -> bool {
    let own = [DUMMY.as_bytes(), DUMMY_SCHEME.as_bytes(), b"about:blank"];
    if own.contains(&value) || SAFE_TEXT.contains(&value) {
        return true;
    }
    let Ok(text) = std::str::from_utf8(value) else {
        return false;
    };
    match vr {
        VR::UI => text.len() <= 64 && text.bytes().all(|b| b.is_ascii_digit() || b == b'.'),
        VR::DS | VR::IS => is_number(text, vr == VR::IS),
        VR::AS => is_age(text),
        VR::DA => dates::is_date(text),
        VR::TM => dates::is_time(text),
        VR::DT => dates::is_date_time(text),
        VR::CS => {
            let pixels = tag.0 == 0x0028 || tag == tags::MODALITY;
            (pixels || tag == tags::SPECIFIC_CHARACTER_SET) && is_code(text)
        }
        _ => text.len() <= 3 && text.bytes().all(|b| b.is_ascii_digit()),
    }
}

#[cfg(test)]
#[path = "known_tests.rs"]
mod tests;
