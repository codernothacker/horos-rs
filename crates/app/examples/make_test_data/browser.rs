//! For the study list part of the flow. Studies are numbered from 1000.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

/// More than the list reads at a time.
const STUDIES: u32 = 120;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for n in 1..=STUDIES {
        files.write(&format!("{n:04}.dcm"), small(n).bytes(EXPLICIT))?;
    }
    Ok(files.count)
}

/// A study with one small image that shows its number.
fn small(n: u32) -> Dicom {
    let mut c = Canvas::new(64, 64, 0.0);
    c.text(&n.to_string(), 32, 32, 5, 100.0);
    let date = format!("2025{:02}{:02}", 1 + n % 12, 1 + n % 28);
    Dicom::new(1000 + n, 1, 1, CT_CLASS, "CT", "One image")
        .patient(
            &format!("Example^Number {n:04}"),
            &format!("EX-1{n:04}"),
            "19800101",
            "O",
        )
        .study(&date, "Study list")
        .signed(&c, 0.0, 1.0)
}
