//! For the part `media` of the flow. Studies are numbered from 7000.

use super::dicom::{CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files, JPEG, numbered_slices};
use std::path::Path;

const SCREENSHOT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.7";
const REPORT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.88.11";

/// Three studies: 24 slices; a screenshot, a report and an image whose pixels are damaged; and
/// an image without a date.
pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 7000, "Disc")?;
    let mixed = |series, class, modality, text| {
        Dicom::new(7001, series, 1, class, modality, text)
            .patient("Example^Mixed", "EX-7001", "19750101", "O")
            .study("20260702", "Mixed")
    };
    let mut c = Canvas::new(96, 64, 20.0);
    c.text("7001", 48, 32, 4, 230.0);
    let gray = |c: &Canvas| c.values.iter().map(|v| *v as u8).collect::<Vec<_>>();
    let screenshot = mixed(1, SCREENSHOT_CLASS, "OT", "Screenshot")
        .set(0x0028, 0x0301, "CS", "YES")
        .pixels(96, 64, 1, "MONOCHROME2", 8, gray(&c));
    files.write("screenshot.dcm", screenshot.bytes(EXPLICIT))?;
    let report = mixed(2, REPORT_CLASS, "SR", "Report");
    files.write("report.dcm", report.bytes(EXPLICIT))?;
    let damaged = mixed(3, DX_CLASS, "DX", "Damaged")
        .pixels(96, 64, 1, "MONOCHROME2", 8, gray(&c))
        .damaged_jpeg();
    files.write("damaged.dcm", damaged.bytes(JPEG))?;
    files.write("undated.dcm", image(7002, 1, 1, "Undated").bytes(EXPLICIT))?;
    Ok(files.count)
}

/// An image of a study without a date.
pub fn image(study: u32, series: u32, i: u32, name: &str) -> Dicom {
    let mut c = Canvas::new(64, 64, 0.0);
    c.text(&i.to_string(), 32, 32, 5, 100.0);
    Dicom::new(study, series, i, CT_CLASS, "CT", &format!("Part {series}"))
        .patient(
            &format!("Example^{name}"),
            &format!("EX-{study}"),
            "19650101",
            "O",
        )
        .signed(&c, 0.0, 1.0)
}
