//! Structured reports, made up here.

mod common;

use common::*;
use viewer_dicom_core::*;

const COMPREHENSIVE: &str = "1.2.840.10008.5.1.4.1.1.88.33";
const KEY_OBJECTS: &str = "1.2.840.10008.5.1.4.1.1.88.59";

fn code(value: &str, scheme: &str, meaning: &str) -> Vec<DataSet> {
    let code = DataSet::default()
        .text(0x0008_0100, "SH", value)
        .text(0x0008_0102, "SH", scheme);
    vec![if meaning.is_empty() {
        code
    } else {
        code.text(0x0008_0104, "LO", meaning)
    }]
}

fn item(kind: &str, name: &str) -> DataSet {
    let set = DataSet::default()
        .text(0x0040_A010, "CS", "CONTAINS")
        .text(0x0040_A040, "CS", kind);
    if name.is_empty() {
        return set;
    }
    set.seq(0x0040_A043, code("1", "99TEST", name))
}

fn below(set: DataSet, items: Vec<DataSet>) -> DataSet {
    set.seq(0x0040_A730, items)
}

fn number(value: &str, unit: Vec<DataSet>) -> DataSet {
    let measured = DataSet::default()
        .text(0x0040_A30A, "DS", value)
        .seq(0x0040_08EA, unit);
    item("NUM", "Diameter").seq(0x0040_A300, vec![measured])
}

fn report(items: Vec<DataSet>) -> DataSet {
    let root = DataSet::default()
        .text(0x0008_0016, "UI", COMPREHENSIVE)
        .text(0x0008_0018, "UI", "2.25.1")
        .text(0x0008_0060, "CS", "SR")
        .text(0x0008_0023, "DA", "20260915")
        .text(0x0008_0033, "TM", "101500")
        .text(0x0040_A491, "CS", "COMPLETE")
        .text(0x0040_A493, "CS", "UNVERIFIED")
        .text(0x0040_A040, "CS", "CONTAINER")
        .seq(
            0x0040_A043,
            code("126000", "DCM", "Imaging Measurement Report"),
        );
    below(root, items)
}

fn read(set: &DataSet) -> Report {
    let file = DicomFile::from_bytes(set.file(EXPLICIT)).unwrap();
    Report::read(&file).expect("a report")
}

#[test]
fn a_report_is_lines_with_headings_values_and_links() {
    let image = DataSet::default()
        .text(0x0008_1150, "UI", "1.2.840.10008.5.1.4.1.1.2")
        .text(0x0008_1155, "UI", "2.25.77")
        .text(0x0008_1160, "IS", "2\\5");
    let image = item("IMAGE", "Source").seq(0x0008_1199, vec![image]);
    let findings = below(
        item("CONTAINER", "Findings"),
        vec![
            item("TEXT", "Finding").text(0x0040_A160, "UT", "Two lines\r\nof text"),
            below(
                number("12.50", code("mm", "UCUM", "millimeter")),
                vec![item("CODE", "Method").seq(0x0040_A168, code("77", "99TEST", "By hand"))],
            ),
            number("0.7", code("1", "UCUM", "no units")),
            number("0.8", code("1", "99TEST", "furlong")),
            item("NUM", "Volume").seq(0x0040_A301, code("114000", "DCM", "Not a number")),
            item("CODE", "Side").seq(0x0040_A168, code("7771", "99TEST", "")),
            image,
            item("PNAME", "Reader").text(0x0040_A123, "PN", "Example^Erika"),
            item("DATETIME", "Read at").text(0x0040_A120, "DT", "20260915101500"),
            item("SCOORD", "Outline").text(0x0070_0023, "CS", "POLYLINE"),
            item("STRANGE", ""),
        ],
    );
    let set = report(vec![
        findings,
        item("TEXT", "").text(0x0040_A160, "UT", "End"),
    ]);
    let found = read(&set);
    let wanted = "The file names no patient.\n\
                  \n\
                  Imaging Measurement Report\n\
                  Not verified\n\
                  Written on 2026-09-15 10:15:00\n\
                  \n\
                  Findings\n\
                  \x20 Finding: Two lines\n\
                  \x20 of text\n\
                  \x20 Diameter: 12.50 millimeter\n\
                  \x20   Method: By hand\n\
                  \x20 Diameter: 0.7\n\
                  \x20 Diameter: 0.8 furlong\n\
                  \x20 Volume: Not a number\n\
                  \x20 Side: 7771 (99TEST)\n\
                  \x20 Source: Image\n\
                  \x20 Reader: Example, Erika\n\
                  \x20 Read at: 2026-09-15 10:15:00\n\
                  \x20 Outline: Polyline\n\
                  \x20 Content of the kind STRANGE\n\
                  End\n";
    assert_eq!(found.text(false), wanted);
    assert_eq!(found.cut, None);
    assert_eq!(found.lines[0].kind, LineKind::Heading);
    let link = &found
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Link)
        .unwrap()
        .links[0];
    assert_eq!(link.sop_instance_uid, "2.25.77");
    assert_eq!(link.frames, [2, 5]);
}

#[test]
fn a_verified_report_says_by_whom() {
    let who = DataSet::default()
        .text(0x0040_A075, "PN", "Example^Max")
        .text(0x0040_A030, "DT", "20260916");
    let set = report(vec![])
        .text(0x0040_A493, "CS", "VERIFIED")
        .text(0x0040_A491, "CS", "PARTIAL")
        .seq(0x0040_A073, vec![who]);
    let found = read(&set);
    assert_eq!(found.open, ["Not complete"]);
    assert_eq!(found.state[0], "Verified by Example, Max on 2026-09-16");
    let open = |set: DataSet| read(&set).open;
    let preliminary = report(vec![]).text(0x0040_A496, "CS", "PRELIMINARY");
    assert_eq!(open(preliminary), ["Preliminary", "Not verified"]);
    let unknown = "The file does not say whether it is verified";
    assert_eq!(open(report(vec![]).text(0x0040_A493, "CS", "")), [unknown]);
    // Nobody verifies a selection of images.
    let key = report(vec![]).text(0x0040_A493, "CS", "");
    let key = key.text(0x0008_0016, "UI", KEY_OBJECTS);
    assert!(open(key).is_empty());
}

#[test]
fn a_text_begins_with_whose_it_is() {
    let set = report(vec![item("TEXT", "").text(
        0x0040_A160,
        "UT",
        "All is well",
    )])
    .text(0x0010_0010, "PN", "Example^Erika")
    .text(0x0010_0020, "LO", "EX-1")
    .text(0x0010_0030, "DA", "19600131")
    .text(0x0008_0020, "DA", "20260914");
    let found = read(&set);
    let begin = "Patient: Example, Erika, EX-1, born 1960-01-31\nStudy of 2026-09-14\n\nImaging";
    assert!(
        found.text(false).starts_with(begin),
        "{}",
        found.text(false)
    );
    let hidden = found.text(true);
    let begin = "The name is hidden. Names inside the document are not.\nStudy of 2026-09-14\n";
    assert!(hidden.starts_with(begin), "{hidden}");
    for part in ["Erika", "EX-1", "1960"] {
        assert!(!hidden.contains(part), "{hidden}");
    }
    assert!(!format!("{found:?}").contains("Erika"));

    // A birth date alone names nobody.
    let set = report(vec![]).text(0x0010_0030, "DA", "19600131");
    let found = read(&set);
    assert_eq!(found.whose.person(), None);
    assert!(found.text(true).starts_with("The file names no patient.\n"));
    let set = report(vec![]).text(0x0010_0020, "LO", "EX-1");
    assert_eq!(read(&set).whose.person().unwrap(), "No name, EX-1");
}

/// The rest is left out and it is said, and nothing takes long.
#[test]
fn a_report_has_an_end() {
    let mut deep = item("TEXT", "Lowest").text(0x0040_A160, "UT", "x");
    for _ in 0..40 {
        deep = below(item("CONTAINER", "Level"), vec![deep]);
    }
    let found = read(&report(vec![deep]));
    assert_eq!(found.lines.len(), 24);
    assert_eq!(found.cut, Some("too many headings inside each other"));
    assert!(
        found.text(false).ends_with(
            "The rest of the document is left out: too many headings inside each other.\n"
        )
    );

    let many = vec![item("TEXT", "").text(0x0040_A160, "UT", "x"); 20_001];
    let found = read(&report(many));
    assert_eq!(found.lines.len(), 20_000);
    assert_eq!(found.cut, Some("too many lines"));

    let long = "\u{e4}".repeat(1 << 20);
    let all = vec![item("TEXT", "").text(0x0040_A160, "UT", &long); 3];
    let set = report(all).text(0x0008_0005, "CS", "ISO_IR 192");
    let found = read(&set);
    assert_eq!(found.cut, Some("too much text"));
    let bytes: usize = found.lines.iter().map(|l| l.value.len()).sum();
    assert!(bytes <= 4 << 20 && bytes > (4 << 20) - 100, "{bytes}");
}

#[test]
fn images_and_empty_files_are_no_reports() {
    let image = gray16(1, 1, 16, false).put(0x7FE0_0010, "OW", words(&[0]));
    let file = DicomFile::from_bytes(image.file(EXPLICIT)).unwrap();
    assert_eq!(Report::read(&file), None);
    // A report by its class without any content.
    let set = DataSet::default().text(0x0008_0016, "UI", COMPREHENSIVE);
    let found = read(&set);
    assert_eq!(found.title, "Structured Report");
    assert!(found.lines.is_empty());
}
