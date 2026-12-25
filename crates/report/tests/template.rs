//! Templates of people and programs, and hostile ones. Everything is made up.

use std::io::{Cursor, Read, Write};

use viewer_report::*;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

mod common;
use common::{keep, study};

const KIND: &str = "application/vnd.oasis.opendocument.text";
const SPACES: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
    xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" \
    xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
    xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" \
    xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" \
    xmlns:script=\"urn:oasis:names:tc:opendocument:xmlns:script:1.0\" \
    xmlns:form=\"urn:oasis:names:tc:opendocument:xmlns:form:1.0\" \
    xmlns:xlink=\"http://www.w3.org/1999/xlink\"";

fn content(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><office:document-content {SPACES} \
         office:version=\"1.2\"><office:automatic-styles/><office:body><office:text>{body}\
         </office:text></office:body></office:document-content>"
    )
}

fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn odt(body: &str) -> Vec<u8> {
    pack(&[
        ("mimetype", KIND.as_bytes()),
        ("content.xml", content(body).as_bytes()),
    ])
}

fn entry(odt: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut zip = ZipArchive::new(Cursor::new(odt)).unwrap();
    let mut out = Vec::new();
    zip.by_name(name).ok()?.read_to_end(&mut out).unwrap();
    Some(out)
}

fn xml(odt: &[u8]) -> String {
    String::from_utf8(entry(odt, "content.xml").unwrap()).unwrap()
}

fn names(odt: &[u8]) -> Vec<String> {
    let zip = ZipArchive::new(Cursor::new(odt)).unwrap();
    zip.file_names().map(|n| n.unwrap().into_owned()).collect()
}

fn is_paragraph(name: &[u8]) -> bool {
    [&b"text:p"[..], b"text:h"].contains(&name)
}

/// What a reader sees: one line for each paragraph.
fn text(odt: &[u8]) -> Vec<String> {
    let source = xml(odt);
    let mut reader = quick_xml::Reader::from_str(&source);
    let mut out = vec![String::new()];
    // White space between paragraphs is not shown.
    let mut inside = 0;
    loop {
        use quick_xml::events::Event;
        let more = match reader.read_event().unwrap() {
            Event::Start(e) if is_paragraph(e.name().as_ref()) => {
                inside += 1;
                continue;
            }
            Event::End(e) if is_paragraph(e.name().as_ref()) => {
                inside -= 1;
                out.push(String::new());
                continue;
            }
            Event::Text(t) => t.decode().unwrap().into_owned(),
            Event::GeneralRef(r) => {
                let r = format!("&{};", r.decode().unwrap());
                quick_xml::escape::unescape(&r).unwrap().into_owned()
            }
            Event::Empty(e) if e.name().as_ref() == b"text:s" => " ".into(),
            Event::Empty(e) if e.name().as_ref() == b"text:line-break" => "\n".into(),
            Event::Eof => break,
            _ => continue,
        };
        if inside > 0 {
            out.last_mut().unwrap().push_str(&more);
        }
    }
    out.pop();
    out
}

fn with(fields: &[(&str, &str)]) -> Content<'static> {
    let fields = fields
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
    Content {
        fields: fields.collect(),
        ..Content::default()
    }
}

/// A PNG of this size. Only its start and end are looked at.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out.extend(b"\x08\0\0\0\0....\0\0\0\0IEND\xaeB`\x82");
    out
}

#[test]
fn fields_in_all_places_and_scripts() {
    let content = with(&[
        ("name", "Müller & Söhne <x> \"«patientID»\" 山田 太郎"),
        ("patientID", "محمد 42"),
        ("empty", ""),
        ("lines", "one\r\n  two\u{0}\u{b}"),
    ]);
    let cases = [
        // Plain, twice, and as Horos' own templates have it.
        ("<text:p>a «name» b «name»</text:p>", "a N b N"),
        (
            "<text:p>&#xAB;name&#xBB;, &#171;patientID&#187;</text:p>",
            "N, I",
        ),
        // Cut into pieces by the editor.
        (
            "<text:p>«<text:span text:style-name=\"T1\">na</text:span><text:span>me</text:span>»!</text:p>",
            "N!",
        ),
        (
            "<text:p>«na<text:bookmark text:name=\"x\"/>me<text:soft-page-break/>»«patient\nid»</text:p>",
            "N«patient\nid»",
        ),
        (
            "<text:p>«<text:s/>name <text:s text:c=\"3\"/>»</text:p>",
            "N",
        ),
        ("<text:p>«<![CDATA[name]]><!-- x -->»</text:p>", "N"),
        // No fields.
        ("<text:p>«name</text:p><text:p>»</text:p>", "«name|»"),
        (
            "<text:p>«name<text:tab/>»  »«  «»</text:p>",
            "«name»  »«  «»",
        ),
        // The inner one of two.
        ("<text:p>««name»</text:p>", "«N"),
        ("<text:p>[«empty»]«lines»</text:p>", "[]one\n  two"),
        ("<text:h text:outline-level=\"1\">«name»</text:h>", "N"),
        (
            "<table:table><table:table-column/><table:table-row><table:table-cell><text:p>«name»\
             </text:p></table:table-cell></table:table-row></table:table>",
            "N",
        ),
        (
            "<text:list><text:list-item><text:p>«name»</text:p></text:list-item></text:list>",
            "N",
        ),
        // A text box in the middle of a field's paragraph.
        (
            "<text:p>«na<draw:frame><draw:text-box><text:p>«patientID»</text:p></draw:text-box>\
             </draw:frame>me»</text:p>",
            "NI|",
        ),
    ];
    for (body, expected) in cases {
        let filled = fill(&odt(body), &content).unwrap();
        // In one pass, because a value looks like a field too.
        let expected = expected.chars().map(|c| match c {
            'N' => content.fields["name"].clone(),
            'I' => content.fields["patientID"].clone(),
            c => c.into(),
        });
        let expected: String = expected.collect();
        assert_eq!(text(&filled.odt).join("|"), expected, "{body}");
        assert_eq!(filled.removed, [], "{body}");
    }
}

#[test]
fn unknown_fields_stay_and_missing_ones_are_told() {
    let body = "<text:p>«name» «nonsense» «Name» «DICOM_FIELD:Nonsense»</text:p>\
                <text:p>«measurements»«keyImages»«empty»</text:p>";
    let filled = fill(&odt(body), &with(&[("name", "A"), ("empty", " ")])).unwrap();
    let lines = text(&filled.odt);
    assert_eq!(lines, ["A «nonsense» «Name» «DICOM_FIELD:Nonsense»", ""]);
    assert_eq!(filled.unknown, ["DICOM_FIELD:Nonsense", "Name", "nonsense"]);
    assert_eq!(filled.missing, ["empty", "keyImages", "measurements"]);
}

#[test]
fn values_of_a_study() {
    let file = study();
    let fields = study_fields(
        &file,
        24,
        Day::new(2026, 12, 24).unwrap(),
        DateFormat::default(),
    );
    let is = |name: &str| fields[name].clone();
    assert_eq!(fields.len(), FIELDS.len());
    assert_eq!(is("name"), "Example, Ann");
    assert_eq!(is("performingPhysician"), "One, A; Two, B");
    assert_eq!([is("date"), is("today")], ["2026-07-02", "2026-12-24"]);
    assert_eq!(
        [is("longtoday"), is("numberOfImages")],
        ["24 December 2026", "24"]
    );
    assert_eq!([is("dateOfBirth"), is("accessionNumber")], ["", ""]);

    let content = Content {
        fields,
        file: Some(&file),
        ..Content::default()
    };
    let body = "<text:p>«DICOM_FIELD:PatientID»|«DICOM_FIELD: Patients Name»|\
        «DICOM_FIELD:0008,0090»|«DICOM_FIELD:<text:span>Procedure</text:span>CodeSequence:CodeMeaning»|\
        «DICOM_FIELD:ProcedureCodeSequence»|«DICOM_FIELD:PatientSize»</text:p>";
    let filled = fill(&odt(body), &content).unwrap();
    assert_eq!(
        text(&filled.odt),
        ["EX-1|Example, Ann|Weiß, Eva Dr|Thorax &||"]
    );
    assert_eq!(
        filled.missing,
        [
            "DICOM_FIELD:PatientSize",
            "DICOM_FIELD:ProcedureCodeSequence"
        ]
    );
    // Nothing of the patient is in what a log may hold.
    assert!(!format!("{filled:?}").contains("Example"));
}

fn full<'a>() -> Content<'a> {
    Content {
        measurements: Table {
            columns: vec!["Name".into(), "Value".into()],
            rows: vec![vec!["A < B".into(), "12.5 mm".into()], vec!["C".into()]],
        },
        key_images: vec![
            KeyImage {
                png: png(1024, 512),
                caption: "Slice 3 & 4".into(),
            },
            KeyImage {
                png: png(10, 4000),
                caption: String::new(),
            },
        ],
        ..Content::default()
    }
}

#[test]
fn table_and_images_are_placed() {
    let table = "<table:table ";
    let after = |xml: &str, first: &str, second: &str| {
        let (a, b) = (xml.find(first).unwrap(), xml.find(second).unwrap());
        assert!(a < b, "{first} before {second}: {xml}");
    };
    let filled = fill(
        &odt("<text:p>Sizes: «measurements».</text:p><text:p>End «keyImages»</text:p>"),
        &full(),
    )
    .unwrap();
    assert_eq!(filled.missing.len() + filled.unknown.len(), 0);
    let source = xml(&filled.odt);
    after(&source, "Sizes: .</text:p>", table);
    after(&source, "</table:table>", "End ");
    after(&source, "End </text:p>", "key-image-1.png");
    after(&source, "Slice 3 &amp; 4", "key-image-2.png");
    // 1024 x 512 is made smaller, and the high one narrow.
    assert!(source.contains("svg:width=\"12.00cm\" svg:height=\"6.00cm\""));
    assert!(source.contains("svg:width=\"0.10cm\" svg:height=\"10.00cm\""));
    // The styles of the table are there once, and every row has all its cells.
    let count = |what: &str| source.matches(what).count();
    assert_eq!(count(" style:name=\"ViewerReportCell\""), 1);
    assert_eq!(count("table:style-name=\"ViewerReportCell\""), 3 * 2);
    assert_eq!(
        text(&filled.odt)[1..7],
        ["Name", "Value", "A < B", "12.5 mm", "C", ""]
    );
    assert_eq!(
        entry(&filled.odt, "Pictures/key-image-1.png").unwrap(),
        png(1024, 512)
    );
    let manifest = entry(&filled.odt, "META-INF/manifest.xml").unwrap();
    let manifest = String::from_utf8(manifest).unwrap();
    for name in names(&filled.odt) {
        let own = ["mimetype", "META-INF/manifest.xml"].contains(&&*name);
        assert_eq!(manifest.contains(&format!("\"{name}\"")), !own, "{name}");
    }

    // A list cannot hold a table, so it comes after the whole list.
    let list = "<text:list><text:list-item><text:p>«measurements»</text:p>\
        <text:list><text:list-item><text:p>x</text:p></text:list-item></text:list>\
        </text:list-item></text:list><text:p>end</text:p>";
    let source = xml(&fill(&odt(list), &full()).unwrap().odt);
    assert!(source.contains(&format!("</text:list>{table}")), "{source}");
    // In a cell it stays in the cell.
    let cell = "<table:table><table:table-column/><table:table-row><table:table-cell>\
        <text:p>«measurements»</text:p></table:table-cell></table:table-row></table:table>";
    let source = xml(&fill(&odt(cell), &full()).unwrap().odt);
    assert!(
        source.contains("</table:table></table:table-cell>"),
        "{source}"
    );
    // A comment can hold only text. The field stays there.
    let comment =
        "<text:p>a<office:annotation><text:p>«keyImages»</text:p></office:annotation></text:p>";
    let filled = fill(&odt(comment), &full()).unwrap();
    assert_eq!(filled.unknown, [KEY_IMAGES]);
    assert!(!names(&filled.odt).iter().any(|n| n.starts_with("Pictures")));

    let mut wrong = full();
    wrong.key_images[1].png = b"GIF89a".to_vec();
    let refused = fill(&odt("<text:p/>"), &wrong).unwrap_err();
    assert!(matches!(refused, Error::NotPng(2)));
}

#[test]
fn headers_are_filled_too() {
    let styles = format!(
        "<office:document-styles {SPACES}><office:master-styles><style:master-page \
         style:name=\"Standard\"><style:header><text:p>«name»</text:p></style:header>\
         </style:master-page></office:master-styles></office:document-styles>"
    );
    let template = pack(&[
        ("mimetype", KIND.as_bytes()),
        ("content.xml", content("<text:p/>").as_bytes()),
        ("styles.xml", styles.as_bytes()),
    ]);
    let filled = fill(&template, &with(&[("name", "Ann")])).unwrap();
    let styles = String::from_utf8(entry(&filled.odt, "styles.xml").unwrap()).unwrap();
    assert!(styles.contains("<text:p>Ann</text:p>"), "{styles}");
}

#[test]
fn our_own_template_has_only_fields_that_exist() {
    let template = default_template().unwrap();
    // A program knows the kind of the file by its first bytes.
    assert_eq!(&template[30..38], b"mimetype");
    assert_eq!(&template[38..38 + KIND.len()], KIND.as_bytes());
    let file = study();
    let mut content = full();
    content.fields = study_fields(
        &file,
        24,
        Day::new(2026, 12, 24).unwrap(),
        DateFormat::default(),
    );
    let filled = fill(&template, &content).unwrap();
    assert_eq!(filled.unknown, [""; 0]);
    assert_eq!(filled.removed, []);
    assert_eq!(
        filled.missing,
        [
            "accessionNumber",
            "dateOfBirth",
            "institutionName",
            "patientSex",
        ]
    );
    let lines = text(&filled.odt);
    for expected in ["Example, Ann", "EX-1", "A < B", "24 December 2026"] {
        assert!(lines.iter().any(|l| l == expected), "{expected}: {lines:?}");
    }
    assert!(!xml(&filled.odt).contains('«'));
    // For looking at it, and for other programs.
    content.key_images[0].png = common::picture();
    content.key_images.truncate(1);
    let filled = fill(&template, &content).unwrap();
    keep("template.odt", &template);
    keep("report.odt", &filled.odt);
}

#[test]
fn active_and_foreign_content_is_left_out() {
    let body = "<office:forms><form:form form:name=\"f\"/></office:forms>\
        <text:p>a<text:a xlink:href=\"file:///C:/x.exe\">l<text:span>i</text:span>nk</text:a>\
        <text:a xlink:href=\"https://example.com\">web</text:a>\
        <text:a xlink:href=\"  JavaScript:x\">js</text:a></text:p>\
        <text:p><draw:frame><draw:image xlink:href=\"https://example.com/t.png\"/></draw:frame>\
        <draw:frame><draw:image xlink:href=\"Pictures/a.png\"/></draw:frame>\
        <draw:frame><draw:image xlink:href=\"../../secret.png\"/></draw:frame>\
        <draw:frame><draw:object xlink:href=\"./Object 1\"/></draw:frame></text:p>\
        <text:p><text:execute-macro text:name=\"m\"><office:event-listeners>\
        <script:event-listener script:event-name=\"dom:click\" xlink:href=\"vnd.sun.star.script:x\"/>\
        </office:event-listeners>run</text:execute-macro>end</text:p>\
        <text:section><text:section-source xlink:href=\"file:///etc/passwd\"/><text:p>s</text:p></text:section>";
    let source = content(body).replacen(
        "<office:automatic-styles/>",
        "<office:scripts><office:script script:language=\"Basic\">x</office:script></office:scripts>\
         <office:automatic-styles/>",
        1,
    );
    let template = pack(&[
        ("mimetype", KIND.as_bytes()),
        ("content.xml", source.as_bytes()),
        ("Pictures/a.png", &png(1, 1)),
        ("Pictures/b.png", b"MZ no picture"),
        ("Pictures/../../c.png", &png(1, 1)),
        ("Basic/Standard/Module1.xml", b"<x/>"),
        ("Object 1/content.xml", b"<x/>"),
        ("run.exe", b"MZ"),
        ("Thumbnails/thumbnail.png", b"x"),
    ]);
    let filled = fill(&template, &Content::default()).unwrap();
    use Removed::*;
    assert_eq!(
        filled.removed,
        [Macros, Objects, LinkedFiles, Links, OtherFiles]
    );
    let mut kept = names(&filled.odt);
    kept.sort();
    let expected = [
        "META-INF/manifest.xml",
        "Pictures/a.png",
        "content.xml",
        "mimetype",
    ];
    assert_eq!(kept, expected);
    let source = xml(&filled.odt);
    for gone in [
        "file:",
        "avaScript",
        "t.png",
        "secret",
        "Object",
        "script",
        "form:form",
        "Basic",
        "passwd",
    ] {
        let body = &source[source.find("<office:automatic-styles").unwrap()..];
        assert!(!body.contains(gone), "{gone}: {body}");
    }
    assert!(source.contains("xlink:href=\"https://example.com\">web<"));
    assert_eq!(text(&filled.odt), ["alinkwebjs", "", "end", "s"]);
}

#[test]
fn broken_and_hostile_files_are_refused() {
    let no = Content::default();
    let kind = |bytes: &[u8]| fill(bytes, &no).unwrap_err().to_string();
    let good = odt("<text:p>«name»</text:p>");
    assert!(kind(b"").contains("not an OpenDocument"));
    assert!(kind(b"PK\x03\x04 nothing").contains("not an OpenDocument"));
    assert!(kind(&pack(&[("content.xml", b"<a/>")])).contains("not an OpenDocument"));
    let sheet: &[u8] = b"application/vnd.oasis.opendocument.spreadsheet";
    assert!(kind(&pack(&[("mimetype", sheet)])).contains("not an OpenDocument"));

    let with = |xml: &str| {
        pack(&[
            ("mimetype", KIND.as_bytes()),
            ("content.xml", xml.as_bytes()),
        ])
    };
    let entity = content("<text:p>&x;</text:p>");
    let bomb = entity.replacen(
        "<office:document-content",
        "<!DOCTYPE x [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><office:document-content",
        1,
    );
    assert!(kind(&with(&bomb)).contains("document type"));
    assert!(kind(&with(&entity)).contains("means nothing"));
    let whole = content("<text:p>x</text:p>");
    for cut in [
        "<a>",
        "<a></b>",
        "<a/><b/>",
        "x",
        "",
        &whole[..whole.len() - 9],
    ] {
        assert!(kind(&with(cut)).contains("damaged"), "{cut}");
    }
    assert!(kind(&with("<x:a/>")).contains("damaged"));
    let deep = content(&("<text:span>".repeat(300) + &"</text:span>".repeat(300)));
    assert!(kind(&with(&deep)).contains("too large"));

    // Small in the file and large outside of it.
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let packed = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("mimetype", packed).unwrap();
    zip.write_all(KIND.as_bytes()).unwrap();
    zip.start_file("content.xml", packed).unwrap();
    zip.write_all(&vec![b' '; 33 << 20]).unwrap();
    let large = zip.finish().unwrap().into_inner();
    assert!(large.len() < 1 << 20);
    assert!(kind(&large).contains("too large"));
    let many: Vec<_> = (0..2001).map(|i| i.to_string()).collect();
    let many: Vec<_> = many.iter().map(|n| (n.as_str(), &b""[..])).collect();
    assert!(kind(&pack(&many)).contains("too large"));
    let manifest = b"<m xmlns:x=\"y\"><x:encryption-data/></m>";
    let locked = pack(&[
        ("mimetype", KIND.as_bytes()),
        ("content.xml", b"???"),
        ("META-INF/manifest.xml", manifest),
    ]);
    assert!(kind(&locked).contains("password"));

    // No damage may end in a panic.
    for at in 0..good.len() {
        for flip in [0x01, 0x80, 0xFF] {
            let mut bytes = good.clone();
            bytes[at] ^= flip;
            let _ = fill(&bytes, &no);
        }
        let _ = fill(&good[..at], &no);
    }
}

#[test]
fn a_template_document_becomes_a_text() {
    let template = pack(&[
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.text-template",
        ),
        ("content.xml", content("<text:p>x</text:p>").as_bytes()),
    ]);
    let filled = fill(&template, &Content::default()).unwrap();
    assert_eq!(entry(&filled.odt, "mimetype").unwrap(), KIND.as_bytes());
    // A filled one can be filled again.
    let again = fill(&filled.odt, &Content::default()).unwrap();
    assert_eq!(xml(&again.odt), xml(&filled.odt));
}

#[test]
fn measured_values_are_readable() {
    use viewer_roi::{Point, Roi, Shape, Spacing};
    use viewer_roi_store::{Header, ImageRef, ImageRois, RoiSet, SourceImage, ValueUnit};
    let mut line = Roi::new(Shape::Length {
        a: Point::new(0.0, 0.0),
        b: Point::new(3.0, 4.0),
    });
    line.name = " Aorta ".into();
    let source = SourceImage {
        image: ImageRef {
            sop_class_uid: "1.2".into(),
            sop_instance_uid: "1.2.3".into(),
            frame: 0,
        },
        study_instance_uid: "1.2.3.4".into(),
        series_instance_uid: "1.2.3.5".into(),
        multi_frame: false,
        columns: 10,
        rows: 10,
        spacing: Spacing::PIXELS,
        us_regions: Vec::new(),
        value_unit: ValueUnit::Unknown,
        values_changed: false,
        geometry: None,
        frame_of_reference_uid: None,
        slice_thickness: None,
        lossy: None,
    };
    let set = RoiSet {
        header: Header::of_file(&study()).unwrap(),
        images: vec![ImageRois {
            image: source,
            rois: vec![line.into()],
        }],
    };
    let table = measurement_table(
        &set,
        |image| format!("Image {}", image.image.frame + 1),
        |m| format!("{} of {}", m.value.unwrap(), m.unit.value),
    );
    assert_eq!(
        table.rows,
        [["Aorta", "Image 1", "Length", "5 of {pixels}"]]
    );
}
