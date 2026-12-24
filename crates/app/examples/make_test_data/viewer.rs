//! For the viewer part of the flow. Studies are numbered from 100.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for series in 1..=2 {
        for i in 1..=12 {
            let path = format!("two-series/{series}-{i:02}.dcm");
            files.write(&path, axial(series, i).bytes(EXPLICIT))?;
        }
    }
    Ok(files.count)
}

/// Two series of the same slices with different grey values.
fn axial(series: u32, i: u32) -> Dicom {
    let mut c = Canvas::new(128, 128, 0.0);
    c.square(16, 16, 96, 60.0 * series as f32);
    c.text(&i.to_string(), 64, 64, 6, 300.0);
    Dicom::new(100, series, i, CT_CLASS, "CT", &format!("Series {series}"))
        .patient("Example^Viewer", "EX-0100", "19700101", "O")
        .study("20260401", "Two series")
        .plane(
            [-127.0, -127.0, f64::from(i) * 5.0],
            "1\\0\\0\\0\\1\\0",
            [2.0, 2.0],
            5.0,
        )
        // The two series are of the same patient in the same place.
        .set(0x0020, 0x0052, "UI", "2.25.301794261948172.100.9")
        .set(0x0028, 0x1050, "DS", "100")
        .set(0x0028, 0x1051, "DS", "400")
        .signed(&c, 0.0, 1.0)
}
