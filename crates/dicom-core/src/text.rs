//! Repairs to a parsed data set that dicom-rs does not make itself:
//!
//! - text in character sets with code extensions (PS3.5 6.1.2.5), or in
//!   character sets it does not know;
//! - known attributes stored with VR UN (PS3.5 6.2.2).

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_core::value::{DataSetSequence, PrimitiveValue, Value};
use dicom_core::{DataElement, Tag, VR};
use dicom_dictionary_std::StandardDataDictionary;
use dicom_object::InMemDicomObject;
use dicom_transfer_syntax_registry::entries;
use encoding_rs::Encoding;

use crate::attrs::Obj;
use crate::bounded;

const CHARACTER_SET: Tag = Tag(0x0008, 0x0005);
const ESC: u8 = 0x1B;

/// The character sets of a file, when text has to be decoded here.
pub(crate) struct CharacterSets {
    codes: Vec<String>,
    initial: Upper,
}

/// What bytes from 0x80 stand for (the G1 code element).
#[derive(Clone, Copy)]
enum Upper {
    Latin1,
    Single(&'static Encoding),
    /// Two bytes per character.
    Double(&'static Encoding),
}

/// What bytes from 0x21 to 0x7E stand for (G0).
#[derive(Clone, Copy, PartialEq)]
enum Lower {
    Ascii,
    Jis208,
    Jis212,
}

impl CharacterSets {
    /// Look at the encoded value of Specific Character Set. If dicom-rs cannot
    /// decode the text of this file, replace the value by Latin-1, which keeps
    /// every byte, and return what is needed to decode the text afterwards.
    pub fn take_over(value: &mut [u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(value).into_owned();
        let codes: Vec<String> = text
            .split('\\')
            .map(|c| c.trim_matches(['\0', ' ']).to_owned())
            .collect();
        let whole = ["ISO_IR 192", "GB18030", "GBK"].contains(&codes[0].as_str());
        let single = codes.len() == 1;
        if whole || single && (codes[0].is_empty() || SUPPORTED.contains(&codes[0].as_str())) {
            return None;
        }
        let latin = b"ISO_IR 100";
        if value.len() < latin.len() {
            return None;
        }
        value.fill(b' ');
        value[..latin.len()].copy_from_slice(latin);
        Some(Self::of(codes))
    }

    fn of(codes: Vec<String>) -> Self {
        let first = codes.first().map_or("", String::as_str);
        let number = first.rsplit(' ').next().unwrap_or_default();
        let initial = match number {
            "13" => Upper::Single(encoding_rs::SHIFT_JIS),
            "101" => Upper::Single(encoding_rs::ISO_8859_2),
            "109" => Upper::Single(encoding_rs::ISO_8859_3),
            "110" => Upper::Single(encoding_rs::ISO_8859_4),
            "126" => Upper::Single(encoding_rs::ISO_8859_7),
            "127" => Upper::Single(encoding_rs::ISO_8859_6),
            "138" => Upper::Single(encoding_rs::ISO_8859_8),
            "144" => Upper::Single(encoding_rs::ISO_8859_5),
            // A superset of ISO 8859-9.
            "148" => Upper::Single(encoding_rs::WINDOWS_1254),
            "166" => Upper::Single(encoding_rs::WINDOWS_874),
            "203" => Upper::Single(encoding_rs::ISO_8859_15),
            "149" => Upper::Double(encoding_rs::EUC_KR),
            "58" => Upper::Double(encoding_rs::GBK),
            _ => Upper::Latin1,
        };
        Self { codes, initial }
    }

    /// Decode the values of one element.
    fn decode(&self, bytes: &[u8], is_name: bool) -> Vec<String> {
        let (mut g0, mut g1) = (Lower::Ascii, self.initial);
        let mut values = vec![String::new()];
        let mut at = 0;
        while at < bytes.len() {
            let rest = &bytes[at..];
            if rest[0] == ESC {
                let (len, lower, upper) = escape(rest);
                g0 = lower.unwrap_or(g0);
                g1 = upper.unwrap_or(g1);
                at += len;
                continue;
            }
            let last = values.len() - 1;
            let out = &mut values[last];
            let two = |encoding: &'static Encoding, prefix: &[u8], out: &mut String| {
                let pair = &rest[..rest.len().min(2)];
                let code: Vec<u8> = prefix
                    .iter()
                    .copied()
                    .chain(pair.iter().map(|b| b | 0x80))
                    .collect();
                out.push_str(&encoding.decode_without_bom_handling(&code).0);
                pair.len()
            };
            at += match (rest[0], g0, g1) {
                (0x80.., _, Upper::Latin1) => {
                    out.push(char::from(rest[0]));
                    1
                }
                (0x80.., _, Upper::Single(encoding)) => {
                    out.push_str(&encoding.decode_without_bom_handling(&rest[..1]).0);
                    1
                }
                (0x80.., _, Upper::Double(encoding)) => two(encoding, &[], out),
                (0x21..=0x7E, Lower::Jis208, _) => two(encoding_rs::EUC_JP, &[], out),
                (0x21..=0x7E, Lower::Jis212, _) => two(encoding_rs::EUC_JP, &[0x8F], out),
                (b, ..) => {
                    // Delimiters bring back the first character set.
                    if b < 0x20 || b == b'\\' || is_name && matches!(b, b'^' | b'=') {
                        (g0, g1) = (Lower::Ascii, self.initial);
                    }
                    if b == b'\\' {
                        values.push(String::new());
                    } else {
                        out.push(char::from(b));
                    }
                    1
                }
            };
        }
        values
    }
}

/// The text that these bytes are in a file with this value of Specific Character Set, for
/// who reads files without dicom-rs. What it does not know is read as Latin-1.
pub fn decode_bytes(bytes: &[u8], character_set: &str, is_name: bool) -> String {
    let codes: Vec<String> = character_set
        .split('\\')
        .map(|c| c.trim_matches(['\0', ' ']).to_owned())
        .collect();
    let whole = match codes.first().map_or("", String::as_str) {
        "ISO_IR 192" => Some(encoding_rs::UTF_8),
        "GB18030" | "GBK" => Some(encoding_rs::GB18030),
        _ => None,
    };
    if let Some(encoding) = whole {
        return encoding.decode_without_bom_handling(bytes).0.into_owned();
    }
    CharacterSets::of(codes).decode(bytes, is_name).join("\\")
}

/// Single values that dicom-rs 0.10 decodes correctly.
const SUPPORTED: &[&str] = &[
    "ISO_IR 6",
    "ISO 2022 IR 6",
    "ISO_IR 13",
    "ISO_IR 100",
    "ISO 2022 IR 100",
    "ISO_IR 101",
    "ISO_IR 109",
    "ISO_IR 110",
    "ISO_IR 126",
    "ISO_IR 127",
    "ISO_IR 138",
    "ISO_IR 144",
    "ISO_IR 166",
];

/// Length of an escape sequence and the code elements it selects.
fn escape(bytes: &[u8]) -> (usize, Option<Lower>, Option<Upper>) {
    use encoding_rs as e;
    let single = |encoding| (3, None, Some(Upper::Single(encoding)));
    match &bytes[1..] {
        [b'(', b'B' | b'J', ..] => (3, Some(Lower::Ascii), None),
        [b'$', b'@' | b'B', ..] => (3, Some(Lower::Jis208), None),
        [b'$', b'(', b'D', ..] => (4, Some(Lower::Jis212), None),
        [b'$', b')', b'C', ..] => (4, None, Some(Upper::Double(e::EUC_KR))),
        [b'$', b')', b'A', ..] => (4, None, Some(Upper::Double(e::GBK))),
        [b')', b'I', ..] => single(e::SHIFT_JIS),
        [b'-', b'A', ..] => (3, None, Some(Upper::Latin1)),
        [b'-', b'B', ..] => single(e::ISO_8859_2),
        [b'-', b'C', ..] => single(e::ISO_8859_3),
        [b'-', b'D', ..] => single(e::ISO_8859_4),
        [b'-', b'F', ..] => single(e::ISO_8859_7),
        [b'-', b'G', ..] => single(e::ISO_8859_6),
        [b'-', b'H', ..] => single(e::ISO_8859_8),
        [b'-', b'L', ..] => single(e::ISO_8859_5),
        [b'-', b'M', ..] => single(e::WINDOWS_1254),
        [b'-', b'T', ..] => single(e::WINDOWS_874),
        [b'-', b'b', ..] => single(e::ISO_8859_15),
        _ => (1, None, None),
    }
}

fn is_text(vr: VR) -> bool {
    use VR::*;
    matches!(vr, LO | LT | PN | SH | ST | UC | UT)
}

/// Whether `repair` would change anything besides text.
fn has_unknown(obj: &Obj) -> bool {
    obj.iter().any(|e| {
        e.vr() == VR::UN && e.header().tag.0 % 2 == 0
            || e.items().is_some_and(|i| i.iter().any(has_unknown))
    })
}

pub(crate) fn repair(obj: Obj, sets: Option<&CharacterSets>) -> Obj {
    if sets.is_none() && !has_unknown(&obj) {
        return obj;
    }
    let elements = obj.into_iter().map(|element| {
        let element = reinterpret(&element).unwrap_or(element);
        let (header, value) = element.into_parts();
        let (tag, vr) = (header.tag, header.vr());
        let value = match value {
            Value::Sequence(s) => {
                let items: Vec<_> = s
                    .into_items()
                    .into_iter()
                    .map(|i| repair(i, sets))
                    .collect();
                Value::from(DataSetSequence::from(items))
            }
            Value::Primitive(p) => Value::Primitive(match sets {
                Some(sets) if tag == CHARACTER_SET => {
                    PrimitiveValue::Strs(sets.codes.iter().cloned().collect())
                }
                Some(sets) if is_text(vr) => decode_text(&p, vr, sets).unwrap_or(p),
                _ => p,
            }),
            other => other,
        };
        DataElement::new(tag, vr, value)
    });
    InMemDicomObject::from_element_iter(elements.collect::<Vec<_>>())
}

fn decode_text(value: &PrimitiveValue, vr: VR, sets: &CharacterSets) -> Option<PrimitiveValue> {
    let joined = match value {
        PrimitiveValue::Str(s) => s.clone(),
        PrimitiveValue::Strs(v) => v.join("\\"),
        _ => return None,
    };
    let bytes: Option<Vec<u8>> = joined.chars().map(|c| u8::try_from(c).ok()).collect();
    let values = sets.decode(&bytes?, vr == VR::PN);
    Some(match vr {
        // A backslash is ordinary text in these.
        VR::LT | VR::ST | VR::UT => PrimitiveValue::Str(values.join("\\")),
        _ => PrimitiveValue::Strs(values.into_iter().collect()),
    })
}

/// Read the bytes of an UN element as the implicit VR data they are.
fn reinterpret(
    element: &dicom_object::mem::InMemElement,
) -> Option<dicom_object::mem::InMemElement> {
    if element.vr() != VR::UN {
        return None;
    }
    let tag = element.header().tag;
    let vr = StandardDataDictionary.by_tag(tag)?.vr().relaxed();
    if tag.0 % 2 == 1 || vr == VR::UN {
        return None;
    }
    let value = element.to_bytes().ok()?;
    let mut bytes = Vec::with_capacity(value.len() + 8);
    bytes.extend(tag.0.to_le_bytes());
    bytes.extend(tag.1.to_le_bytes());
    bytes.extend(u32::try_from(value.len()).ok()?.to_le_bytes());
    bytes.extend_from_slice(&value);
    let ts = entries::IMPLICIT_VR_LITTLE_ENDIAN.erased();
    let all = 0..bytes.len() as u64;
    let parsed = bounded::read_object(&mut std::io::Cursor::new(&bytes), all, &ts).ok()?;
    parsed.into_iter().next().filter(|e| e.header().tag == tag)
}

#[cfg(test)]
mod tests {
    use super::decode_bytes;

    #[test]
    fn bytes_in_many_character_sets() {
        for (bytes, set, text) in [
            (&b"M\xFCller"[..], "", "M\u{fc}ller"),
            (b"M\xC3\xBCller", "ISO_IR 192", "M\u{fc}ller"),
            (b"\xCD\xF5^\xCD\xF5", "GB18030", "\u{738b}^\u{738b}"),
            (b"\xBB\xE2\\x", "ISO_IR 144 ", "\u{41b}\u{442}\\x"),
            (
                b"A=\x1b$B;3ED\x1b(B^\x1b$BB@O:\x1b(B",
                "\\ISO 2022 IR 87",
                "A=\u{5c71}\u{7530}^\u{592a}\u{90ce}",
            ),
            (b"\x1b$)C\xb1\xe8", "\\ISO 2022 IR 149", "\u{ae40}"),
            (b"\x1b", "nonsense", ""),
        ] {
            assert_eq!(decode_bytes(bytes, set, true), text, "{set}");
        }
    }
}
