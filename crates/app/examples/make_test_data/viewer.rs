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
    for (series, plane) in PLANES.iter().enumerate() {
        for i in 1..=12 {
            // A slice is missing from the sagittal series.
            if plane.name != "Sagittal" || i != 6 {
                let path = format!("planes/{}-{i:02}.dcm", plane.name.to_lowercase());
                files.write(&path, plane.image(series as u32 + 1, i).bytes(EXPLICIT))?;
            }
        }
    }
    Ok(files.count)
}

/// Series of one made-up body, 12 slices each, 128 x 128 pixels of 2 mm.
struct Plane {
    name: &'static str,
    directions: [[f64; 3]; 2],
    /// Middle of the first pixel of slice 1, and the step to the next slice.
    origin: [f64; 3],
    step: [f64; 3],
    frame_of_reference: &'static str,
}

const BODY: &str = "2.25.301794261948172.101.9";

const PLANES: [Plane; 4] = [
    Plane {
        name: "Axial",
        directions: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        origin: [-127.0, -127.0, -55.0],
        step: [0.0, 0.0, 10.0],
        frame_of_reference: BODY,
    },
    Plane {
        name: "Sagittal",
        directions: [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0]],
        origin: [-55.0, -127.0, 127.0],
        step: [10.0, 0.0, 0.0],
        frame_of_reference: BODY,
    },
    Plane {
        name: "Coronal",
        directions: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
        origin: [-127.0, -55.0, 127.0],
        step: [0.0, 10.0, 0.0],
        frame_of_reference: BODY,
    },
    Plane {
        name: "Moved",
        directions: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        origin: [-127.0, -127.0, -55.0],
        step: [0.0, 0.0, 10.0],
        frame_of_reference: "2.25.301794261948172.101.8",
    },
];

impl Plane {
    fn image(&self, series: u32, i: u32) -> Dicom {
        let origin: [f64; 3] =
            std::array::from_fn(|k| self.origin[k] + self.step[k] * f64::from(i - 1));
        let mut c = Canvas::new(128, 128, -1000.0);
        c.paint(|x, y| {
            let [row, column] = self.directions;
            Some(body(std::array::from_fn(|k| {
                origin[k] + 2.0 * (x * row[k] + y * column[k])
            })))
        });
        c.text(&i.to_string(), 108, 14, 4, 300.0);
        let cosines: Vec<_> = self
            .directions
            .concat()
            .iter()
            .map(f64::to_string)
            .collect();
        let image = Dicom::new(101, series, i, CT_CLASS, "CT", self.name)
            .patient("Example^Planes", "EX-0101", "19700101", "O")
            .study("20260402", "Three planes")
            .plane(origin, &cosines.join("\\"), [2.0, 2.0], 5.0)
            .set(0x0020, 0x0052, "UI", self.frame_of_reference)
            .set(0x0028, 0x1050, "DS", "40")
            .set(0x0028, 0x1051, "DS", "400")
            // Images per second for the cine loop.
            .set(0x0018, 0x0040, "IS", "20")
            .signed(&c, -1024.0, 1.0);
        if self.name == "Moved" {
            overlay(image)
        } else {
            image
        }
    }
}

/// A frame of 48 x 40 pixels with a diagonal, from column 41 and row 45 on.
fn overlay(image: Dicom) -> Dicom {
    let (width, height) = (48_usize, 40_usize);
    let mut bits = vec![0_u8; width * height / 8];
    for i in 0..width * height {
        let (x, y) = (i % width, i / width);
        if x == 0 || y == 0 || x == width - 1 || y == height - 1 || x == y {
            bits[i / 8] |= 1 << (i % 8);
        }
    }
    let number = |n: u16| n.to_le_bytes().to_vec();
    let origin = [45_u16, 41].map(u16::to_le_bytes).concat();
    image
        .set_bytes(0x6000, 0x0010, "US", number(height as u16))
        .set_bytes(0x6000, 0x0011, "US", number(width as u16))
        .set(0x6000, 0x0040, "CS", "G")
        .set_bytes(0x6000, 0x0050, "SS", origin)
        .set_bytes(0x6000, 0x0100, "US", number(1))
        .set_bytes(0x6000, 0x0102, "US", number(0))
        .set_bytes(0x6000, 0x3000, "OW", bits)
}

/// An egg with a ball on the left, a rod along the body, and a plate at the back.
fn body([x, y, z]: [f64; 3]) -> f32 {
    let ball = |cx: f64, cy: f64, cz: f64, r: [f64; 3]| {
        ((x - cx) / r[0]).powi(2) + ((y - cy) / r[1]).powi(2) + ((z - cz) / r[2]).powi(2) < 1.0
    };
    if ball(40.0, -20.0, 10.0, [18.0; 3]) {
        220.0
    } else if (x + 30.0).hypot(y - 10.0) < 8.0 && z.abs() < 90.0 {
        160.0
    } else if x.abs() < 50.0 && (55.0..63.0).contains(&y) && z.abs() < 70.0 {
        -100.0
    } else if ball(0.0, 0.0, 0.0, [95.0, 72.0, 108.0]) {
        40.0
    } else {
        -1000.0
    }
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
