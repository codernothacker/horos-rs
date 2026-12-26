//! For the part of the flow with structured reports. The studies have the numbers 9920 to
//! 9922: one with reports, an older one of the same patient, and one of another patient.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, item, text};
use std::path::Path;

/// In the library.
pub const STUDIES: u32 = 3;
pub const PATIENT: &str = "EX-9920";
pub const OTHER: &str = "EX-9921";
/// Paragraphs of the long report.
pub const PARAGRAPHS: usize = 3000;
const COMPREHENSIVE: &str = "1.2.840.10008.5.1.4.1.1.88.33";
const ENCAPSULATED: &str = "1.2.840.10008.5.1.4.1.1.104.1";
pub const LETTER: &str = "Letter with two pages";
const KEY_OBJECTS: &str = "1.2.840.10008.5.1.4.1.1.88.59";

fn image(study: u32, number: u32) -> Dicom {
    let mut canvas = Canvas::new(128, 128, 0.0);
    canvas.square(20, 20, 88, 400.0);
    canvas.text(&number.to_string(), 64, 64, 8, 900.0);
    let date = if study == 9921 {
        "20250310"
    } else {
        "20260915"
    };
    let patient = if study == 9922 { OTHER } else { PATIENT };
    Dicom::new(study, 1, number, CT_CLASS, "CT", "Thorax")
        .patient(
            &format!("Example^Document {patient}"),
            patient,
            "19600101",
            "O",
        )
        .study(date, "Chest")
        .plane(
            [0.0, 0.0, 2.0 * f64::from(number)],
            "1\\0\\0\\0\\1\\0",
            [1.0, 1.0],
            2.0,
        )
        .signed(&canvas, 0.0, 1.0)
}

/// Value representation and bytes of an element, by its group and number.
type Element = (u16, u16, &'static str, Vec<u8>);

fn set(elements: &[Element]) -> Vec<u8> {
    let all: Vec<_> = elements.iter().map(|e| (e.0, e.1, e.2, &*e.3)).collect();
    item(&all)
}

fn code(meaning: &str) -> Vec<u8> {
    set(&[
        (8, 0x0100, "SH", text("SH", "1")),
        (8, 0x0102, "SH", text("SH", "99TEST")),
        (8, 0x0104, "LO", text("LO", meaning)),
    ])
}

/// One item of the content.
fn content(kind: &str, name: &str, value: Option<Element>) -> Vec<u8> {
    let mut all = vec![
        (0x40, 0xA010, "CS", text("CS", "CONTAINS")),
        (0x40, 0xA040, "CS", text("CS", kind)),
    ];
    if !name.is_empty() {
        all.push((0x40, 0xA043, "SQ", code(name)));
    }
    all.extend(value);
    all.sort_by_key(|e| (e.0, e.1));
    set(&all)
}

fn heading(name: &str, items: &[Vec<u8>]) -> Vec<u8> {
    content(
        "CONTAINER",
        name,
        Some((0x40, 0xA730, "SQ", items.concat())),
    )
}

fn words(name: &str, value: &str) -> Vec<u8> {
    content("TEXT", name, Some((0x40, 0xA160, "LT", text("LT", value))))
}

fn number(name: &str, value: &str, unit: &str) -> Vec<u8> {
    let measured = set(&[
        (0x40, 0x08EA, "SQ", code(unit)),
        (0x40, 0xA30A, "DS", text("DS", value)),
    ]);
    content("NUM", name, Some((0x40, 0xA300, "SQ", measured)))
}

fn link(name: &str, uid: &str) -> Vec<u8> {
    let of = set(&[
        (8, 0x1150, "UI", text("UI", CT_CLASS)),
        (8, 0x1155, "UI", text("UI", uid)),
    ]);
    content("IMAGE", name, Some((8, 0x1199, "SQ", of)))
}

fn report(
    study: u32,
    number: u32,
    class: &str,
    modality: &str,
    name: &str,
    items: &[Vec<u8>],
) -> Dicom {
    let (series, about) = match class {
        KEY_OBJECTS => (8, "Key objects"),
        ENCAPSULATED => (9, "Letters"),
        _ => (7, "Reports"),
    };
    let patient = if study == 9922 { OTHER } else { PATIENT };
    Dicom::new(study, series, number, class, modality, about)
        .patient(
            &format!("Example^Document {patient}"),
            patient,
            "19600101",
            "O",
        )
        .study("20260915", "Chest")
        .set(0x0008, 0x0023, "DA", "20260916")
        .set(0x0008, 0x0033, "TM", "081500")
        .set(0x0040, 0xA040, "CS", "CONTAINER")
        .set_bytes(0x0040, 0xA043, "SQ", code(name))
        .set(0x0040, 0xA491, "CS", "COMPLETE")
        .set(0x0040, 0xA493, "CS", "UNVERIFIED")
        .set_bytes(0x0040, 0xA730, "SQ", items.concat())
}

/// Two pages of A5 with a line of text each.
pub fn pdf() -> Vec<u8> {
    let page = |text: &str| format!("BT /F1 24 Tf 40 500 Td ({text}) Tj ET 40 480 200 4 re f");
    let stream = |text: &str| {
        let page = page(text);
        format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len())
    };
    let sheet = |content: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 595] /Contents {content} 0 R \
             /Resources << /Font << /F1 7 0 R >> >> >>"
        )
    };
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        sheet(5),
        sheet(6),
        stream("First page"),
        stream("Second page"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut starts = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        starts.push(out.len());
        out += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let table = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for at in starts {
        out += &format!("{at:010} 00000 n \n");
    }
    out += &format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
        objects.len() + 1
    );
    out.into_bytes()
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let mut uid = std::collections::HashMap::new();
    for study in [9920, 9921, 9922] {
        for number in 1..=12 {
            let image = image(study, number);
            uid.insert((study, number), image.uid().to_owned());
            files.write(&format!("{study}/{number}.dcm"), image.bytes(EXPLICIT))?;
        }
    }
    let found = "Two round opacities in the right lower lobe. The larger one has a smooth edge \
                and has not changed since the study before.\r\nNo enlarged lymph nodes, no \
                effusion. The heart is of normal size.";
    let finding = |name, size, image: &str| {
        heading(
            name,
            &[
                number("Long axis", size, "mm"),
                content("CODE", "Side", Some((0x40, 0xA168, "SQ", code("Right")))),
                link("Measured on", image),
            ],
        )
    };
    let all = [
        content(
            "PNAME",
            "Person observer",
            Some((0x40, 0xA123, "PN", text("PN", "Example^Reader"))),
        ),
        heading(
            "Findings",
            &[
                words("Finding", found),
                finding("Nodule 1", "8.4", &uid[&(9920, 7)]),
                finding("Nodule 2", "3.1", &uid[&(9920, 11)]),
            ],
        ),
        heading(
            "Comparison",
            &[
                link("Study before", &uid[&(9921, 3)]),
                link("Not of this patient", &uid[&(9922, 3)]),
                link("Not here", "2.25.4711"),
            ],
        ),
        words("Impression", "No new opacity."),
    ];
    let first = report(9920, 1, COMPREHENSIVE, "SR", "Chest CT Report", &all);
    files.write("9920/report.dcm", first.bytes(EXPLICIT))?;
    let long: Vec<_> = (1..=PARAGRAPHS)
        .map(|i| {
            words(
                "",
                &format!("Paragraph {i} {}", "of many words ".repeat(i % 40)),
            )
        })
        .collect();
    let long = report(9920, 2, COMPREHENSIVE, "SR", "Long Report", &long);
    files.write("9920/long.dcm", long.bytes(EXPLICIT))?;
    let key = [link("Of interest", &uid[&(9920, 5)])];
    let key = report(9920, 1, KEY_OBJECTS, "KO", "For Referring Provider", &key);
    files.write("9920/key.dcm", key.bytes(EXPLICIT))?;
    let own = [
        link("Of the same file", &uid[&(9922, 4)]),
        link("Of the first study", &uid[&(9920, 4)]),
    ];
    let own = report(9922, 1, COMPREHENSIVE, "SR", "Report of Another", &own);
    files.write("9922/report.dcm", own.bytes(EXPLICIT))?;
    let letter = report(9920, 1, ENCAPSULATED, "DOC", "", &[])
        .set(0x0042, 0x0010, "ST", LETTER)
        .set(0x0042, 0x0012, "LO", "application/pdf")
        .set_bytes(0x0042, 0x0011, "OB", pdf());
    files.write("9920/letter.dcm", letter.bytes(EXPLICIT))?;
    // ROIs are files of the same kind, but no documents.
    let rois = Dicom::new(9922, 9, 1, COMPREHENSIVE, "SR", "ROI measurements")
        .patient(&format!("Example^Document {OTHER}"), OTHER, "19600101", "O")
        .study("20260915", "Chest");
    files.write("9922/rois.dcm", rois.bytes(EXPLICIT))?;
    Ok(files.count)
}
