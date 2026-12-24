//! For the MPR part of the flow. Studies are numbered from 3000.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for i in 1..=24 {
        files.write(&format!("volume/{i:02}.dcm"), slice(i).bytes(EXPLICIT))?;
    }
    Ok(files.count)
}

/// Axial slices without gaps, 2 mm apart.
fn slice(i: u32) -> Dicom {
    let mut c = Canvas::new(64, 64, 0.0);
    c.square(8, 8, 48, 100.0);
    c.text(&i.to_string(), 32, 32, 4, 300.0);
    Dicom::new(3000, 1, i, CT_CLASS, "CT", "Volume")
        .patient("Example^Volume", "EX-3000", "19650101", "O")
        .study("20260601", "Reformatting")
        .plane(
            [-63.0, -63.0, f64::from(i) * 2.0],
            "1\\0\\0\\0\\1\\0",
            [2.0, 2.0],
            2.0,
        )
        .signed(&c, 0.0, 1.0)
}
