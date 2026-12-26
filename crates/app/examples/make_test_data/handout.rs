//! For the part `handout` of the flow, and for the tests of pictures that become images of the
//! study. Studies are numbered from 6200.

use super::dicom::{CR_CLASS, CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

pub const STUDIES: u32 = 2;
pub const SLICES: u32 = 8;
pub const SIZE: [usize; 2] = [96, 64];
/// Between rows, then between columns.
pub const SPACING: [f64; 2] = [1.5, 1.0];
/// Of a tilted plane: along a row, down a column, and from one image to the next.
pub const ROW: [f64; 3] = [0.8, 0.6, 0.0];
pub const COLUMN: [f64; 3] = [-0.36, 0.48, 0.8];
pub const NORMAL: [f64; 3] = [0.48, -0.64, 0.6];
pub const STEP: f64 = 4.0;
/// The middle of the bright square, column and row, and its side.
pub const MARK: [usize; 2] = [21, 45];
pub const SIDE: usize = 5;

/// Where the first pixel of an image is. The first image has the number 1.
pub fn origin(image: u32) -> [f64; 3] {
    std::array::from_fn(|i| [-30.0, -40.0, 12.0][i] + NORMAL[i] * STEP * f64::from(image - 1))
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for (study, name) in [(6200, "Handout"), (6201, "Beside")] {
        tilted(&mut files, study, name)?;
    }
    front(&mut files)?;
    Ok(files.count)
}

fn tilted(files: &mut Files, study: u32, name: &str) -> std::io::Result<()> {
    let [a, b, c] = ROW;
    let [x, y, z] = COLUMN;
    let directions = format!("{a}\\{b}\\{c}\\{x}\\{y}\\{z}");
    for i in 1..=SLICES {
        let mut c = Canvas::new(SIZE[0], SIZE[1], 0.0);
        c.square(4, 4, 56, 60.0);
        c.text(&i.to_string(), 70, 20, 4, 200.0);
        let [left, top] = MARK.map(|m| m - SIDE / 2);
        c.square(left, top, SIDE, 900.0);
        let slice = Dicom::new(study, 1, i, CT_CLASS, "CT", "Tilted slices")
            .patient(
                &format!("Example^{name}"),
                &format!("EX-{study}"),
                "19580412",
                "O",
            )
            .study("20260914", name)
            .plane(origin(i), &directions, SPACING, STEP)
            .set(0x0028, 0x0301, "CS", "NO")
            .set(0x0028, 0x1050, "DS", "450")
            .set(0x0028, 0x1051, "DS", "900")
            .signed(&c, 0.0, 1.0);
        files.write(&format!("{study}/tilted-{i:02}.dcm"), slice.bytes(EXPLICIT))?;
    }
    Ok(())
}

/// A radiograph: the size of its pixels is only known at the detector.
fn front(files: &mut Files) -> std::io::Result<()> {
    let mut c = Canvas::new(120, 150, 100.0);
    c.square(20, 30, 80, 700.0);
    let image = Dicom::new(6200, 2, 1, CR_CLASS, "CR", "Front view")
        .patient("Example^Handout", "EX-6200", "19580412", "O")
        .study("20260914", "Handout")
        .set(0x0018, 0x1164, "DS", "0.4\\0.4")
        .set(0x0020, 0x0020, "CS", "L\\F")
        .signed(&c, 0.0, 1.0);
    files.write("6200/front.dcm", image.bytes(EXPLICIT))
}
