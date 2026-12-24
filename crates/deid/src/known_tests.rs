use super::*;
use crate::{Dates, Session};

const SYNTAXES: [(&str, Syntax); 4] = [
    ("1.2.840.10008.1.2", Syntax::ImplicitLe),
    ("1.2.840.10008.1.2.1", Syntax::ExplicitLe),
    ("1.2.840.10008.1.2.2", Syntax::ExplicitBe),
    ("1.2.840.10008.1.2.1.99", Syntax::ExplicitLe),
];

fn text<'a>(tag: Tag, vr: VR, value: impl Into<Vec<u8>>) -> Element<'a> {
    Element::text(tag, vr, value)
}

fn encoded(set: &[Element], syntax: Syntax) -> Vec<u8> {
    let mut out = Vec::new();
    data::write_set(&mut out, set, syntax).unwrap();
    out
}

fn is_deflated(uid: &str) -> bool {
    uid.ends_with(".99")
}

/// A CT image of nothing, with these elements.
fn file(set: &[Element], uid: &str, syntax: Syntax) -> Vec<u8> {
    use std::io::Write;
    let mut all = vec![
        text(tags::SOP_CLASS_UID, VR::UI, "1.2.840.10008.5.1.4.1.1.2"),
        text(tags::SOP_INSTANCE_UID, VR::UI, "1.2.3"),
        text(tags::STUDY_INSTANCE_UID, VR::UI, "1.2.4"),
    ];
    all.extend_from_slice(set);
    // Not `data::sort`, as repeated elements have to stay.
    all.sort_by_key(|e| e.tag);
    let mut out = [&[0; 128][..], b"DICM"].concat();
    let meta = [text(tags::TRANSFER_SYNTAX_UID, VR::UI, uid)];
    out.extend(encoded(&meta, Syntax::ExplicitLe));
    let body = encoded(&all, syntax);
    if is_deflated(uid) {
        let mut out = flate2::write::DeflateEncoder::new(out, flate2::Compression::fast());
        out.write_all(&body).unwrap();
        return out.finish().unwrap();
    }
    out.extend(body);
    out
}

/// The bytes of a copy in lower case, inflated, so that a search finds everything.
fn plain(copy: &[u8], uid: &str) -> Vec<u8> {
    let mut out = copy.to_vec();
    if is_deflated(uid) {
        let (_, start) = Reader::new(copy, 132).unwrap().file_meta().unwrap();
        out.extend(viewer_dicom_core::bounded::inflate(&copy[start..]).unwrap());
    }
    out.to_ascii_lowercase()
}

/// Keeps as much as possible.
fn open() -> Profile {
    let mut p = Profile::default();
    p.dates = Dates::Keep;
    p.retain_patient_characteristics = true;
    p.retain_device_identity = true;
    p.retain_uids = true;
    p.clean_descriptors = false;
    p.keep_overlays = true;
    p.allow_structured_reports = true;
    p.allow_encapsulated_documents = true;
    p
}

fn assert_gone(copy: &[u8], words: &[&str], what: &str) {
    for word in words {
        let word = word.to_ascii_lowercase();
        let found = copy.windows(word.len()).any(|w| w == word.as_bytes());
        assert!(!found, "{word} is left: {what}");
    }
}

/// Found by the fuzz tests. The first byte is for them.
#[test]
fn files_with_a_wrong_length() {
    for file in [
        &include_bytes!("../../../fuzz/findings/02-deid-name-in-number")[1..],
        &include_bytes!("../../../fuzz/findings/02-deid-name-in-device-text")[1..],
    ] {
        for profile in [Profile::default(), open()] {
            let (copy, _) = Session::new(profile).deidentify_bytes(file).unwrap();
            assert_gone(&copy.to_ascii_lowercase(), &["qzwxnamek", "qzwxident"], "");
        }
    }
}

/// Every kind of attribute with a length that goes beyond the patient's data.
#[test]
fn swallowed_names_do_not_stay() {
    let attributes = [
        (tags::MANUFACTURER_MODEL_NAME, VR::LO),
        (tags::SOFTWARE_VERSIONS, VR::LO),
        (tags::MODALITY, VR::CS),
        (tags::BODY_PART_EXAMINED, VR::CS),
        (tags::IMAGE_TYPE, VR::CS),
        (Tag(0x0008, 0x0040), VR::US),
        (tags::ROWS, VR::US),
        (tags::SLICE_THICKNESS, VR::DS),
        (tags::STUDY_DATE, VR::DA),
        (tags::SERIES_INSTANCE_UID, VR::UI),
        // Any number of values, so only what is in them tells.
        (tags::SIMPLE_FRAME_LIST, VR::UL),
        (tags::LUT_DATA, VR::OW),
        (tags::LUT_DATA, VR::US),
        (tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA, VR::OW),
        (Tag(0x6000, 0x3000), VR::OW),
        (Tag(0x7FE0, 0x0001), VR::OV),
        (Tag(0x0009, 0x1001), VR::LO),
    ];
    for (uid, syntax) in SYNTAXES {
        for name in ["Smithson^Al", "Li^Bo", "Smithson\0\0 x"] {
            let patient = [
                text(tags::PATIENT_NAME, VR::PN, name),
                text(tags::PATIENT_ID, VR::LO, "PID-4711"),
                text(tags::PATIENT_BIRTH_DATE, VR::DA, "19610412"),
            ];
            let inner = encoded(&patient, syntax);
            for cut in [0, 2, 6, 24] {
                for (tag, vr) in attributes {
                    let value = [b"12", &inner[..inner.len() - cut]].concat();
                    let set = [
                        text(tag, vr, value),
                        // A second element, which knows nothing of the first.
                        text(tags::MANUFACTURER, VR::LO, "By smithson, 1961-04-12"),
                    ];
                    let source = file(&set, uid, syntax);
                    for profile in [Profile::default(), open()] {
                        let what = format!("{tag} {vr} {uid} {name:?} without {cut}");
                        let copy = Session::new(profile).deidentify_bytes(&source);
                        let (copy, _) = copy.unwrap_or_else(|e| panic!("{what}: {e}"));
                        let mut words = vec!["PID-4711", "19610412", "Li^Bo"];
                        // With a part of a date nobody can look for the rest.
                        if cut == 0 {
                            words.push("1961-04-12");
                        }
                        if name.starts_with("Smithson") {
                            words.push("Smithson");
                        }
                        assert_gone(&plain(&copy, uid), &words, &what);
                    }
                }
            }
        }
    }
}

#[test]
fn a_repeated_name_is_known() {
    let set = [
        text(tags::PATIENT_NAME, VR::PN, "Unknown"),
        text(tags::PATIENT_NAME, VR::PN, "Smithson\0\x01Al"),
        text(tags::MANUFACTURER, VR::LO, "Smithson Ltd"),
    ];
    let source = file(&set, SYNTAXES[1].0, SYNTAXES[1].1);
    let (copy, _) = Session::new(open()).deidentify_bytes(&source).unwrap();
    assert_gone(&copy.to_ascii_lowercase(), &["smithson"], "");
}

/// In every text attribute that can stay, whatever the character sets say.
#[test]
fn other_spellings_do_not_stay_and_ordinary_words_do() {
    let names: [(&str, &[u8]); 4] = [
        ("ISO_IR 100", b"M\xFCller-Str\xF8m^Ute"),
        ("ISO_IR 192", "Mu\u{308}ller-Strøm^Ute".as_bytes()),
        // Not what the file says.
        ("ISO_IR 100", "Müller-Strøm^Ute".as_bytes()),
        ("", b"Mueller Stroem^Ute"),
    ];
    let kept = "Minute Mull, version 3";
    for (character_set, name) in names {
        for left in [
            "Muller scan",
            "by MUELLER",
            "Strom 1",
            "stroems",
            "Ute's",
            "mullerstroem",
        ] {
            let set = [
                text(tags::SPECIFIC_CHARACTER_SET, VR::CS, character_set),
                text(tags::PATIENT_NAME, VR::PN, name),
                text(tags::MANUFACTURER, VR::LO, left),
                text(tags::MANUFACTURER_MODEL_NAME, VR::LO, kept),
                text(tags::BODY_PART_EXAMINED, VR::CS, "MUELLER"),
                text(tags::PROTOCOL_NAME, VR::LO, b"M\xDCLLER".to_vec()),
            ];
            for (uid, syntax) in SYNTAXES {
                let source = file(&set, uid, syntax);
                let (copy, _) = Session::new(open()).deidentify_bytes(&source).unwrap();
                let copy = plain(&copy, uid);
                assert_gone(&copy, &["mueller", left], left);
                let name = copy
                    .windows(6)
                    .any(|w| w == b"M\xDCLLER".to_ascii_lowercase());
                assert!(!name, "{character_set}");
                let kept = kept.to_ascii_lowercase();
                assert!(copy.windows(kept.len()).any(|w| w == kept.as_bytes()));
            }
        }
    }
}

/// Names and numbers that are in what this software writes, or in any image.
#[test]
fn ordinary_words_are_no_reason_to_refuse() {
    for (name, id) in [
        ("Lea^Rem", "113"),
        ("Clean^Option", "2026"),
        ("Yes^Mod", "19000101"),
        ("HEAD^MR", "512"),
        ("MONOCHROME2^ORIGINAL", "10008"),
        ("Removed^Anon", "REMOVED"),
        ("ISO_IR^192", "1.2.3"),
    ] {
        let set = [
            text(tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192"),
            text(tags::IMAGE_TYPE, VR::CS, "ORIGINAL\\PRIMARY"),
            text(tags::STUDY_DATE, VR::DA, "19000101"),
            text(tags::MODALITY, VR::CS, "MR"),
            text(tags::MANUFACTURER, VR::LO, "Clean Imaging"),
            text(tags::PATIENT_NAME, VR::PN, name),
            text(tags::PATIENT_ID, VR::LO, id),
            text(tags::PATIENT_BIRTH_DATE, VR::DA, "19000101"),
            text(tags::SLICE_THICKNESS, VR::DS, "0.51211320260"),
            text(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2"),
            text(tags::ROWS, VR::US, [0, 2]),
            text(PIXEL_DATA, VR::OW, name),
        ];
        for (uid, syntax) in SYNTAXES {
            for mut profile in [Profile::default(), open()] {
                profile
                    .replace(tags::STUDY_DESCRIPTION, "Clean head")
                    .unwrap();
                let done = Session::new(profile).deidentify_bytes(&file(&set, uid, syntax));
                assert!(done.is_ok(), "{name} {id}: {}", done.unwrap_err());
            }
        }
    }
}

/// What the cleaning would have to miss, in a copy that is given to the search.
#[test]
fn the_search_finds_what_was_missed() {
    let source = [
        text(tags::PATIENT_NAME, VR::PN, "Smithson^Al"),
        text(tags::PATIENT_ID, VR::LO, "PID-4711"),
        text(tags::PATIENT_BIRTH_DATE, VR::DA, "19610412"),
    ];
    let known = Known::of(&source);
    let mapping = Mapping::default();
    let profile = Profile::default();
    let left = |e: Element| {
        let inside = Element {
            tag: tags::REFERENCED_SERIES_SEQUENCE,
            vr: VR::SQ,
            value: Value::Items(vec![vec![e.clone()]]),
        };
        SYNTAXES.map(|(_, syntax)| {
            [e.clone(), inside.clone()].map(|e| {
                let done = verify(&[e], syntax, &known, &mapping, &profile, &|_, _| false);
                done.is_err_and(|e| {
                    let text = e.to_string().to_lowercase();
                    assert!(!text.contains("smith") && !text.contains("4711"));
                    matches!(e, Error::IdentityLeft { .. })
                })
            })
        })
    };
    for e in source.clone().into_iter().take(2).chain([
        text(tags::MANUFACTURER, VR::LO, "SMITHSON LTD"),
        text(tags::STUDY_DESCRIPTION, VR::LO, "x pid-4711"),
        text(tags::IMAGE_COMMENTS, VR::LT, "born\r\n12.04.1961"),
        text(tags::BODY_PART_EXAMINED, VR::CS, "KNEE\\SMITHSON"),
        text(tags::LUT_DATA, VR::OW, "..smithson"),
        text(tags::SLICE_THICKNESS, VR::DS, "smithson"),
        text(tags::STUDY_DATE, VR::DA, "PID-4711"),
        text(tags::SERIES_INSTANCE_UID, VR::UI, "1.2.PID-4711"),
        text(tags::ROWS, VR::US, [0; 4]),
        text(tags::MANUFACTURER, VR::LO, "a\0b"),
    ]) {
        assert_eq!(left(e.clone()), [[true; 2]; 4], "{}", e.tag);
    }
    for e in [
        text(tags::MANUFACTURER, VR::LO, DUMMY),
        text(tags::IMAGE_COMMENTS, VR::LT, "two\r\nlines"),
        text(tags::STUDY_DATE, VR::DA, "20260101"),
        text(tags::ROWS, VR::US, [0; 2]),
        text(tags::PATIENT_NAME, VR::PN, ""),
        text(tags::PATIENT_NAME, VR::PN, DUMMY),
    ] {
        assert_eq!(left(e.clone()), [[false; 2]; 4], "{}", e.tag);
    }
}

#[test]
fn lengths_and_characters() {
    let long = "x".repeat(65);
    for (vr, value, good) in [
        (VR::SH, "sixteen letters!", true),
        (VR::SH, "seventeen letters", false),
        (VR::SH, "sixteen letters!\\sixteen letters!", true),
        (VR::LO, &long, false),
        (VR::LO, &long[1..], true),
        (VR::LO, "two\nlines", false),
        (VR::LO, "padded \0", true),
        (VR::LO, "\x1b$B;3ED\x1b(B", true),
        (VR::LT, "two\r\nlines\t\\", true),
        (VR::LT, "nul\0inside", false),
        (VR::UC, &long, true),
    ] {
        assert_eq!(fits_text(value.as_bytes(), vr), good, "{vr} {value:?}");
    }
    assert!(fits_count(tags::ROWS, 1) && !fits_count(tags::ROWS, 2));
    assert!(fits_count(tags::LUT_DESCRIPTOR, 3) && !fits_count(tags::LUT_DESCRIPTOR, 4));
    assert!(!fits_count(Tag(0x6002, 0x0010), 2));
    assert!(fits_count(tags::SIMPLE_FRAME_LIST, 9999));
}
