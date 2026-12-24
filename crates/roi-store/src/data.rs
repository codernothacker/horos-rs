//! Building data sets, looking into them, and the one place where files are read.

use std::io::Cursor;
use std::sync::Arc;

use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::bounded::{Encoding, ITEM_END, Reader, SEQUENCE_END, UNDEFINED};

use crate::Code;

pub(crate) type Obj = InMemDicomObject;

pub(crate) const COMPREHENSIVE_SR: &str = "1.2.840.10008.5.1.4.1.1.88.33";
pub(crate) const SEGMENTATION: &str = "1.2.840.10008.5.1.4.1.1.66.4";

/// ROIs in one file. `save` keeps to it, and it bounds what a file can make of a few
/// bytes, such as a list of frames that is named again and again.
pub(crate) const MAX_ROIS: usize = 100_000;
/// UIDs have 64 characters. Some programs do not keep to that.
const MAX_UID: usize = 128;

/// Everything that is read as DICOM goes through here. `DicomFile` reads with
/// `viewer_dicom_core::bounded`, which checks lengths, nesting and the number of elements
/// before anything is allocated or recursed into. Pixel data stays encoded.
pub(crate) fn parse(bytes: &Arc<[u8]>) -> viewer_dicom_core::Result<DicomFile> {
    DicomFile::from_bytes(Arc::clone(bytes))
}

/// The bytes of a top-level element of a file with Implicit VR, for one that `parse` takes
/// for text. `None` also for other files. Nested data is passed over in the same loop.
pub(crate) fn implicit_bytes(file: &Arc<[u8]>, wanted: Tag) -> Option<Vec<u8>> {
    let start = match file.get(128..132) {
        Some(b"DICM") => 132,
        _ if file.starts_with(b"DICM") => 4,
        _ => 0,
    };
    let end = file.len() as u64;
    let mut reader = Reader::new(Cursor::new(Arc::clone(file)), start..end).ok()?;
    // The meta group is always explicit.
    while file.get(reader.position() as usize..)?.starts_with(&[2, 0]) {
        let header = reader.header(Encoding::ExplicitLe, end).ok()?;
        reader.skip(header.len.into(), end).ok()?;
    }
    let mut depth = 0u32;
    while reader.left(end) > 0 {
        let header = reader.header(Encoding::ImplicitLe, end).ok()?;
        match header.tag {
            ITEM_END | SEQUENCE_END => depth = depth.saturating_sub(1),
            _ if header.len == UNDEFINED => {
                depth += 1;
                // An item and its sequence.
                reader.check_depth(depth / 2).ok()?;
            }
            tag if tag == wanted && depth == 0 => {
                return reader.value(header.len.into(), end).ok();
            }
            _ => reader.skip(header.len.into(), end).ok()?,
        }
    }
    None
}

// ------------------------------------------------------------- write

pub(crate) fn put(obj: &mut Obj, tag: Tag, vr: VR, value: impl Into<PrimitiveValue>) {
    obj.put(DataElement::new(tag, vr, value.into()));
}

pub(crate) fn put_empty(obj: &mut Obj, tag: Tag, vr: VR) {
    put(obj, tag, vr, PrimitiveValue::Empty);
}

pub(crate) fn put_items(obj: &mut Obj, tag: Tag, items: Vec<Obj>) {
    obj.put(DataElement::new(tag, VR::SQ, DataSetSequence::from(items)));
}

pub(crate) fn put_code(obj: &mut Obj, tag: Tag, code: &Code) {
    let mut item = Obj::new_empty();
    put(&mut item, tags::CODE_VALUE, VR::SH, code.value.as_ref());
    let scheme = tags::CODING_SCHEME_DESIGNATOR;
    put(&mut item, scheme, VR::SH, code.scheme.as_ref());
    put(&mut item, tags::CODE_MEANING, VR::LO, code.meaning.as_ref());
    put_items(obj, tag, vec![item]);
}

/// A number as a decimal string of at most 16 characters.
pub(crate) fn decimal(v: f64) -> String {
    let plain = v.to_string();
    if plain.len() <= 16 {
        return plain;
    }
    let mut best = String::new();
    let mut error = f64::INFINITY;
    for digits in (0..=15).rev() {
        for s in [format!("{v:.digits$}"), format!("{v:.digits$e}")] {
            let e = (s.parse().unwrap_or(f64::NAN) - v).abs();
            if s.len() <= 16 && e < error {
                (best, error) = (s, e);
            }
        }
    }
    best
}

/// `None` if the system gives no random numbers.
pub(crate) fn new_uid() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    // Marked as a random UUID, as PS3.5 B.2 asks.
    bytes[6] = bytes[6] & 0x0F | 0x40;
    bytes[8] = bytes[8] & 0x3F | 0x80;
    Some(format!("2.25.{}", u128::from_be_bytes(bytes)))
}

pub(crate) fn is_uid(uid: &str) -> bool {
    (1..=64).contains(&uid.len())
        && uid
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Text that every program can show: control characters other than line breaks and
/// tabs become spaces. White space at the ends means nothing in DICOM.
pub(crate) fn clean(text: &str) -> String {
    let allowed = |c: char| !c.is_control() || matches!(c, '\n' | '\r' | '\t');
    let text: String = text
        .chars()
        .map(|c| if allowed(c) { c } else { ' ' })
        .collect();
    text.trim().to_owned()
}

/// For attributes with one short line: no line breaks, no backslash, at most `max`
/// characters.
pub(crate) fn short(text: &str, max: usize) -> String {
    let line: String = clean(text)
        .chars()
        .map(|c| if c.is_control() || c == '\\' { ' ' } else { c })
        .take(max)
        .collect();
    line.trim().to_owned()
}

// -------------------------------------------------------------- read

/// Text without padding, `None` if absent or empty.
pub(crate) fn text(obj: &Obj, tag: Tag) -> Option<String> {
    let value = obj.get(tag)?.to_str().ok()?;
    let value = value.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!value.is_empty()).then(|| value.to_owned())
}

/// A UID that is kept for each ROI, so its length matters.
pub(crate) fn uid(obj: &Obj, tag: Tag) -> Option<String> {
    text(obj, tag).filter(|uid| uid.len() <= MAX_UID)
}

pub(crate) fn number(obj: &Obj, tag: Tag) -> Option<f64> {
    let value = obj.get(tag)?.to_float64().ok()?;
    value.is_finite().then_some(value)
}

pub(crate) fn integer(obj: &Obj, tag: Tag) -> Option<u32> {
    obj.get(tag)?.to_int().ok()
}

pub(crate) fn integers(obj: &Obj, tag: Tag) -> Vec<u32> {
    let Some(element) = obj.get(tag) else {
        return Vec::new();
    };
    element.to_multi_int().unwrap_or_default()
}

pub(crate) fn items(obj: &Obj, tag: Tag) -> &[Obj] {
    obj.get(tag).and_then(|e| e.items()).unwrap_or(&[])
}

pub(crate) fn code(obj: &Obj, tag: Tag) -> Option<Code> {
    let item = items(obj, tag).first()?;
    let value = text(item, tags::CODE_VALUE)
        .or_else(|| text(item, tags::LONG_CODE_VALUE))
        .or_else(|| text(item, tags::URN_CODE_VALUE))?;
    let scheme = text(item, tags::CODING_SCHEME_DESIGNATOR).unwrap_or_default();
    let meaning = text(item, tags::CODE_MEANING).unwrap_or_default();
    Some(modern(Code {
        value: value.into(),
        scheme: scheme.into(),
        meaning: meaning.into(),
    }))
}

/// Older files have the SNOMED-RT codes of the few concepts that matter here.
fn modern(code: Code) -> Code {
    use crate::codes::{COBB_ANGLE, LENGTH, MAXIMUM, MEAN, MEDIAN, MINIMUM, SD};
    if !matches!(code.scheme.as_ref(), "SRT" | "SNM3" | "99SDM") {
        return code;
    }
    match code.value.as_ref() {
        "G-D7FE" => LENGTH,
        "F-00E5C" => COBB_ANGLE,
        "R-00317" => MEAN,
        "R-10047" => SD,
        "R-404FB" => MINIMUM,
        "G-A437" => MAXIMUM,
        "R-00319" => MEDIAN,
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_fit_and_are_close() {
        for v in [
            0.0,
            -1.0,
            0.1 + 0.2,
            -1_234.567_890_123,
            1e-9 / 3.0,
            -1e300 / 7.0,
            f64::MIN_POSITIVE,
            f64::MAX,
        ] {
            let s = decimal(v);
            assert!((1..=16).contains(&s.len()), "{s}");
            let back: f64 = s.parse().unwrap();
            assert!((back / 2.0 - v / 2.0).abs() <= v.abs() * 1e-8, "{v} {s}");
        }
    }

    #[test]
    fn uids() {
        let uid = new_uid().unwrap();
        assert!(is_uid(&uid) && uid != new_uid().unwrap());
        for bad in ["", "1..2", "1.2.", "1.a", " 1.2"] {
            assert!(!is_uid(bad), "{bad:?}");
        }
        assert!(!is_uid(&"1".repeat(65)));
    }

    #[test]
    fn text_is_made_safe() {
        assert_eq!(clean(" a\0b\u{1b}\nc "), "a b \nc");
        assert_eq!(short("a\\b\nc", 4), "a b");
    }
}
