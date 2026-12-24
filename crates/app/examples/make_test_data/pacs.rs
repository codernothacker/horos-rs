//! For the PACS part of the flow. Studies are numbered from 2000.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for i in 1..=6 {
        files.write(&format!("local-{i}.dcm"), local(i).bytes(EXPLICIT))?;
    }
    Ok(files.count)
}

/// A study that is only in the library.
fn local(i: u32) -> Dicom {
    let mut c = Canvas::new(64, 64, 0.0);
    c.text(&i.to_string(), 32, 32, 5, 100.0);
    Dicom::new(2000, 1, i, CT_CLASS, "CT", "Local")
        .patient("Example^Local", "EX-2000", "19750101", "O")
        .study("20260501", "Only here")
        .signed(&c, 0.0, 1.0)
}
