//! For the network part of the flow: a patient with studies here and on a DICOM node, one of
//! which may be of somebody else. Studies are numbered from 2100.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, MR_CLASS};
use super::pacs::archive_folder;
use std::path::Path;

pub const PATIENT: &str = "EX-2100";

/// `data` gets what is imported, and `data-archive` beside it what only the node has.
pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for i in 1..=12 {
        let slice = slice(2100, i, "19620304", PATIENT, "20260602");
        files.write(&format!("local-{i:02}.dcm"), slice.bytes(EXPLICIT))?;
    }
    let there = archive_folder(folder);
    let mut others = Files::new(&there);
    for (name, bytes) in archive() {
        others.write(&name, bytes)?;
    }
    Ok(files.count + others.count)
}

/// An earlier study of the patient, one with the same ID and another birth date, and one of
/// somebody else.
pub fn archive() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (study, count, born, id, day) in [
        (2101, 5, "19620304", PATIENT, "20240115"),
        (2102, 3, "19620403", PATIENT, "20250310"),
        (2103, 4, "19801112", "EX-2103", "20260603"),
    ] {
        for i in 1..=count {
            let bytes = slice(study, i, born, id, day).bytes(EXPLICIT);
            out.push((format!("{study}-{i:02}.dcm"), bytes));
        }
    }
    out
}

fn slice(study: u32, i: u32, born: &str, id: &str, day: &str) -> Dicom {
    let mut c = Canvas::new(128, 128, 0.0);
    c.square(12, 12, 104, 40.0);
    c.text(&format!("{study}"), 64, 40, 6, 200.0);
    c.text(&format!("{i}"), 64, 90, 8, 240.0);
    let (class, modality) = match study {
        2102 => (MR_CLASS, "MR"),
        _ => (CT_CLASS, "CT"),
    };
    let name = if id == PATIENT { "Network" } else { "Somebody" };
    let position = [0.0, 0.0, f64::from(i) * 5.0];
    Dicom::new(study, 1, i, class, modality, "Axial")
        .patient(&format!("Example^{name}"), id, born, "O")
        .study(day, &format!("Study {study}"))
        .set(0x0008, 0x0050, "SH", &format!("ACC{study}"))
        .plane(position, "1\\0\\0\\0\\1\\0", [1.0, 1.0], 5.0)
        .signed(&c, 0.0, 1.0)
}
