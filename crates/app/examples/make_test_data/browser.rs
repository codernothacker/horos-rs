//! For the study list part of the flow. Studies are numbered from 1000.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, JPEG, MR_CLASS};
use std::path::Path;

/// As many as in the library of a small practice.
const STUDIES: u32 = 5000;
/// Studies for which a second file with the same ID, but other content, is there.
pub const CONFLICTS: u32 = 3;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut count = make_some(folder, STUDIES)?;
    let mut files = Files::new(folder);
    for (name, image) in details() {
        let syntax = if name.contains("damaged") {
            JPEG
        } else {
            EXPLICIT
        };
        files.write(&format!("details/{name}.dcm"), image.bytes(syntax))?;
    }
    count += files.count;
    Ok(count + make_conflicts(folder)?)
}

/// Studies with one small image each.
pub fn make_some(folder: &Path, studies: u32) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for n in 1..=studies {
        files.write(
            &format!("{n:04}.dcm"),
            small(n, &n.to_string()).bytes(EXPLICIT),
        )?;
    }
    Ok(files.count)
}

/// Other files for the first studies: all with other details, one with another image too.
pub fn make_conflicts(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for n in 1..=CONFLICTS {
        let text = if n == 1 { 77 } else { n };
        let other = small(n, &text.to_string()).set(0x0008, 0x103E, "LO", "Corrected later");
        files.write(&format!("again/{n:04}-again.dcm"), other.bytes(EXPLICIT))?;
    }
    Ok(files.count)
}

/// One woman with three spellings, somebody of her name who is another one, and a man. The files
/// name the part of the body and the room.
pub fn make_persons(folder: &Path) -> std::io::Result<usize> {
    let all = [
        (
            "Meier^Hanna",
            "EX-501",
            "19610517",
            "F",
            "20240312",
            "CT chest",
            "CHEST",
        ),
        (
            "Maier^Hanna",
            "EX-501",
            "19610517",
            "F",
            "20230120",
            "CT abdomen",
            "ABDOMEN",
        ),
        (
            "Meyer^Hanna",
            "OLD-77",
            "19610517",
            "F",
            "20191104",
            "CT chest",
            "CHEST",
        ),
        (
            "Meier^Hanna",
            "EX-733",
            "19880902",
            "F",
            "20240110",
            "CT head",
            "HEAD",
        ),
        (
            "Berger^Otto",
            "EX-120",
            "19500101",
            "M",
            "20240201",
            "CT spine",
            "SPINE",
        ),
    ];
    let mut files = Files::new(folder);
    for (n, (name, id, birth, sex, date, study, part)) in (1..).zip(all) {
        let image = small(n, &n.to_string())
            .patient(name, id, birth, sex)
            .study(date, study)
            .set(0x0018, 0x0015, "CS", part)
            .set(0x0008, 0x1010, "SH", "ROOM 2");
        files.write(&format!("{n}.dcm"), image.bytes(EXPLICIT))?;
    }
    Ok(files.count)
}

/// A study with one small image that shows this text.
fn small(n: u32, text: &str) -> Dicom {
    let mut c = Canvas::new(64, 64, 0.0);
    c.text(text, 32, 32, if text.len() > 3 { 3 } else { 4 }, 100.0);
    let date = format!("2025{:02}{:02}", 1 + n % 12, 1 + n % 28);
    let (class, modality) = if n.is_multiple_of(5) {
        (MR_CLASS, "MR")
    } else {
        (CT_CLASS, "CT")
    };
    let part = ["Head", "Chest", "Knee"][(n % 3) as usize];
    Dicom::new(1000 + n, 1, 1, class, modality, "One image")
        .patient(
            &format!("Example^Number {n:04}"),
            &format!("EX-1{n:04}"),
            "19800101",
            "O",
        )
        .study(&date, part)
        .set(0x0008, 0x0050, "SH", &format!("A{n:05}"))
        .set(0x0008, 0x1050, "PN", "Example^Performing")
        .set(0x0020, 0x0010, "SH", &format!("S{n:05}"))
        .signed(&c, 0.0, 1.0)
}

/// The latest study: large images with small digits, and a series whose middle image is
/// damaged. Their small pictures have to be readable.
fn details() -> Vec<(String, Dicom)> {
    let image = |series: u32, image: u32, size: usize, scale: usize, name: &str| {
        let mut c = Canvas::new(size, size, 0.0);
        for (i, y) in [1, 3, 5, 7].into_iter().enumerate() {
            let number = (series * 1000 + image * 100 + i as u32).to_string();
            c.text(&number, size / 2, size * y / 8, scale, 100.0);
        }
        Dicom::new(1000, series, image, CT_CLASS, "CT", name)
            .patient("Example^Small Pictures", "EX-10000", "19800101", "O")
            .study("20260110", "Small pictures")
            .set(0x0008, 0x1050, "PN", "Example^Performing")
            .set(0x0020, 0x0010, "SH", "S10000")
            .signed(&c, 0.0, 1.0)
    };
    let mut all = vec![
        ("large".to_owned(), image(1, 1, 512, 14, "512 pixels")),
        ("middle".to_owned(), image(2, 1, 256, 7, "256 pixels")),
        ("small".to_owned(), image(3, 1, 128, 4, "128 pixels")),
    ];
    for i in 1..=5 {
        let image = image(4, i, 256, 7, "Middle damaged");
        all.push(if i == 3 {
            (format!("{i}-damaged"), image.damaged_jpeg())
        } else {
            (i.to_string(), image)
        });
    }
    all
}
