//! For the part `plugins` of the flow: something to filter, to measure and to list. Studies
//! are numbered from 9100.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, MR_CLASS};
use std::path::Path;

/// Two series: a round body with noise and single pixels that are far off, and a small one.
pub fn make(folder: &Path, side: usize, slices: u32) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let mut random = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = move || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 40) as f32 / (1u64 << 24) as f32
    };
    let unit = side as f64 / 2.0;
    let within = |x: f64, y: f64, at: [f64; 2], size: [f64; 2]| {
        let [x, y] = [x / unit - 1.0 - at[0], y / unit - 1.0 - at[1]];
        (x / size[0]).powi(2) + (y / size[1]).powi(2) < 1.0
    };
    for i in 1..=slices {
        let mut c = Canvas::new(side, side, -1000.0);
        c.paint(|x, y| within(x, y, [0.0, 0.0], [0.85, 0.62]).then_some(-90.0));
        c.paint(|x, y| within(x, y, [0.0, 0.0], [0.78, 0.55]).then_some(45.0));
        for at in [-0.38, 0.38] {
            c.paint(|x, y| within(x, y, [at, -0.05], [0.27, 0.36]).then_some(-820.0));
        }
        c.paint(|x, y| within(x, y, [0.0, 0.36], [0.1, 0.1]).then_some(620.0));
        c.paint(|x, y| within(x, y, [0.05, -0.12], [0.12, 0.15]).then_some(240.0));
        c.text(&i.to_string(), side / 2, side / 8 + 4, side / 96 + 1, 900.0);
        for value in &mut c.values {
            let noise = (next() + next() + next() - 1.5) * 90.0;
            let far = match next() {
                n if n < 0.01 => 1200.0,
                n if n > 0.99 => -900.0,
                _ => 0.0,
            };
            *value = (*value + noise + far).round().clamp(-1024.0, 3000.0);
        }
        let image = Dicom::new(9100, 1, i, CT_CLASS, "CT", "Chest with noise")
            .patient("Example^Filter", "EX-9100", "19600317", "O")
            .study("20261101", "Images for plug-ins")
            .plane(
                [-180.0, -180.0, f64::from(i) * 2.5],
                "1\\0\\0\\0\\1\\0",
                [360.0 / side as f64; 2],
                2.5,
            )
            .set(0x0028, 0x1050, "DS", "40")
            .set(0x0028, 0x1051, "DS", "600")
            .set(0x0028, 0x1054, "LO", "HU")
            .signed(&c, -1024.0, 1.0);
        files.write(&format!("noise/{i}.dcm"), image.bytes(EXPLICIT))?;
    }
    for i in 1..=5 {
        let mut c = Canvas::new(64, 64, 10.0);
        c.square(12, 12, 40, 100.0 * i as f32);
        c.text(&i.to_string(), 32, 32, 4, 900.0);
        let image = Dicom::new(9100, 2, i, MR_CLASS, "MR", "Small series")
            .patient("Example^Filter", "EX-9100", "19600317", "O")
            .study("20261101", "Images for plug-ins")
            .plane(
                [0.0, 0.0, f64::from(i) * 5.0],
                "1\\0\\0\\0\\1\\0",
                [3.0, 3.0],
                5.0,
            )
            .signed(&c, 0.0, 1.0);
        files.write(&format!("small/{i}.dcm"), image.bytes(EXPLICIT))?;
    }
    Ok(files.count)
}
