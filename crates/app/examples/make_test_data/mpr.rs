//! For the MPR part of the flow. Studies are numbered from 3000.
//!
//! - 3000 "Shapes": an object with an oblique bar, a sphere, a thin vessel and a landmark on
//!   each side, once as straight slices, once with a tilted gantry, once with slices missing,
//!   and one slice alone, which cannot be reformatted.
//! - 3001 "PET and CT": a PET whose values become SUV, one that lacks the weight, and one in
//!   another frame of reference.
//! - 3002 "Heart": four phases, each with its own place of a sphere.
//! - 3003 "Diffusion": two b-values at each position, which are no series in time.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, MR_CLASS};
use std::path::Path;

const PET_CLASS: &str = "1.2.840.10008.5.1.4.1.1.128";
pub const STUDIES: u32 = 4;
pub const PHASES: u32 = 4;

/// Stored activity of the PET, SUV per Bq/ml, and SUV of the hot sphere: 70 kg and 350 MBq
/// at the start of the scan, so that 5000 Bq/ml are SUV 1.
pub const SUV_FACTOR: f64 = 0.0002;
pub const HOT_SUV: f64 = 8.0;
/// Where the hot sphere is, in mm.
pub const HOT: [f64; 3] = [30.0, -10.0, 60.0];

type Point = [f64; 3];

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    shapes(&mut files)?;
    pet(&mut files)?;
    heart(&mut files)?;
    diffusion(&mut files)?;
    Ok(files.count)
}

fn distance(p: Point, q: Point) -> f64 {
    let d: f64 = p.iter().zip(q).map(|(a, b)| (a - b).powi(2)).sum();
    d.sqrt()
}

/// From a point to a piece of a line.
fn from_line(p: Point, a: Point, b: Point) -> f64 {
    let along: Point = std::array::from_fn(|i| b[i] - a[i]);
    let length: f64 = along.iter().map(|v| v * v).sum();
    let part: f64 = (0..3).map(|i| (p[i] - a[i]) * along[i]).sum();
    let part = (part / length).clamp(0.0, 1.0);
    distance(p, std::array::from_fn(|i| a[i] + part * along[i]))
}

/// The object, in patient coordinates: x to the left, y to the back, z to the head.
fn body(p: Point) -> f32 {
    let [x, y, z] = p;
    let round = (x / 56.0).powi(2) + (y / 42.0).powi(2);
    if round > 1.0 || !(0.0..=120.0).contains(&z) {
        return -1000.0;
    }
    // Oblique to all axes.
    if from_line(p, [-35.0, 20.0, 15.0], [25.0, -20.0, 105.0]) < 5.0 {
        return 700.0;
    }
    if from_line(p, [-20.0, -28.0, 10.0], [40.0, 12.0, 100.0]) < 1.2 {
        return 500.0;
    }
    if distance(p, HOT) < 10.0 {
        return 250.0;
    }
    // Landmarks: air on the left, fat in front, bone towards the feet.
    if distance(p, [44.0, 10.0, 25.0]) < 6.0 {
        return -900.0;
    }
    if distance(p, [0.0, -32.0, 90.0]) < 7.0 {
        return -100.0;
    }
    if distance(p, [-5.0, 25.0, 10.0]) < 7.0 {
        return 1000.0;
    }
    40.0
}

/// Pixels of a plane, from what is at each place.
fn drawn(
    size: usize,
    spacing: f64,
    origin: Point,
    column: Point,
    value: impl Fn(Point) -> f32,
) -> Canvas {
    let mut c = Canvas::new(size, size, 0.0);
    c.paint(|x, y| {
        let mut p: Point = std::array::from_fn(|i| origin[i] + column[i] * y * spacing);
        p[0] += x * spacing;
        Some(value(p))
    });
    c
}

const AXIAL: &str = "1\\0\\0\\0\\1\\0";
const SIZE: usize = 100;
const SPACING: f64 = 1.25;
const CORNER: f64 = -(SIZE as f64 - 1.0) / 2.0 * SPACING;

fn shapes(files: &mut Files) -> std::io::Result<()> {
    let ct = |series, i, description: &str| {
        Dicom::new(3000, series, i, CT_CLASS, "CT", description)
            .patient("Example^Shapes", "EX-3000", "19650101", "O")
            .study("20260601", "Shapes")
    };
    let straight = |series, i: u32, description: &str| {
        let origin = [CORNER, CORNER, f64::from(i) * 2.0];
        let mut c = drawn(SIZE, SPACING, origin, [0.0, 1.0, 0.0], body);
        c.text(&i.to_string(), 12, 8, 2, 300.0);
        ct(series, i, description)
            .plane(origin, AXIAL, [SPACING; 2], 2.0)
            .signed(&c, 0.0, 1.0)
    };
    for i in 1..=59 {
        let bytes = straight(1, i, "Straight").bytes(EXPLICIT);
        files.write(&format!("shapes/straight/{i:02}.dcm"), bytes)?;
        // The table moves along z, and the gantry leans by 15 degrees.
        let (sin, cos) = 15f64.to_radians().sin_cos();
        let origin = [CORNER, CORNER * cos, f64::from(i) * 2.0 - CORNER * sin];
        let column = [0.0, cos, -sin];
        let c = drawn(SIZE, SPACING, origin, column, body);
        let directions = format!("1\\0\\0\\0\\{:.8}\\{:.8}", column[1], column[2]);
        let bytes = ct(2, i, "Tilted")
            .plane(origin, &directions, [SPACING; 2], 2.0)
            .signed(&c, 0.0, 1.0)
            .bytes(EXPLICIT);
        files.write(&format!("shapes/tilted/{i:02}.dcm"), bytes)?;
        if !(30..32).contains(&i) {
            let bytes = straight(3, i, "Two slices missing").bytes(EXPLICIT);
            files.write(&format!("shapes/missing/{i:02}.dcm"), bytes)?;
        }
    }
    let bytes = straight(4, 30, "One slice").bytes(EXPLICIT);
    files.write("shapes/single/30.dcm", bytes)
}

fn uptake(p: Point) -> f32 {
    let round = (p[0] / 56.0).powi(2) + (p[1] / 42.0).powi(2);
    let suv = if distance(p, HOT) < 12.0 {
        HOT_SUV
    } else if round <= 1.0 && (0.0..=120.0).contains(&p[2]) {
        // Not on the edge between two of 256 colours, where rounding decides.
        0.7
    } else {
        0.0
    };
    (suv / SUV_FACTOR) as f32
}

/// Total dose and half-life of the tracer, as an item of a sequence.
fn tracer() -> Vec<u8> {
    let mut item = Vec::new();
    for (tag, vr, value) in [
        ((0x0018u16, 0x1072u16), b"TM", "093000"),
        ((0x0018, 0x1074), b"DS", "350000000 "),
        ((0x0018, 0x1075), b"DS", "6586.2"),
    ] {
        item.extend(tag.0.to_le_bytes());
        item.extend(tag.1.to_le_bytes());
        item.extend(vr);
        item.extend((value.len() as u16).to_le_bytes());
        item.extend(value.as_bytes());
    }
    let mut bytes = Vec::new();
    bytes.extend([0xFE, 0xFF, 0x00, 0xE0]);
    bytes.extend((item.len() as u32).to_le_bytes());
    bytes.extend(item);
    bytes
}

/// The writer knows no sequences, but their head has the form of that of `OB`.
fn with_sequence(mut file: Vec<u8>) -> Vec<u8> {
    let head = [0x54, 0x00, 0x16, 0x00, b'O', b'B'];
    let at = file.windows(6).position(|w| w == head);
    let at = at.expect("the tracer is written as bytes");
    file[at + 4..at + 6].copy_from_slice(b"SQ");
    file
}

pub fn pet(files: &mut Files) -> std::io::Result<()> {
    let image = |series, i, class, modality, description: &str| {
        Dicom::new(3001, series, i, class, modality, description)
            .patient("Example^Fusion", "EX-3001", "19580505", "O")
            .study("20260602", "PET and CT")
    };
    for i in 1..=59 {
        let origin = [CORNER, CORNER, f64::from(i) * 2.0];
        let c = drawn(SIZE, SPACING, origin, [0.0, 1.0, 0.0], body);
        let bytes = image(1, i, CT_CLASS, "CT", "CT")
            .plane(origin, AXIAL, [SPACING; 2], 2.0)
            .signed(&c, 0.0, 1.0)
            .bytes(EXPLICIT);
        files.write(&format!("pet/ct/{i:02}.dcm"), bytes)?;
    }
    // Larger pixels, thicker slices and other positions than the CT.
    let (size, spacing) = (40, 4.0);
    let corner = -(size as f64 - 1.0) / 2.0 * spacing;
    for i in 1..=36 {
        let origin = [corner, corner, f64::from(i) * 3.3 - 1.0];
        let c = drawn(size, spacing, origin, [0.0, 1.0, 0.0], uptake);
        for (series, name) in [(2, "PET"), (3, "PET no weight"), (4, "PET moved")] {
            let mut d = image(series, i, PET_CLASS, "PT", name)
                .plane(origin, AXIAL, [spacing; 2], 3.3)
                .signed(&c, 0.0, 2.0)
                .set(0x0008, 0x0021, "DA", "20260602")
                .set(0x0008, 0x0031, "TM", "103000")
                .set(0x0008, 0x0022, "DA", "20260602")
                .set(0x0008, 0x0032, "TM", "103000")
                .set(0x0054, 0x1001, "CS", "BQML")
                .set(0x0054, 0x1102, "CS", "ADMIN")
                .set_bytes(0x0054, 0x0016, "OB", tracer());
            if series != 3 {
                d = d.set(0x0010, 0x1030, "DS", "70");
            }
            if series == 4 {
                d = d.set(0x0020, 0x0052, "UI", "2.25.301794261948172.3001.2");
            }
            let bytes = with_sequence(d.bytes(EXPLICIT));
            files.write(&format!("pet/{series}/{i:02}.dcm"), bytes)?;
        }
    }
    Ok(())
}

fn heart(files: &mut Files) -> std::io::Result<()> {
    for phase in 1..=PHASES {
        for i in 1..=24 {
            let origin = [-47.0, -47.0, f64::from(i) * 4.0];
            let size = 10.0 + 4.0 * f64::from(phase);
            let mut c = drawn(48, 2.0, origin, [0.0, 1.0, 0.0], |p| {
                if distance(p, [0.0, 0.0, 50.0]) < size {
                    900.0
                } else if p[0].hypot(p[1]) < 42.0 {
                    200.0
                } else {
                    0.0
                }
            });
            // Through all slices, so that every axial plane says which phase it is.
            c.text(&phase.to_string(), 24, 24, 2, 0.0);
            let image = (phase - 1) * 24 + i;
            let bytes = Dicom::new(3002, 1, image, MR_CLASS, "MR", "Cine")
                .patient("Example^Heart", "EX-3002", "19700303", "O")
                .study("20260603", "Heart")
                .plane(origin, AXIAL, [2.0; 2], 4.0)
                .set(0x0018, 0x1060, "DS", &((phase - 1) * 200).to_string())
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("heart/{image:03}.dcm"), bytes)?;
        }
    }
    Ok(())
}

fn diffusion(files: &mut Files) -> std::io::Result<()> {
    for (n, b) in [0f64, 800.0].into_iter().enumerate() {
        for i in 1..=12 {
            let origin = [-47.0, -47.0, f64::from(i) * 4.0];
            let mut c = Canvas::new(48, 48, 0.0);
            c.square(8, 8, 32, 300.0 - 100.0 * n as f32);
            c.text(&format!("{b}"), 24, 24, 2, 600.0);
            let image = n as u32 * 12 + i;
            let bytes = Dicom::new(3003, 1, image, MR_CLASS, "MR", "Diffusion")
                .patient("Example^Diffusion", "EX-3003", "19810808", "O")
                .study("20260604", "Diffusion")
                .plane(origin, AXIAL, [2.0; 2], 4.0)
                .set_bytes(0x0018, 0x9087, "FD", b.to_le_bytes().to_vec())
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("diffusion/{image:02}.dcm"), bytes)?;
        }
    }
    Ok(())
}
