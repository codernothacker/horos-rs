use std::path::{Path, PathBuf};

use super::*;
use crate::data::{Reader, Syntax, write_set};
use crate::{Session, Warning};

const CT: &str = "1.2.840.10008.5.1.4.1.1.2";
const STUDY: &str = "1.2.3.4.5";
/// Not a UID that the standard defines, and easy to find.
const UID_MARKER: &str = "9.8.7";

fn seq<'a>(tag: Tag, items: Vec<Vec<Element<'a>>>) -> Element<'a> {
    Element {
        tag,
        vr: VR::SQ,
        value: Value::Items(items),
    }
}

/// A Part 10 file with markers in the preamble and the file meta group.
fn file(set: &[Element], uid: &str, syntax: Syntax, deflated: bool) -> Vec<u8> {
    let mut out = b"PreambleMarker".to_vec();
    out.resize(128, b'x');
    out.extend(b"DICM");
    let meta = [
        Element::text(Tag(2, 2), VR::UI, CT),
        Element::text(Tag(2, 3), VR::UI, "9.8.7.1"),
        Element::text(Tag(2, 0x10), VR::UI, uid),
        Element::text(Tag(2, 0x13), VR::SH, "MarkerVersion"),
        Element::text(Tag(2, 0x16), VR::AE, "MARKER_AE"),
        Element::text(Tag(2, 0x100), VR::UI, "9.8.7.2"),
        Element::text(Tag(2, 0x102), VR::OB, "MarkerPrivate "),
    ];
    write_set(&mut out, &meta, Syntax::ExplicitLe).unwrap();
    let mut body = Vec::new();
    write_set(&mut body, set, syntax).unwrap();
    if deflated {
        use std::io::Write;
        let mut e = flate2::write::DeflateEncoder::new(out, flate2::Compression::fast());
        e.write_all(&body).unwrap();
        return e.finish().unwrap();
    }
    out.extend(body);
    out
}

/// Parse a copy: file meta and data set.
fn parse(copy: &[u8]) -> (Vec<Element<'static>>, Vec<Element<'static>>, Vec<u8>) {
    let (meta, start) = Reader::new(copy, 132).unwrap().file_meta().unwrap();
    let uid = String::from_utf8(trim(find(&meta, Tag(2, 0x10)).unwrap().bytes()).to_vec());
    let uid = uid.unwrap();
    let mut body = copy[start..].to_vec();
    if uid == "1.2.840.10008.1.2.1.99" {
        let mut out = Vec::new();
        let mut d = flate2::read::DeflateDecoder::new(&body[..]);
        std::io::Read::read_to_end(&mut d, &mut out).unwrap();
        body = out;
    }
    let syntax = match uid.as_str() {
        "1.2.840.10008.1.2" => Syntax::ImplicitLe,
        "1.2.840.10008.1.2.2" => Syntax::ExplicitBe,
        _ => Syntax::ExplicitLe,
    };
    let own = |b: &[u8]| -> &'static [u8] { Box::leak(b.to_vec().into_boxed_slice()) };
    let set = Reader::new(own(&body), 0)
        .unwrap()
        .data_set(syntax)
        .unwrap();
    let (meta, _) = Reader::new(own(copy), 132).unwrap().file_meta().unwrap();
    (meta, set, body)
}

fn base_set<'a>() -> Vec<Element<'a>> {
    vec![
        Element::text(tags::SOP_CLASS_UID, VR::UI, CT),
        Element::text(tags::SOP_INSTANCE_UID, VR::UI, "1.2.3.4.5.6"),
        Element::text(tags::PATIENT_ID, VR::LO, "PID77"),
        Element::text(tags::STUDY_INSTANCE_UID, VR::UI, STUDY),
    ]
}

/// De-identify one attribute at the top level and inside a sequence, and
/// return both results.
fn one<'a>(profile: Profile, e: Element<'a>) -> [Option<Element<'a>>; 2] {
    let mut mapping = Mapping::default();
    let mut set = base_set();
    let tag = e.tag;
    put(&mut set, e.clone());
    let outer = Tag(0x0008, 0x1115); // Referenced Series Sequence, not in the table
    put(&mut set, seq(outer, vec![vec![e]]));
    let known = Known::of(&set);
    let mut cleaner = Cleaner::new(&profile, &mut mapping, &known, &set).unwrap();
    let out = cleaner.main(set).unwrap();
    let Some(Value::Items(items)) = find(&out, outer).map(|e| &e.value) else {
        panic!("the sequence is gone");
    };
    [find(&out, tag).cloned(), find(&items[0], tag).cloned()]
}

fn with(change: impl FnOnce(&mut Profile)) -> Profile {
    let mut p = Profile::default();
    change(&mut p);
    p
}

/// Every tag of the standard dictionary, except groups that are removed whole.
fn all_tags() -> impl Iterator<Item = (Tag, VirtualVr)> {
    let groups = (0x0008..=0x0100u16)
        .chain(0x2000..=0x2300)
        .chain(0x3000..=0x3020)
        .chain(0x4000..=0x4010)
        .chain([
            0x4FFE, 0x5200, 0x5400, 0x5600, 0x6000, 0x7FE0, 0xFFFA, 0xFFFC,
        ])
        .filter(|g| g % 2 == 0);
    groups
        .flat_map(|g| (1..=u16::MAX).map(move |e| Tag(g, e)))
        .filter_map(|t| dictionary_vr(t).map(|vr| (t, vr)))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    let Some(first) = needle.first() else {
        return false;
    };
    let mut rest = haystack;
    while let Some(i) = rest.iter().position(|b| b == first) {
        if rest[i..].starts_with(needle) {
            return true;
        }
        rest = &rest[i + 1..];
    }
    false
}

#[test]
fn every_action_code() {
    let text = |tag, vr, v: &str| Element::text(tag, vr, v);
    let value = |e: &Option<Element>| {
        e.as_ref()
            .map(|e| String::from_utf8_lossy(e.bytes()).into_owned())
    };
    let check = |p: &Profile, e: Element, expected: Option<&str>| {
        for out in one(p.clone(), e) {
            assert_eq!(value(&out).as_deref(), expected);
        }
    };
    let basic = Profile::default();
    use VR::{DA, DT, LO, PN, SH, TM};
    // X: Study Description. Z: Accession Number, birth date.
    check(&basic, text(Tag(0x0008, 0x1030), LO, "knee"), None);
    check(&basic, text(Tag(0x0008, 0x0050), SH, "A1"), Some(""));
    check(&basic, text(Tag(0x0010, 0x0030), DA, "19700102"), Some(""));
    // D: Clinical Trial Protocol ID, also when it was empty.
    check(&basic, text(Tag(0x0012, 0x0020), LO, "x"), Some("REMOVED"));
    check(&basic, text(Tag(0x0012, 0x0020), LO, ""), Some("REMOVED"));
    // Z/D: Content Date. X/Z: Acquisition Date. X/D: Series Date.
    // X/Z/D: Station Name, Instance Creation Time.
    check(
        &basic,
        text(Tag(0x0008, 0x0023), DA, "20200102"),
        Some("19000101"),
    );
    check(&basic, text(Tag(0x0008, 0x0023), DA, ""), Some(""));
    check(&basic, text(Tag(0x0008, 0x0022), DA, "20200102"), Some(""));
    check(
        &basic,
        text(Tag(0x0008, 0x0021), DA, "20200102"),
        Some("19000101"),
    );
    check(
        &basic,
        text(Tag(0x0008, 0x1010), SH, "CT1"),
        Some("REMOVED"),
    );
    check(
        &basic,
        text(Tag(0x0008, 0x0013), TM, "101112"),
        Some("000000"),
    );
    // PN and DT dummies.
    check(
        &basic,
        text(Tag(0x0040, 0xA123), PN, "A^B"),
        Some("REMOVED"),
    );
    check(
        &basic,
        text(Tag(0x0040, 0xA120), DT, "2020"),
        Some("19000101000000"),
    );

    // U: the same new UID in all places, and K with Retain UIDs.
    let [a, b] = one(basic.clone(), text(Tag(0x0020, 0x0052), VR::UI, "1.2.3"));
    let (a, b) = (value(&a).unwrap(), value(&b).unwrap());
    assert!(a.starts_with("2.25.") && a.len() <= 64);
    assert_eq!(a, b);
    let retain = with(|p| p.retain_uids = true);
    check(
        &retain,
        text(Tag(0x0020, 0x0052), VR::UI, "1.2.3"),
        Some("1.2.3"),
    );

    // X/Z/U*: Source Image Sequence stays, with new UIDs inside.
    let reference = vec![
        text(tags::REFERENCED_SOP_CLASS_UID, VR::UI, CT),
        text(tags::REFERENCED_SOP_INSTANCE_UID, VR::UI, "1.2.3.4.5.6"),
    ];
    for out in one(basic.clone(), seq(Tag(0x0008, 0x2112), vec![reference])) {
        let Some(Value::Items(items)) = out.map(|e| e.value) else {
            panic!("no items");
        };
        assert_eq!(items[0][0].bytes(), CT.as_bytes());
        assert!(items[0][1].bytes().starts_with(b"2.25."));
    }

    // K and C of the options.
    let full = with(|p| p.dates = Dates::Keep);
    check(
        &full,
        text(Tag(0x0008, 0x0020), DA, "20200102"),
        Some("20200102"),
    );
    check(&full, text(Tag(0x0010, 0x0030), DA, "19700102"), Some(""));
    let patient = with(|p| p.retain_patient_characteristics = true);
    check(
        &patient,
        text(Tag(0x0010, 0x1010), VR::AS, "044Y"),
        Some("044Y"),
    );
    check(
        &patient,
        text(Tag(0x0010, 0x1010), VR::AS, "Bob"),
        Some("000Y"),
    );
    check(&patient, text(Tag(0x0010, 0x2110), LO, "nuts"), None);
    check(&basic, text(Tag(0x0010, 0x1010), VR::AS, "044Y"), None);
    let device = with(|p| p.retain_device_identity = true);
    check(&device, text(Tag(0x0018, 0x1000), LO, "SN 5"), Some("SN 5"));
    check(&device, text(Tag(0x0008, 0x0070), LO, "ACME"), Some("ACME"));
    // The patient's ID inside another text is found.
    check(
        &device,
        text(Tag(0x0018, 0x1000), LO, "for pid77"),
        Some("REMOVED"),
    );
    check(&device, text(Tag(0x0008, 0x0055), VR::AE, "CT_WARD"), None);
}

#[test]
fn sequences_with_action_d_get_one_dummy_item() {
    // Graphic Annotation Sequence: text, coordinates and count.
    let e = seq(
        Tag(0x0070, 0x0001),
        vec![
            vec![
                seq(
                    Tag(0x0070, 0x0008),
                    vec![vec![
                        Element::text(Tag(0x0070, 0x0006), VR::ST, "Mr Smith"),
                        Element::text(Tag(0x0070, 0x0014), VR::FL, [1, 2, 3, 4, 5, 6, 7, 8]),
                    ]],
                ),
                Element::text(tags::GRAPHIC_LAYER, VR::CS, "LAYER1"),
            ],
            vec![],
        ],
    );
    for out in one(Profile::default(), e) {
        let Some(Value::Items(items)) = out.map(|e| e.value) else {
            panic!("no items");
        };
        let mut bytes = Vec::new();
        write_set(&mut bytes, &items[0], Syntax::ExplicitLe).unwrap();
        assert_eq!(items.len(), 1);
        assert!(!contains(&bytes, b"Smith") && contains(&bytes, b"REMOVED"));
        assert!(contains(&bytes, &[0; 8]) && !contains(&bytes, &[3, 4, 5, 6]));
        assert!(contains(&bytes, b"LAYER1"));
    }
}

/// Table rows whose tags dicom-rs does not know. They are removed as unknown.
#[test]
fn the_table_is_whole() {
    assert_eq!(TABLE.len(), 653);
    assert!(TABLE.is_sorted_by(|a, b| a.tag < b.tag));
    let unknown: Vec<_> = TABLE
        .iter()
        .filter(|r| dictionary_vr(r.tag).is_none())
        .map(|r| r.tag)
        .collect();
    println!("not in the dictionary: {unknown:?}");
    assert!(unknown.len() < 10, "{unknown:?}");
}

/// A marker in every text attribute of the standard, in the main data set, in
/// nested items, in private attributes, in UN and in the file meta group.
#[test]
fn no_marker_in_any_attribute() {
    let mut set = Vec::new();
    let mut count = 0;
    for (tag, vr) in all_tags() {
        let vr = vr.relaxed();
        let value = match vr {
            VR::UI => format!("{UID_MARKER}.{count}"),
            _ if is_text(vr) => format!("Marker{count}"),
            VR::OB | VR::OW | VR::UN if !holds_samples(tag) => format!("Marker{count}"),
            _ => continue,
        };
        // These decide how the file is read, or whether it is refused.
        if matches!(
            tag,
            tags::SOP_CLASS_UID | tags::ENCAPSULATED_DOCUMENT | PIXEL_DATA
        ) || names_definition(tag)
        {
            continue;
        }
        count += 1;
        set.push(Element::text(tag, vr, value));
    }
    assert!(count > 2400, "{count}");
    let name = find(&set, tags::PATIENT_NAME).unwrap().bytes().to_vec();
    let nested = seq(
        tags::REFERENCED_SERIES_SEQUENCE,
        vec![
            set.clone(),
            vec![seq(tags::REFERENCED_SOP_SEQUENCE, vec![set.clone()])],
        ],
    );
    put(&mut set, nested);
    put(&mut set, Element::text(tags::SOP_CLASS_UID, VR::UI, CT));
    // Private: creator, text, and a sequence.
    for e in [
        Element::text(Tag(0x0009, 0x0010), VR::LO, "MarkerCreator"),
        Element::text(Tag(0x0009, 0x1001), VR::UN, "MarkerPrivate"),
        seq(Tag(0x0009, 0x1002), vec![set.clone()]),
        // Unknown even group, curve, overlay, group 4, trailing padding.
        Element::text(Tag(0x0008, 0xFFF0), VR::LO, "MarkerUnknown"),
        Element::text(Tag(0x5002, 0x3000), VR::OW, "MarkerCurve "),
        Element::text(Tag(0x6002, 0x3000), VR::OW, "MarkerOverlay "),
        Element::text(Tag(0x0004, 0x1500), VR::CS, "MarkerFile"),
        Element::text(Tag(0xFFFC, 0xFFFC), VR::OB, "MarkerPadding "),
        // Text where the standard has numbers.
        Element::text(tags::COLUMNS, VR::LO, "MarkerColumns"),
        Element::text(tags::ROWS, VR::US, name.clone()),
    ] {
        put(&mut set, e);
    }
    data::sort(&mut set);

    let all = with(|p| {
        p.allow_structured_reports = true;
        p.allow_encapsulated_documents = true;
    });
    let dates = |d| {
        let mut p = all.clone();
        p.dates = d;
        p
    };
    for profile in [all.clone(), dates(Dates::Shift), dates(Dates::Keep)] {
        for (uid, syntax, deflated) in [
            ("1.2.840.10008.1.2.1", Syntax::ExplicitLe, false),
            ("1.2.840.10008.1.2", Syntax::ImplicitLe, false),
            ("1.2.840.10008.1.2.2", Syntax::ExplicitBe, false),
            ("1.2.840.10008.1.2.1.99", Syntax::ExplicitLe, true),
        ] {
            let mut set = set.clone();
            if syntax == Syntax::ImplicitLe {
                // Without a VR only a known name can be told from numbers.
                set.retain(|e| e.tag != tags::COLUMNS);
            }
            let source = file(&set, uid, syntax, deflated);
            let (copy, _) = Session::new(profile.clone())
                .deidentify_bytes(&source)
                .unwrap();
            let (_, _, body) = parse(&copy);
            for part in [&copy, &body] {
                let lower = part.to_ascii_lowercase();
                if contains(&lower, b"marker") || contains(part, UID_MARKER.as_bytes()) {
                    let at = lower.windows(6).position(|w| w == b"marker").unwrap_or(0);
                    let near = &part[at.saturating_sub(20)..(at + 20).min(part.len())];
                    panic!("{uid}: {}", String::from_utf8_lossy(near));
                }
            }
        }
    }
}

/// Standard attributes stored as UN get their VR back and are cleaned.
#[test]
fn un_is_read_as_what_it_is() {
    let mut inner = Vec::new();
    let name = Element::text(Tag(0x0040, 0xA123), VR::PN, "Smith^A");
    write_set(&mut inner, &[name], Syntax::ImplicitLe).unwrap();
    let mut item = vec![0xFE, 0xFF, 0x00, 0xE0];
    item.extend((inner.len() as u32).to_le_bytes());
    item.extend(&inner);
    let mut set = base_set();
    set.push(Element::text(Tag(0x0008, 0x1115), VR::UN, item));
    set.push(Element::text(Tag(0x0020, 0x0013), VR::UN, "12"));
    data::sort(&mut set);
    let source = file(&set, "1.2.840.10008.1.2.1", Syntax::ExplicitLe, false);
    let (copy, _) = Session::new(Profile::default())
        .deidentify_bytes(&source)
        .unwrap();
    let (_, set, _) = parse(&copy);
    let number = find(&set, Tag(0x0020, 0x0013)).unwrap();
    assert_eq!((number.vr, trim(number.bytes())), (VR::IS, &b"12"[..]));
    let Value::Items(items) = &find(&set, Tag(0x0008, 0x1115)).unwrap().value else {
        panic!("not a sequence");
    };
    assert_eq!(trim(items[0][0].bytes()), b"REMOVED");
}

/// Damaged input gives errors, not panics, wherever it is cut or changed.
#[test]
fn damaged_files_do_not_panic() {
    let mut set = base_set();
    set.push(seq(
        Tag(0x0008, 0x1115),
        vec![base_set(), vec![Element::text(Tag(9, 0x10), VR::LO, "x")]],
    ));
    set.push(Element {
        tag: PIXEL_DATA,
        vr: VR::OB,
        value: Value::Fragments(&[0xFE, 0xFF, 0, 0xE0, 0, 0, 0, 0]),
    });
    data::sort(&mut set);
    for (uid, syntax) in [
        ("1.2.840.10008.1.2.4.50", Syntax::ExplicitLe),
        ("1.2.840.10008.1.2", Syntax::ImplicitLe),
    ] {
        let good = file(&set, uid, syntax, false);
        for i in 0..good.len() {
            let _ = Session::new(Profile::default()).deidentify_bytes(&good[..i]);
            for v in [0, 0xFF, good[i] ^ 0x10] {
                let mut bad = good.clone();
                bad[i] = v;
                let _ = Session::new(Profile::default()).deidentify_bytes(&bad);
            }
        }
    }
}

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = folder.read_dir().unwrap().map(|e| e.unwrap()).collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        if e.file_type().unwrap().is_dir() {
            files(&e.path(), out);
        } else {
            out.push(e.path());
        }
    }
}

/// Put a marker in every text attribute, in the encoding of the file.
fn mark(set: &mut [Element], charset: &str, count: &mut usize, markers: &mut Vec<Vec<u8>>) {
    for e in set {
        if let Value::Items(items) = &mut e.value {
            for item in items {
                mark(item, charset, count, markers);
            }
            continue;
        }
        let vr = match e.vr {
            VR::UN if e.tag.0 % 2 == 1 => VR::LO,
            vr => vr,
        };
        // Attributes needed to read the file and the image.
        let needed = matches!(
            e.tag,
            Tag(0x0002 | 0x0028, _) | tags::SPECIFIC_CHARACTER_SET
        ) || names_definition(e.tag)
            || e.tag == PIXEL_DATA;
        if needed || !is_text(vr) {
            continue;
        }
        *count += 1;
        let marker = match vr {
            VR::UI => format!("9.8.7.6.{count}.5").into_bytes(),
            _ => text_marker(charset, *count),
        };
        e.value = Value::Bytes(Cow::Owned(marker.clone()));
        markers.push(marker);
    }
}

fn text_marker(charset: &str, n: usize) -> Vec<u8> {
    let encode = |encoding: &'static encoding_rs::Encoding, text: &str| {
        let (bytes, _, lossy) = encoding.encode(text);
        assert!(!lossy, "{charset}");
        bytes.into_owned()
    };
    // JIS X 0208 and 0212 as escape sequences around seven-bit codes; the
    // number is in the second byte of the characters.
    let seven_bit = |escape: &[u8]| {
        let mut out = escape.to_vec();
        for digit in format!("{n:05}").bytes() {
            out.extend([0x30, digit]);
        }
        out.extend(b"\x1B(B");
        out
    };
    let mut out = match charset.rsplit('\\').next().unwrap_or_default() {
        "ISO_IR 101" => encode(encoding_rs::ISO_8859_2, "Źródło"),
        "ISO_IR 126" => encode(encoding_rs::ISO_8859_7, "Διονυσ"),
        "ISO_IR 127" => encode(encoding_rs::ISO_8859_6, "قباني"),
        "ISO_IR 138" => encode(encoding_rs::ISO_8859_8, "שרון"),
        "ISO_IR 144" => encode(encoding_rs::ISO_8859_5, "Люкс"),
        "ISO_IR 148" => encode(encoding_rs::WINDOWS_1254, "Çavuş"),
        "ISO_IR 166" => encode(encoding_rs::WINDOWS_874, "นามสกุล"),
        "ISO_IR 13" => encode(encoding_rs::SHIFT_JIS, "ﾔﾏﾀﾞ"),
        "ISO_IR 192" => "Ünïcode王小東".into(),
        "GB18030" | "GBK" => encode(encoding_rs::GB18030, "王小东"),
        "ISO 2022 IR 58" => [b"\x1B$)A", &encode(encoding_rs::GBK, "王小东")[..]].concat(),
        "ISO 2022 IR 149" => [b"\x1B$)C", &encode(encoding_rs::EUC_KR, "김희중")[..]].concat(),
        "ISO 2022 IR 87" => seven_bit(b"\x1B$B"),
        "ISO 2022 IR 159" => seven_bit(b"\x1B$(D"),
        _ => encode(encoding_rs::WINDOWS_1252, "Müller"),
    };
    out.extend(format!("mk{n}q").bytes());
    out
}

/// The markers, in all files of the corpus and so in all its character sets.
#[test]
fn no_marker_in_corpus_files() {
    let Some(corpus) = std::env::var_os("VIEWER_CORPUS") else {
        println!("SKIPPED: VIEWER_CORPUS is not set");
        return;
    };
    let mut paths = Vec::new();
    files(&Path::new(&corpus).join("data"), &mut paths);
    let (mut done, mut attributes) = (0, 0);
    let mut charsets = std::collections::BTreeSet::new();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        if bytes.get(128..132) != Some(b"DICM") {
            println!("skipped {name}: no DICM prefix");
            continue;
        }
        let (meta, start) = Reader::new(&bytes, 132).unwrap().file_meta().unwrap();
        let uid = find(&meta, tags::TRANSFER_SYNTAX_UID).map_or(&b""[..], |e| trim(e.bytes()));
        let uid = String::from_utf8(uid.to_vec()).unwrap();
        let syntax = match uid.as_str() {
            "1.2.840.10008.1.2" => Syntax::ImplicitLe,
            "1.2.840.10008.1.2.2" => Syntax::ExplicitBe,
            "" => {
                println!("skipped {name}: no transfer syntax");
                continue;
            }
            _ => Syntax::ExplicitLe,
        };
        let deflated = uid == "1.2.840.10008.1.2.1.99";
        let mut body = bytes[start..].to_vec();
        if deflated {
            let mut out = Vec::new();
            let mut d = flate2::read::DeflateDecoder::new(&bytes[start..]);
            std::io::Read::read_to_end(&mut d, &mut out).unwrap();
            body = out;
        }
        let mut set = match Reader::new(&body, 0).unwrap().data_set(syntax) {
            Ok(set) => set,
            Err(e) => {
                println!("skipped {name}: {e}");
                continue;
            }
        };
        let charset = find(&set, tags::SPECIFIC_CHARACTER_SET)
            .map(|e| String::from_utf8_lossy(trim(e.bytes())).into_owned())
            .unwrap_or_default();
        // Attributes that the file does not have.
        for (tag, vr) in [
            (tags::PATIENT_NAME, VR::PN),
            (tags::PATIENT_COMMENTS, VR::LT),
            (tags::MANUFACTURER, VR::LO),
            (tags::BODY_PART_EXAMINED, VR::CS),
        ] {
            put(&mut set, Element::text(tag, vr, "x"));
        }
        data::sort(&mut set);
        let mut markers = Vec::new();
        mark(&mut set, &charset, &mut 0, &mut markers);
        let source = file(&set, &uid, syntax, deflated);
        let (copy, _) = Session::new(Profile::default())
            .deidentify_bytes(&source)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let (meta, mut set, _) = parse(&copy);
        set.retain(|e| e.tag != PIXEL_DATA);
        let mut rest = Vec::new();
        write_set(&mut rest, &meta, Syntax::ExplicitLe).unwrap();
        write_set(&mut rest, &set, syntax).unwrap();
        for m in &markers {
            assert!(
                !contains(&rest, m),
                "{name}: {}",
                String::from_utf8_lossy(m)
            );
        }
        // The text without its number, in case a value was only changed.
        for part in [&b"mk"[..], b"9.8.7.6", b"arker"] {
            assert!(!contains(&rest, part), "{name}");
        }
        done += 1;
        attributes += markers.len();
        charsets.insert(charset);
    }
    println!("{done} files, {attributes} markers, character sets {charsets:?}");
    assert!(done > 400 && charsets.len() >= 15);
}

#[test]
fn chosen_values() {
    let mut p = Profile::default();
    p.replace(tags::PATIENT_NAME, "Teaching^Fäll 1").unwrap();
    p.replace(tags::STUDY_DESCRIPTION, "Knee").unwrap();
    p.replace(tags::PATIENT_BIRTH_DATE, "19700101").unwrap();
    for (tag, value) in [
        (tags::PATIENT_BIRTH_DATE, "1970"),
        (tags::SOP_INSTANCE_UID, "1.2"),
        (tags::ROWS, "3"),
        (tags::PATIENT_IDENTITY_REMOVED, "NO"),
        (tags::ACCESSION_NUMBER, "12345678901234567"),
        (tags::PATIENT_ID, "a\\b"),
        (tags::PATIENT_ID, "a\nb"),
        (Tag(0x0009, 0x1001), "x"),
        (tags::REFERENCED_SERIES_SEQUENCE, "x"),
    ] {
        let error = p.replace(tag, value).unwrap_err().to_string();
        assert!(value.len() < 4 || !error.contains(value), "{error}");
    }
    p.retain_device_identity = true;
    let mut set = base_set();
    // Latin-1 text cannot stay in a UTF-8 file.
    put(
        &mut set,
        Element::text(tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 100"),
    );
    put(
        &mut set,
        Element::text(tags::MANUFACTURER, VR::LO, &b"M\xFCller"[..]),
    );
    data::sort(&mut set);
    let source = file(&set, "1.2.840.10008.1.2.1", Syntax::ExplicitLe, false);
    let (copy, _) = Session::new(p).deidentify_bytes(&source).unwrap();
    let (_, set, _) = parse(&copy);
    let text = |t| std::str::from_utf8(trim(find(&set, t).unwrap().bytes())).unwrap();
    assert_eq!(text(tags::SPECIFIC_CHARACTER_SET), "ISO_IR 192");
    assert_eq!(text(tags::PATIENT_NAME), "Teaching^Fäll 1");
    assert_eq!(text(tags::STUDY_DESCRIPTION), "Knee");
    assert_eq!(text(tags::PATIENT_BIRTH_DATE), "19700101");
    assert_eq!(text(tags::MANUFACTURER), "REMOVED");
    assert!(set.is_sorted_by(|a, b| a.tag < b.tag));
}

#[test]
fn overlays_only_when_asked() {
    let plane = Tag(0x6000, 0x3000);
    let mut set = base_set();
    set.push(Element::text(plane, VR::OW, [1, 2]));
    set.push(Element::text(Tag(0x6000, 0x4000), VR::LT, "Smith"));
    let source = file(&set, "1.2.840.10008.1.2.1", Syntax::ExplicitLe, false);
    let (copy, report) = Session::new(Profile::default())
        .deidentify_bytes(&source)
        .unwrap();
    assert!(!parse(&copy).1.iter().any(|e| e.tag.0 == 0x6000));
    assert!(report.warnings.is_empty());

    let keep = with(|p| p.keep_overlays = true);
    let (copy, report) = Session::new(keep).deidentify_bytes(&source).unwrap();
    let set = parse(&copy).1;
    assert_eq!(find(&set, plane).unwrap().bytes(), [1, 2]);
    assert!(find(&set, Tag(0x6000, 0x4000)).is_none());
    assert_eq!(report.warnings, [Warning::OverlaysKept]);
    // The copy does not claim the profile.
    assert!(find(&set, tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE).is_none());
    assert_eq!(
        find(&set, tags::PATIENT_IDENTITY_REMOVED).unwrap().bytes(),
        b"YES "
    );
}
