//! For what leaves the program: film on DICOM printers, raw data, and the list of studies as
//! text. Two studies, and what each pixel is worth is a formula.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, US_CLASS};
use std::path::Path;

pub const NAME: &str = "Example^Output";
pub const ID: &str = "0012345";
/// Of the other study. A spreadsheet would compute it.
pub const FORMULA: &str = "=2+5";
/// Width, height and images of the volume.
pub const VOLUME: [usize; 3] = [192, 160, 12];

/// Of the volume, in HU: a grey wedge, a step on every image, and a round body.
pub fn value(x: usize, y: usize, z: usize) -> i16 {
    let (dx, dy) = (x as i32 - 96, y as i32 - 80);
    let body = dx * dx / 2 + dy * dy < 60 * 60;
    let base = if body { 40 } else { -1000 };
    (base + x as i32 / 4 + 10 * z as i32) as i16
}

/// Along a row to the back, down a column to the feet, and from image to image to the left.
pub const DIRECTIONS: &str = "0\\1\\0\\0\\0\\-1";
/// Between rows and between columns.
pub const SPACING: [f64; 2] = [0.75, 0.5];
pub const DISTANCE: f64 = 2.5;

fn ours(series: u32, image: u32, class: &str, modality: &str, description: &str) -> Dicom {
    Dicom::new(7000, series, image, class, modality, description)
        .patient(NAME, ID, "19700131", "F")
        .study("20250314", "Made-up volume; lines, and steps")
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let [width, height, images] = VOLUME;
    for z in 0..images {
        let mut c = Canvas::new(width, height, 0.0);
        c.paint(|x, y| Some(value(x as usize, y as usize, z).into()));
        let at = [-40.0 - DISTANCE * z as f64, -48.0, 60.0];
        let image = ours(1, z as u32 + 1, CT_CLASS, "CT", "Volume")
            .plane(at, DIRECTIONS, SPACING, DISTANCE)
            .signed(&c, -1024.0, 1.0);
        files.write(&format!("volume/{z:02}.dcm"), image.bytes(EXPLICIT))?;
    }
    // Values between the whole numbers, and distances that are not equal.
    for (n, z) in [0.0, 2.0, 5.0].into_iter().enumerate() {
        let mut c = Canvas::new(32, 24, 0.0);
        c.paint(|x, y| Some((x * 0.5 - y) as f32));
        let image = ours(2, n as u32 + 1, CT_CLASS, "CT", "Halves")
            .plane([0.0, 0.0, z], "1\\0\\0\\0\\1\\0", [1.0, 1.0], 1.0)
            .signed(&c, 0.0, 0.5);
        files.write(&format!("halves/{n}.dcm"), image.bytes(EXPLICIT))?;
    }
    // In colour, without the size of the pixels.
    let (width, height) = (64_usize, 48_usize);
    let dots = (0..height).flat_map(|y| (0..width).flat_map(move |x| [4 * x, 5 * y, 128]));
    let color = ours(3, 1, US_CLASS, "US", "Colours").pixels(
        width as u16,
        height as u16,
        3,
        "RGB",
        8,
        dots.map(|v| v as u8).collect(),
    );
    files.write("colour.dcm", color.bytes(EXPLICIT))?;

    let mut c = Canvas::new(64, 64, 0.0);
    c.text("2", 32, 32, 6, 100.0);
    let other = Dicom::new(7001, 1, 1, CT_CLASS, "CT", "One image")
        .patient("Example^\"Quoted\"", "+49 30", "19810607", "M")
        .study("20241231", FORMULA)
        .signed(&c, 0.0, 1.0);
    files.write("formula.dcm", other.bytes(EXPLICIT))?;
    Ok(files.count)
}
