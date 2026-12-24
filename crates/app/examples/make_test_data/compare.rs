//! For the part `compare` of the flow. Studies are numbered from 10000. All are of one body,
//! and each axial slice carries its height in the body in mm, so that a picture proves that two
//! studies show the same place.
//!
//! - 10000 "Now", and 10001 "Same coordinates", which also has sagittal slices: one frame of
//!   reference, with slices 5 and 2.5 mm apart.
//! - 10002 "Other coordinates": another frame of reference, 690 mm lower, with slices 3 mm
//!   apart, pixels of half the size and another part of the body in the middle.
//! - 10003 "Without positions", and 10004 "Sagittal only", with another name of the patient.
//! - 10005 "Other kind": MR, so it is not offered for a CT.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, MR_CLASS};
use std::path::Path;

pub const STUDIES: u32 = 6;
/// Position of a place in 10002 minus that in the other studies, in mm.
pub const OFFSET: f64 = -690.0;

const AXIAL: &str = "1\\0\\0\\0\\1\\0";
const SAGITTAL: &str = "0\\1\\0\\0\\0\\-1";
const SHARED: &str = "2.25.301794261948172.10000.1";

/// Where the middle of an image is in the body, and its size.
struct View {
    middle: [f64; 2],
    pixels: usize,
    mm: f64,
}

/// At a height in the body.
fn axial(view: &View, height: f64) -> Canvas {
    let mut c = Canvas::new(view.pixels, view.pixels, -1000.0);
    let half = view.pixels as f64 / 2.0;
    let at = |x: f64, y: f64| {
        let mm = |v: f64| (v + 0.5 - half) * view.mm;
        [mm(x) + view.middle[0], mm(y) + view.middle[1]]
    };
    c.paint(|x, y| {
        let [x, y] = at(x, y);
        let body = (x / 100.0).powi(2) + (y / 72.0).powi(2) < 1.0;
        // A round object that is thickest at 75 mm.
        let round = (x + 45.0).powi(2) + (y + 25.0).powi(2) + ((height - 75.0) / 2.5).powi(2);
        let spine = x.abs() < 12.0 && (40.0..62.0).contains(&y);
        match () {
            _ if round < 18.0 * 18.0 => Some(160.0),
            _ if spine => Some(600.0),
            _ if body => Some(30.0),
            _ => None,
        }
    });
    let text = (height.round() as i64).to_string();
    let place = |i: usize| (half - view.middle[i] / view.mm) as usize;
    let scale = (6.0 / view.mm) as usize;
    c.text(&text, place(0), place(1), scale, 350.0);
    c
}

/// From left to right through the body.
fn sagittal(x: f64) -> Canvas {
    let mut c = Canvas::new(96, 96, -1000.0);
    c.paint(|column, row| {
        let (y, z) = (column * 2.0 - 95.0, 150.0 - row * 2.0);
        let body = (x / 100.0).powi(2) + (y / 72.0).powi(2) < 1.0 && (0.0..=150.0).contains(&z);
        let round = (x + 45.0).powi(2) + (y + 25.0).powi(2) + ((z - 75.0) / 2.5).powi(2);
        match () {
            _ if round < 18.0 * 18.0 => Some(160.0),
            _ if body => Some(30.0),
            _ => None,
        }
    });
    c
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let anna = |d: Dicom| d.patient("Compare^Anna", "EX-1000", "19600203", "F");
    let wide = View {
        middle: [0.0, 0.0],
        pixels: 128,
        mm: 2.0,
    };
    // First slice, distance between slices, and their number.
    for (study, date, name, first, step, count) in [
        (10000, "20260601", "Now", 0.0, 5.0, 30),
        (10001, "20251201", "Same coordinates", 10.0, 2.5, 50),
    ] {
        for i in 0..count {
            let height = first + step * f64::from(i);
            let slice = anna(Dicom::new(study, 1, i + 1, CT_CLASS, "CT", "Axial"))
                .study(date, name)
                .plane([-127.0, -127.0, height], AXIAL, [2.0, 2.0], step)
                .set(0x0020, 0x0052, "UI", SHARED)
                .set(0x0028, 0x1050, "DS", "40")
                .set(0x0028, 0x1051, "DS", "700")
                .signed(&axial(&wide, height), -1000.0, 1.0);
            files.write(&format!("{study}/a{i:02}.dcm"), slice.bytes(EXPLICIT))?;
        }
    }
    let near = View {
        middle: [20.0, 10.0],
        pixels: 256,
        mm: 1.0,
    };
    for i in 0..60 {
        let height = 3.0 * f64::from(i);
        let slice = anna(Dicom::new(10002, 1, i + 1, CT_CLASS, "CT", "Axial"))
            .study("20250301", "Other coordinates")
            .plane([-107.5, -117.5, height + OFFSET], AXIAL, [1.0, 1.0], 3.0)
            .set(0x0028, 0x1050, "DS", "40")
            .set(0x0028, 0x1051, "DS", "700")
            .signed(&axial(&near, height), -1000.0, 1.0);
        files.write(&format!("10002/{i:02}.dcm"), slice.bytes(EXPLICIT))?;
    }
    for i in 0..5 {
        let slice = anna(Dicom::new(10003, 1, i + 1, CT_CLASS, "CT", "Axial"))
            .study("20240601", "Without positions")
            .set(0x0028, 0x0030, "DS", "2\\2")
            .set(0x0028, 0x1050, "DS", "40")
            .set(0x0028, 0x1051, "DS", "700")
            .signed(&axial(&wide, 30.0 * f64::from(i)), -1000.0, 1.0);
        files.write(&format!("10003/{i:02}.dcm"), slice.bytes(EXPLICIT))?;
    }
    for i in 0..20 {
        let x = -57.0 + 6.0 * f64::from(i);
        for (study, date, name) in [
            (10001, "20251201", "Same coordinates"),
            (10004, "20230601", "Sagittal only"),
        ] {
            let slice = Dicom::new(study, 2, i + 1, CT_CLASS, "CT", "Sagittal")
                .study(date, name)
                .plane([x, -95.0, 150.0], SAGITTAL, [2.0, 2.0], 6.0)
                .set(0x0028, 0x1050, "DS", "40")
                .set(0x0028, 0x1051, "DS", "700")
                .signed(&sagittal(x), -1000.0, 1.0);
            let slice = if study == 10001 {
                anna(slice).set(0x0020, 0x0052, "UI", SHARED)
            } else {
                slice.patient("Compare^Berta", "EX-1000", "19600203", "F")
            };
            files.write(&format!("{study}/s{i:02}.dcm"), slice.bytes(EXPLICIT))?;
        }
    }
    let slice = anna(Dicom::new(10005, 1, 1, MR_CLASS, "MR", "Axial"))
        .study("20260101", "Other kind")
        .plane([-127.0, -127.0, 0.0], AXIAL, [2.0, 2.0], 5.0)
        .set(0x0028, 0x1050, "DS", "40")
        .set(0x0028, 0x1051, "DS", "700")
        .signed(&axial(&wide, 0.0), -1000.0, 1.0);
    files.write("10005/1.dcm", slice.bytes(EXPLICIT))?;
    Ok(files.count)
}
