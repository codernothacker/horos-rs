//! For the part `print` of the flow. Studies are numbered from 6000.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, numbered_slices};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 6000, "Paper")?;
    ruler(&mut files)?;
    Ok(files.count)
}

/// An image with two crossing lines of 100 mm, to be measured on paper: 200 columns and 125
/// rows, as the pixels are not square.
fn ruler(files: &mut Files) -> std::io::Result<()> {
    let mut c = Canvas::new(256, 161, 0.0);
    c.paint(|x, y| {
        let across = (28.0..228.0).contains(&x) && (76.0..=84.0).contains(&y);
        let down = (18.0..143.0).contains(&y) && (120.0..=134.0).contains(&x);
        (across || down).then_some(1000.0)
    });
    let image = Dicom::new(6001, 1, 1, CT_CLASS, "CT", "Lines of 100 mm")
        .patient("Example^Ruler", "EX-6001", "19650101", "O")
        .study("20260702", "Ruler")
        .plane([-64.0, -64.0, 0.0], "1\\0\\0\\0\\1\\0", [0.8, 0.5], 2.0)
        .set(0x0028, 0x1050, "DS", "500")
        .set(0x0028, 0x1051, "DS", "1000")
        .signed(&c, 0.0, 1.0);
    files.write("ruler.dcm", image.bytes(EXPLICIT))
}
