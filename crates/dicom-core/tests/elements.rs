//! The list of all elements, against files whose content is known.

mod common;

use common::{BIG_ENDIAN, DEFLATED, DataSet, EXPLICIT, IMPLICIT, JPEG_BASELINE, Value};
use viewer_dicom_core::{Element, ElementKind as Kind, Elements, MAX_ROWS};

fn sample() -> DataSet {
    let code = |value: &str| DataSet::default().text(0x0008_0100, "SH", value);
    let inner = code("INNER").seq(0x0040_A730, vec![code("DEEP")]);
    DataSet::default()
        .text(0x0008_0005, "CS", "ISO_IR 100")
        .put(0x0010_0010, "PN", Value::Raw(vec![]))
        .text(0x0008_0060, "CS", "CT")
        .seq(0x0008_1140, vec![code("ONE"), inner])
        .text(0x0009_0010, "LO", "MAKER 1.0")
        .text(0x0009_1001, "LO", "own")
        .us(0x0028_0010, 512)
        .put(0x0028_0030, "DS", Value::Text("0.5\\0.25".into()))
        .put(0x7FE0_0010, "OW", Value::Bytes(vec![7; 5000]))
}

fn read(bytes: Vec<u8>) -> Elements {
    Elements::from_bytes(bytes, &|| false).unwrap()
}

fn find(all: &Elements, tag: (u16, u16)) -> (usize, &Element) {
    let mut rows = all.rows.iter().enumerate();
    rows.find(|(_, r)| r.tag == tag).expect("the element")
}

#[test]
fn every_encoding_gives_the_same_lines() {
    for syntax in [EXPLICIT, IMPLICIT, BIG_ENDIAN, DEFLATED] {
        let all = read(sample().file(syntax));
        assert_eq!(all.faults, [], "{syntax}");
        assert_eq!(all.transfer_syntax, syntax);
        let text = |tag| find(&all, tag).1.text.to_string();
        assert_eq!(text((0x0008, 0x0060)), "CT");
        assert_eq!(text((0x0028, 0x0010)), "512", "{syntax}");
        assert_eq!(text((0x0028, 0x0030)), "0.5\\0.25");
        assert_eq!(find(&all, (0x0028, 0x0030)).1.name(), "PixelSpacing");
        assert_eq!(find(&all, (0x0009, 0x0010)).1.name(), "PrivateCreator");
        let private = find(&all, (0x0009, 0x1001)).1;
        assert_eq!(
            (private.name().as_ref(), &*private.text),
            ("Private (MAKER 1.0)", "own")
        );
        let (at, sequence) = find(&all, (0x0008, 0x1140));
        assert_eq!(
            (sequence.kind, &*sequence.text),
            (Kind::Sequence, "2 items")
        );
        let below: Vec<_> = all.rows[at + 1..sequence.end as usize]
            .iter()
            .map(|r| (r.depth, r.kind, r.text.to_string()))
            .collect();
        let row = |depth, kind, text: &str| (depth, kind, text.to_owned());
        assert_eq!(
            below,
            [
                row(1, Kind::Item(1), ""),
                row(2, Kind::Value, "ONE"),
                row(1, Kind::Item(2), ""),
                row(2, Kind::Value, "INNER"),
                row(2, Kind::Sequence, "1 item"),
                row(3, Kind::Item(1), ""),
                row(4, Kind::Value, "DEEP"),
            ]
        );
        assert_eq!(all.parent(at + 7), Some(at + 6));
        assert_eq!(all.parent(at), None);
        // Pixels are not all kept, but their beginning can be asked for.
        let (at, pixels) = find(&all, (0x7FE0, 0x0010));
        assert!(pixels.is_cut && pixels.len == Some(5000));
        assert!(pixels.text.starts_with("07 07"));
        assert!(!all.value(at, 100).unwrap().1);
    }
}

#[test]
fn long_values_are_shortened_and_can_be_read_whole() {
    let long = "abcdefgh".repeat(1000);
    let all = read(
        DataSet::default()
            .text(0x0040_A160, "UT", &long)
            .file(EXPLICIT),
    );
    let (at, row) = find(&all, (0x0040, 0xA160));
    assert!(row.is_cut && row.text.len() == 1024 && long.starts_with(&*row.text));
    assert_eq!(all.value(at, 1 << 20).unwrap(), (long, true));
}

#[test]
fn letters_are_those_of_the_character_set() {
    let name = |set: &str, bytes: &[u8]| {
        let file = DataSet::default().text(0x0008_0005, "CS", set).put(
            0x0010_0010,
            "PN",
            Value::Bytes(bytes.to_vec()),
        );
        find(&read(file.file(EXPLICIT)), (0x0010, 0x0010))
            .1
            .text
            .to_string()
    };
    assert_eq!(name("ISO_IR 100", b"M\xFCller"), "M\u{fc}ller");
    assert_eq!(name("ISO_IR 192", "M\u{fc}ller".as_bytes()), "M\u{fc}ller");
    assert_eq!(name("ISO_IR 144", b"\xBB\xEE"), "\u{41b}\u{44e}");
}

#[test]
fn fragments_are_listed() {
    let file = sample().fragments(vec![0, 10], vec![vec![1; 4], vec![2; 6]]);
    let all = read(file.file(JPEG_BASELINE));
    assert_eq!(all.faults, []);
    let (at, pixels) = find(&all, (0x7FE0, 0x0010));
    assert_eq!(&*pixels.text, "2 fragments");
    let kinds: Vec<_> = all.rows[at + 1..].iter().map(|r| r.kind).collect();
    let wanted = [Kind::Fragment(0), Kind::Fragment(1), Kind::Fragment(2)];
    assert_eq!(kinds, wanted);
    assert_eq!(&*all.rows[at + 2].text, "01 01 01 01");
}

#[test]
fn a_damaged_file_shows_what_is_there_and_says_the_rest() {
    let whole = sample().file(EXPLICIT);
    // Without the last pixels.
    let all = read(whole[..whole.len() - 1000].to_vec());
    let (at, _) = find(&all, (0x7FE0, 0x0010));
    assert_eq!(all.faults.len(), 1);
    assert_eq!(all.faults[0].row, Some(at));
    assert!(
        all.faults[0].text.contains("damaged"),
        "{}",
        all.faults[0].text
    );
    // An item that is longer than its sequence. The elements behind it are there.
    let mut bytes = vec![0x08, 0, 0x40, 0x11, b'S', b'Q', 0, 0, 16, 0, 0, 0];
    bytes.extend([0xFE, 0xFF, 0x00, 0xE0, 200, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
    let file = DataSet::default()
        .put(0x0008_1140, "SQ", Value::Raw(bytes))
        .text(0x0010_0020, "LO", "ID");
    let all = read(file.file(EXPLICIT));
    assert_eq!(&*find(&all, (0x0010, 0x0020)).1.text, "ID");
    assert_eq!(all.faults[0].row, Some(find(&all, (0x0008, 0x1140)).0));
    assert!(Elements::from_bytes(vec![1; 500], &|| false).is_err());
    // Every length ends in an answer.
    for len in 0..whole.len().min(1500) {
        let _ = Elements::from_bytes(whole[..len].to_vec(), &|| false);
    }
}

#[test]
fn very_many_elements_end_with_a_word_and_reading_can_be_stopped() {
    let mut many = Vec::new();
    for _ in 0..MAX_ROWS + 10 {
        many.extend([0x10, 0, 0x20, 0, b'L', b'O', 0, 0]);
    }
    let file = DataSet::default().put(0x0010_0020, "LO", Value::Raw(many));
    let bytes = file.file(EXPLICIT);
    let all = read(bytes.clone());
    assert_eq!(all.rows.len(), MAX_ROWS);
    assert_eq!(all.faults.len(), 1);
    assert!(all.faults[0].text.contains("not shown"));
    let stopped = Elements::from_bytes(bytes, &|| true).err().unwrap();
    assert!(matches!(
        stopped,
        viewer_dicom_core::DicomError::Io(e) if e.kind() == std::io::ErrorKind::Interrupted
    ));
}
