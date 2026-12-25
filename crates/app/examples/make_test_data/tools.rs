//! For the part of the flow about filters, subtraction and the order of images. Studies are
//! numbered from 4000, and the study with PET and CT is that of the MPR part.
//!
//! - 4000 "Angiogram": frames in which contrast runs through vessels, and the patient has
//!   moved by a known way before it comes.
//! - 4001 "Order and colours": slices whose instance numbers are not in the order of their
//!   places, slices across them, pictures with known colours, and images with a VOI LUT.
//! - 4002 "Legs": CT without and with contrast, between which the patient has moved by a known
//!   way, and series that do not fit.

use super::dicom::{CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files, item};
use std::path::Path;

const XA_CLASS: &str = "1.2.840.10008.5.1.4.1.1.12.1";
const SECONDARY_CLASS: &str = "1.2.840.10008.5.1.4.1.1.7";
pub const STUDIES: u32 = 4;

pub const FRAMES: u32 = 10;
/// Pixels to the right and down that the patient has moved from this frame on, from 1.
pub const MOVED: [f64; 2] = [2.4, -1.3];
pub const MOVED_FROM: u32 = 4;
/// How much darker the middle of a filled vessel is.
pub const CONTRAST: f64 = 500.0;
pub const SIDE: usize = 384;

/// Slices with instance numbers that jump, and the distance between their places.
pub const SLICES: u32 = 12;
pub const APART: f64 = 4.0;

/// The colour of the large square in the pictures.
pub const COLOUR: [u8; 3] = [200, 40, 90];

/// The way of the patient before the series with contrast, mm, and what the contrast adds.
pub const STEPPED: [f64; 3] = [3.0, -2.0, 4.0];
pub const ENHANCED: f64 = 290.0;
/// Columns and rows of the legs, and the slices without and with contrast, 2 mm apart.
pub const LEGS: [usize; 2] = [128, 96];
pub const LEG_SLICES: [u32; 2] = [24, 20];

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    angiogram(&mut files)?;
    order(&mut files)?;
    colours(&mut files)?;
    with_table(&mut files)?;
    legs(&mut files)?;
    super::mpr::pet(&mut files)?;
    Ok(files.count)
}

/// From 1 inside of an edge to 0 outside, over about two pixels. So it can be moved by parts
/// of a pixel.
fn inside(distance: f64) -> f64 {
    1.0 / (1.0 + (distance / 0.8).exp())
}

/// The body without contrast, in pixels of the first frame.
pub fn background(x: f64, y: f64) -> f64 {
    let mut value = 2400.0 + 120.0 * (x / 47.0).sin() + 90.0 * (y / 61.0).cos();
    // Ribs, the spine with its discs, and the skull bone of a large circle.
    for i in 0..5 {
        let middle = 60.0 + 70.0 * f64::from(i) + 30.0 * ((x - 190.0) / 120.0).powi(2);
        value -= 420.0 * inside((y - middle).abs() - 9.0);
    }
    let disc = 0.5 + 0.5 * (y / 9.0).sin();
    value -= (380.0 + 160.0 * disc) * inside((x - 192.0).abs() - 22.0);
    let ring = ((x - 190.0).hypot(y - 200.0) - 165.0).abs() - 5.0;
    value - 300.0 * inside(ring)
}

/// From 0 to 1, how much of a vessel is over a pixel. `time` is how far the contrast has run.
pub fn vessels(x: f64, y: f64, time: f64) -> f64 {
    // Where the middle is at this height, and from which height on.
    let stem = 110.0 + 18.0 * (y / 40.0).sin();
    let left = stem - (300.0 - y).max(0.0) * 0.22;
    let right = stem + (260.0 - y).max(0.0) * 0.75;
    let reached = 384.0 - 60.0 * time;
    let runs = inside(reached - y);
    let one = |middle: f64, wide: f64, below: f64| {
        let round = (-((x - middle) / wide).powi(2)).exp();
        round * if y <= below { 1.0 } else { 0.0 }
    };
    let all = one(stem, 5.0, 400.0)
        .max(one(left, 3.0, 300.0))
        .max(one(right, 3.0, 260.0));
    all * runs
}

fn angiogram(files: &mut Files) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    for frame in 1..=FRAMES {
        let mut c = Canvas::new(SIDE, SIDE, 0.0);
        let time = f64::from(frame.saturating_sub(MOVED_FROM - 1));
        let [right, down] = if frame < MOVED_FROM { [0.0; 2] } else { MOVED };
        c.paint(|x, y| {
            let (x, y) = (x - right, y - down);
            let mut value = background(x, y);
            if frame >= MOVED_FROM {
                value -= CONTRAST * vessels(x, y, time);
            }
            Some(value as f32)
        });
        // Always the same noise, and another one in each frame.
        for (i, v) in c.values.iter_mut().enumerate() {
            let n = (i as u32 ^ (frame << 20)).wrapping_mul(2_654_435_761);
            *v += ((n >> 16) % 17) as f32 - 8.0;
        }
        c.text(&frame.to_string(), 356, 14, 3, 3600.0);
        bytes.extend(c.stored(0.0, 1.0));
    }
    let side = SIDE as u16;
    let file = Dicom::new(4000, 1, 1, XA_CLASS, "XA", "Contrast run")
        .patient("Example^Angiogram", "EX-4000", "19600505", "O")
        .study("20260801", "Angiogram")
        .set(0x0028, 0x1050, "DS", "2100")
        .set(0x0028, 0x1051, "DS", "2200")
        .set(0x0018, 0x1063, "DS", "250")
        .set(0x0018, 0x1164, "DS", "0.4\\0.4")
        .pixels(side, side, 1, "MONOCHROME2", 16, bytes)
        .set(0x0028, 0x0008, "IS", &FRAMES.to_string());
    files.write("angiogram/run.dcm", file.bytes(EXPLICIT))
}

fn second(series: u32, i: u32, class: &str, modality: &str, description: &str) -> Dicom {
    Dicom::new(4001, series, i, class, modality, description)
        .patient("Example^Order", "EX-4001", "19720202", "O")
        .study("20260802", "Order and colours")
}

/// The place of an image, from the feet, counted from 0.
pub fn place(instance: u32) -> u32 {
    (instance * 5) % SLICES
}

fn order(files: &mut Files) -> std::io::Result<()> {
    for i in 1..=SLICES {
        let z = f64::from(place(i)) * APART;
        let mut c = Canvas::new(128, 128, -1000.0);
        c.paint(|x, y| {
            let round = ((x - 63.5) / 55.0).powi(2) + ((y - 63.5) / 42.0).powi(2);
            // A step across the image, for filters, and a ball around one place.
            let ball = (x - 40.0).hypot(y - 60.0).hypot((z - 24.0) / 1.5) < 12.0;
            let value = if ball {
                200.0
            } else if x > 80.0 {
                120.0
            } else {
                40.0
            };
            (round < 1.0).then_some(value)
        });
        c.text(&i.to_string(), 58, 96, 3, 500.0);
        let axial = second(1, i, CT_CLASS, "CT", "Mixed order")
            .plane([-95.25, -95.25, z], "1\\0\\0\\0\\1\\0", [1.5; 2], APART)
            .signed(&c, 0.0, 1.0);
        files.write(&format!("order/{i:02}.dcm"), axial.bytes(EXPLICIT))?;
    }
    for i in 1..=3 {
        let mut c = Canvas::new(128, 96, -1000.0);
        c.paint(|x, y| (((x - 63.5) / 50.0).hypot((y - 47.5) / 40.0) < 1.0).then_some(60.0));
        c.text(&i.to_string(), 60, 40, 3, 500.0);
        let x = f64::from(i) * 20.0 - 40.0;
        let sagittal = second(2, i, CT_CLASS, "CT", "Across")
            .plane([x, -95.25, 94.0], "0\\1\\0\\0\\0\\-1", [1.5; 2], 3.0)
            .signed(&c, 0.0, 1.0);
        files.write(&format!("across/{i:02}.dcm"), sagittal.bytes(EXPLICIT))?;
    }
    Ok(())
}

fn colours(files: &mut Files) -> std::io::Result<()> {
    for i in 1..=4u32 {
        let mut words = Canvas::new(120, 120, 0.0);
        words.text(&i.to_string(), 100, 12, 3, 1.0);
        let pixel = |n: usize| {
            let (x, y) = (n % 120, n / 120);
            match () {
                _ if words.values[n] > 0.0 => [255; 3],
                _ if (10..80).contains(&x) && (20..90).contains(&y) => COLOUR,
                // One ramp for each colour.
                _ if y >= 100 => {
                    let v = (x * 2) as u8;
                    match (y - 100) / 7 {
                        0 => [v, 0, 0],
                        1 => [0, v, 0],
                        _ => [0, 0, v],
                    }
                }
                _ => [30; 3],
            }
        };
        let bytes = (0..120 * 120).flat_map(pixel).collect();
        let picture =
            second(3, i, SECONDARY_CLASS, "OT", "Colours").pixels(120, 120, 3, "RGB", 8, bytes);
        files.write(&format!("colours/{i}.dcm"), picture.bytes(EXPLICIT))?;
    }
    Ok(())
}

/// Whole HU at a place of the patient, mm: two legs with bone, and fat around them.
pub fn leg(x: f64, y: f64, z: f64) -> f64 {
    let one = |middle: f64| {
        let [x, y] = [x - middle, y];
        let bone = x.hypot(y - 0.1 * z);
        match x.hypot(y * 0.9) {
            _ if bone < 5.0 => 150.0,
            _ if bone < 9.0 => 900.0,
            r if r < 22.0 => 50.0 + (0.7 * x).sin().round() * 4.0,
            r if r < 27.0 => -100.0,
            _ => -1000.0,
        }
    };
    one(-30.0).max(one(30.0))
}

/// The arteries beside the bones.
pub fn is_artery(x: f64, y: f64) -> bool {
    [-30.0, 30.0]
        .iter()
        .any(|m| (x - m - 12.0).hypot(y - 3.0) < 3.2)
}

fn legs(files: &mut Files) -> std::io::Result<()> {
    let [wide, high] = LEGS;
    let corner = LEGS.map(|n| -(n as f64) / 2.0);
    let mut series =
        |number: u32, name: &str, count: u32, apart: f64, medium: bool, frame: &str| {
            for i in 1..=count {
                let z = f64::from(i - 1) * apart;
                let mut c = Canvas::new(wide, high, -1000.0);
                c.paint(|x, y| {
                    let [x, y] = [corner[0] + x, corner[1] + y];
                    if !medium {
                        return Some(leg(x, y, z) as f32);
                    }
                    let [x, y, z] = [x - STEPPED[0], y - STEPPED[1], z - STEPPED[2]];
                    let more = if is_artery(x, y) { ENHANCED } else { 0.0 };
                    Some((leg(x, y, z) + more) as f32)
                });
                let mut file = Dicom::new(4002, number, i, CT_CLASS, "CT", name)
                    .patient("Example^Vessels", "EX-4002", "19550303", "O")
                    .study("20260803", "Legs")
                    .plane(
                        [corner[0], corner[1], z],
                        "1\\0\\0\\0\\1\\0",
                        [1.0; 2],
                        apart,
                    )
                    .signed(&c, 0.0, 1.0);
                if !frame.is_empty() {
                    file = file.set(0x0020, 0x0052, "UI", frame);
                }
                files.write(&format!("legs/{number}-{i:02}.dcm"), file.bytes(EXPLICIT))?;
            }
            Ok::<_, std::io::Error>(())
        };
    series(1, "Without contrast", LEG_SLICES[0], 2.0, false, "")?;
    series(2, "With contrast", LEG_SLICES[1], 2.0, true, "")?;
    series(3, "Thick slices", 10, 5.0, false, "")?;
    series(4, "Other frame", LEG_SLICES[0], 2.0, false, "2.25.4002004")
}

/// The table is the square root, so that the image is brighter than with the window beside it.
fn with_table(files: &mut Files) -> std::io::Result<()> {
    let table = (0..256u32).map(|v| ((f64::from(v) * 255.0).sqrt()).round() as u16);
    let data: Vec<u8> = table.flat_map(u16::to_le_bytes).collect();
    let numbers = [256u16, 0, 8].map(u16::to_le_bytes).concat();
    let lut = item(&[
        (0x0028, 0x3002, "US", &numbers),
        (0x0028, 0x3003, "LO", b"Square root "),
        (0x0028, 0x3006, "OW", &data),
    ]);
    for i in 1..=2 {
        let mut c = Canvas::new(256, 128, 0.0);
        c.paint(|x, _| Some(x as f32));
        c.text(&i.to_string(), 24, 24, 4, 255.0);
        let bytes = c.stored(0.0, 1.0);
        let image = second(4, i, DX_CLASS, "DX", "With a table")
            .set(0x0028, 0x1050, "DS", "128")
            .set(0x0028, 0x1051, "DS", "256")
            .set_bytes(0x0028, 0x3010, "SQ", lut.clone())
            .pixels(256, 128, 1, "MONOCHROME2", 16, bytes);
        files.write(&format!("table/{i}.dcm"), image.bytes(EXPLICIT))?;
    }
    Ok(())
}
