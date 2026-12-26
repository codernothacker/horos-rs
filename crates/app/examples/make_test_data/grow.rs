//! For the tools for ROIs that work through a series in time: discs that grow and get brighter
//! from one phase to the next.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

pub const WIDTH: u32 = 256;
pub const HEIGHT: u32 = 192;
pub const SLICES: u32 = 4;
pub const PHASES: u32 = 3;
/// The middle of the disc.
pub const MIDDLE: [u32; 2] = [120, 90];

/// Phases and slices count from 0.
pub fn is_inside(x: u32, y: u32, slice: u32, phase: u32) -> bool {
    let away = |a: u32, b: u32| i64::from(a.abs_diff(b)).pow(2);
    let radius = 30 + 8 * i64::from(phase) - 5 * i64::from(slice);
    away(x, MIDDLE[0]) + away(y, MIDDLE[1]) <= radius * radius
}

/// The value of a pixel in HU.
pub fn value(x: u32, y: u32, slice: u32, phase: u32) -> f64 {
    if is_inside(x, y, slice, phase) {
        f64::from(100 + 50 * phase + slice)
    } else {
        f64::from(x) / 16.0 - 100.0 - f64::from(y % 16)
    }
}

/// A series in time, and one with two images at each place that does not say why.
pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for phase in 0..PHASES {
        for slice in 0..SLICES {
            let mut c = Canvas::new(WIDTH as usize, HEIGHT as usize, 0.0);
            c.paint(|x, y| Some(value(x as u32, y as u32, slice, phase).round() as f32));
            // One phase after the other, 2 s apart.
            let number = phase * SLICES + slice + 1;
            for (series, name) in [(1, "Dynamic"), (2, "Twice")] {
                let origin = [-102.0, -76.0, f64::from(slice) * 4.0];
                let image = Dicom::new(9500, series, number, CT_CLASS, "CT", name)
                    .plane(origin, "1\\0\\0\\0\\1\\0", [0.8, 0.8], 4.0)
                    .patient("Example^Dynamic", "EX-9500", "19700101", "O")
                    .study("20260704", "Growing")
                    .signed(&c, 0.0, 1.0);
                let image = match series {
                    1 => image
                        .set(0x0008, 0x0022, "DA", "20260704")
                        .set(0x0008, 0x0032, "TM", &format!("1016{:02}", 2 * phase))
                        .set(0x0020, 0x0100, "IS", &(phase + 1).to_string()),
                    _ if phase == 2 => continue,
                    _ => image,
                };
                files.write(&format!("{name}/{number:02}.dcm"), image.bytes(EXPLICIT))?;
            }
        }
    }
    Ok(files.count)
}
