//! For the ROI tools. Studies are numbered from 9000.

use super::dicom::{CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files};
use std::path::Path;

pub const WIDTH: u32 = 200;
pub const HEIGHT: u32 = 160;
/// Between columns and between rows, in mm.
pub const SPACING: [f64; 2] = [0.5, 0.8];
pub const SLICES: u32 = 5;

/// The value of a pixel in HU, so that statistics can be worked out by hand.
pub fn value(x: u32, y: u32, slice: u32) -> f64 {
    f64::from(x) * 2.0 - f64::from(y) + f64::from(slice) * 10.0
}

fn canvas(slice: u32) -> Canvas {
    let mut c = Canvas::new(WIDTH as usize, HEIGHT as usize, 0.0);
    c.paint(|x, y| Some(value(x as u32, y as u32, slice) as f32));
    c
}

/// Three series: with a position in the patient, with the size of pixels at the detector, and
/// without any size.
pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let about = |d: Dicom| {
        d.patient("Example^Regions", "EX-9000", "19700101", "O")
            .study("20260702", "Regions")
    };
    for i in 1..=SLICES {
        let origin = [-50.0, -64.0, f64::from(i) * 3.0];
        let spacing = [SPACING[1], SPACING[0]];
        let image = Dicom::new(9000, 1, i, CT_CLASS, "CT", "Slices")
            .plane(origin, "1\\0\\0\\0\\1\\0", spacing, 3.0)
            .signed(&canvas(i), 0.0, 1.0);
        files.write(&format!("ct/{i:02}.dcm"), about(image).bytes(EXPLICIT))?;
    }
    let detector = Dicom::new(9000, 2, 1, DX_CLASS, "DX", "Detector")
        .set(0x0018, 0x1164, "DS", "0.2\\0.2")
        .signed(&canvas(1), 0.0, 1.0);
    files.write("detector.dcm", about(detector).bytes(EXPLICIT))?;
    let bare = Dicom::new(9000, 3, 1, DX_CLASS, "DX", "No size").signed(&canvas(1), 0.0, 1.0);
    files.write("bare.dcm", about(bare).bytes(EXPLICIT))?;
    Ok(files.count)
}
