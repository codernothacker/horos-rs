//! Objects that are made anew for the copies.

use viewer_deid::{Dates, Error, Profile, Session, Tag};

const EXPLICIT: &str = "1.2.840.10008.1.2.1";
const REPORT: &str = "1.2.840.10008.5.1.4.1.1.88.33";
const TEXT_VALUE: Tag = Tag(0x0040, 0xA160);

fn element(out: &mut Vec<u8>, (group, element): (u16, u16), vr: &str, value: &[u8]) {
    let odd = value.len() % 2;
    let pad = if vr == "UI" { 0 } else { b' ' };
    out.extend(group.to_le_bytes());
    out.extend(element.to_le_bytes());
    out.extend(vr.as_bytes());
    let len = value.len() + odd;
    if matches!(vr, "OB" | "UT" | "SQ") {
        out.extend([0; 2]);
        out.extend((len as u32).to_le_bytes());
    } else {
        out.extend((len as u16).to_le_bytes());
    }
    out.extend(value);
    out.extend(&[pad][..odd]);
}

fn file(set: &[((u16, u16), &str, &[u8])]) -> Vec<u8> {
    let mut meta = Vec::new();
    element(&mut meta, (2, 0x10), "UI", EXPLICIT.as_bytes());
    let mut out = [&[0; 128][..], b"DICM"].concat();
    let len = (meta.len() as u32).to_le_bytes();
    element(&mut out, (2, 0), "UL", &len);
    out.extend(meta);
    for (tag, vr, value) in set {
        element(&mut out, *tag, vr, value);
    }
    out
}

fn image(name: &[u8], charset: &[u8]) -> Vec<u8> {
    file(&[
        ((0x0008, 0x0005), "CS", charset),
        ((0x0008, 0x0016), "UI", b"1.2.840.10008.5.1.4.1.1.2"),
        ((0x0008, 0x0018), "UI", b"1.2.3.4"),
        ((0x0008, 0x0020), "DA", b"20200229"),
        ((0x0010, 0x0010), "PN", name),
        ((0x0010, 0x0020), "LO", b"4711-X"),
        ((0x0010, 0x0030), "DA", b"19610304"),
        ((0x0020, 0x000D), "UI", b"1.2.3"),
    ])
}

/// With a text in a sequence.
fn report(patient: &str, text: &str) -> Vec<u8> {
    let mut inner = Vec::new();
    element(&mut inner, (0x0040, 0xA160), "UT", text.as_bytes());
    let mut item = vec![0xFE, 0xFF, 0x00, 0xE0];
    item.extend((inner.len() as u32).to_le_bytes());
    item.extend(inner);
    file(&[
        ((0x0008, 0x0005), "CS", b"ISO_IR 192"),
        ((0x0008, 0x0016), "UI", REPORT.as_bytes()),
        ((0x0008, 0x0018), "UI", b"2.25.77"),
        ((0x0010, 0x0010), "PN", patient.as_bytes()),
        ((0x0010, 0x0020), "LO", patient.as_bytes()),
        ((0x0040, 0xA730), "SQ", &item),
    ])
}

#[test]
fn names_are_found_in_any_encoding_and_case() {
    let mut session = Session::new(Profile::default());
    // The image is in Latin-1, and the text in UTF-8.
    let latin = image(b"M\xDCLLER^\xC9lodie^A", b"ISO_IR 100");
    let mut identity = session.identity(&latin).unwrap();
    for text in [
        "m\u{fc}ller",
        "bei M\u{fc}llers",
        "(\u{e9}LODIE)",
        "Nr. 4711-x",
        "geb. 04.03.1961",
        "19610304",
    ] {
        assert!(identity.is_in(text), "{text}");
    }
    for text in ["", "ROI 1", "Milz", "A", "a 4711", "1961"] {
        assert!(!identity.is_in(text), "{text}");
    }
    // Short names, and scripts without spaces.
    assert!(!identity.is_in("Li") && !identity.is_in("\u{738b}"));
    identity
        .add(&image("Li^Bo=\u{738b}^\u{6ce2}".as_bytes(), b"ISO_IR 192"))
        .unwrap();
    assert!(identity.is_in("Herr LI, links") && identity.is_in("\u{524d}\u{738b}"));
    assert!(!identity.is_in("Links") && !identity.is_in("Bogen"));
    assert_eq!(format!("{identity:?}"), "Identity(..)");
    assert!(identity.add(b"no file").is_err());
}

#[test]
fn a_new_object_is_searched_like_a_copy() {
    let mut session = Session::new(Profile::default());
    let source = image(b"Musterfrau^Erika", b"");
    let (copy, _) = session.deidentify_bytes(&source).unwrap();
    let at = copy.windows(5).position(|w| w == b"DEID-").unwrap();
    let pseudonym = String::from_utf8(copy[at..at + 15].to_vec()).unwrap();
    let identity = session.identity(&source).unwrap();
    let no = |_: Tag, _: &[u8]| false;

    let good = report(&pseudonym, "left lung");
    let (sealed, of) = session.seal(&good, &identity, &no).unwrap();
    assert_eq!(
        (of.sop_class_uid.as_str(), of.sop_instance_uid.as_str()),
        (REPORT, "2.25.77")
    );
    let has = |file: &[u8], text: &str| file.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(has(&sealed, "left lung") && has(&sealed, "Basic Application Confidentiality"));

    // In the text, or as the patient of a file that was not made from copies.
    let left = |file: &[u8], own: &dyn Fn(Tag, &[u8]) -> bool| match session
        .seal(file, &identity, own)
        .map(drop)
    {
        Err(Error::IdentityLeft { tag }) => Some(tag),
        Ok(()) => None,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(left(&report(&pseudonym, "of ERIKA"), &no), Some(TEXT_VALUE));
    let patient = report("Musterfrau^Erika", "");
    assert_eq!(left(&patient, &no), Some(Tag(0x0010, 0x0010)));
    // Only what the maker answers for is passed over, and never the patient.
    let own = |tag: Tag, value: &[u8]| tag == TEXT_VALUE && value == b"of ERIKA";
    assert_eq!(left(&report(&pseudonym, "of ERIKA"), &own), None);
    assert_eq!(
        left(&report(&pseudonym, "for ERIKA"), &own),
        Some(TEXT_VALUE)
    );
    assert!(session.seal(b"no file", &identity, &no).is_err());
}

#[test]
fn uids_and_dates_are_those_of_the_copies() {
    let source = image(b"Musterfrau^Erika", b"");
    let session = |dates, retain_uids| {
        let mut profile = Profile::default();
        profile.dates = dates;
        profile.retain_uids = retain_uids;
        Session::new(profile)
    };
    let mut remove = session(Dates::Remove, false);
    let (_, report) = remove.deidentify_bytes(&source).unwrap();
    assert_eq!(remove.uid("1.2.3.4").unwrap(), report.sop_instance_uid);
    assert_ne!(remove.uid("1.2.3.5").unwrap(), "1.2.3.5");
    let identity = remove.identity(&source).unwrap();
    let dummy = ["19000101", "000000"];
    assert_eq!(remove.date_and_time(&identity, "20200301", "101112"), dummy);

    let mut keep = session(Dates::Keep, true);
    assert_eq!(keep.uid("1.2.3.4").unwrap(), "1.2.3.4");
    let identity = keep.identity(&source).unwrap();
    let kept = keep.date_and_time(&identity, "20200301", "101112");
    assert_eq!(kept, ["20200301", "101112"]);
    assert_eq!(keep.date_and_time(&identity, "Erika", "101112"), dummy);

    // By as many days as the study.
    let mut shift = session(Dates::Shift, false);
    let (copy, _) = shift.deidentify_bytes(&source).unwrap();
    let identity = shift.identity(&source).unwrap();
    let [date, time] = shift.date_and_time(&identity, "20200229", "101112");
    assert!(copy.windows(8).any(|w| w == date.as_bytes()));
    assert!(date.as_str() < "20200229" && time == "101112");
}
