//! For the part `phases` of the flow. Studies are numbered from 3700.
//!
//! - 3700 "Heart in time": a cine by trigger times, stored slice by slice; a perfusion with as
//!   many slices by temporal positions, stored phase by phase; a series that the library divides
//!   because the scanner names its phases; and two b-values, which are no phases.
//! - 3701 "True size": a square of 10 cm in a CT whose three images have pixels of 0.5 mm and one
//!   more series with pixels of 1 mm, the same in a projection with its size at the detector, and
//!   in an image without any size.
//!
//! - 3702 "Side by side": five series that scroll together in other ways than by place, of 12, 6, 4,
//!   3 and 2 images. The second one is coronal and lies in another frame of reference.
//!
//! The large number is the slice, the small one below it the phase, both from 1.

use super::dicom::{CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files, MR_CLASS};
use std::path::Path;

pub const STUDIES: u32 = 3;
/// Millimetres of the square of 3701.
pub const SQUARE: f64 = 100.0;
pub const SLICES: u32 = 6;
/// Of the cine and of the perfusion.
pub const PHASES: u32 = 12;
/// Of the series that the library divides.
pub const NAMED: u32 = 4;
/// Milliseconds from one phase of the cine to the next.
pub const STEP: u32 = 60;

const SIDE: usize = 128;
const SPACING: f64 = 2.0;
const GAP: f64 = 8.0;
const AXIAL: &str = "1\\0\\0\\0\\1\\0";

/// How wide the heart is in a phase, in pixels.
fn radius(phase: u32, phases: u32) -> f64 {
    let part = f64::from(phase - 1) / f64::from(phases);
    24.0 + 9.0 * (std::f64::consts::TAU * part).cos()
}

fn picture(slice: u32, phase: u32, phases: u32, blood: f32) -> Canvas {
    let mut c = Canvas::new(SIDE, SIDE, 0.0);
    let from = |x: f64, y: f64, at: [f64; 2]| ((x - at[0]).powi(2) + (y - at[1]).powi(2)).sqrt();
    let inner = radius(phase, phases) - 2.0 * f64::from(slice.abs_diff(3));
    c.paint(|x, y| {
        let body = ((x - 64.0) / 60.0).powi(2) + ((y - 64.0) / 48.0).powi(2) < 1.0;
        let heart = from(x, y, [74.0, 64.0]);
        match () {
            _ if heart < inner => Some(blood),
            _ if heart < 38.0 => Some(420.0),
            _ if body => Some(180.0 + (x * 0.35) as f32),
            _ => None,
        }
    });
    c.text(&slice.to_string(), 24, 58, 5, 1000.0);
    c.text(&phase.to_string(), 24, 84, 2, 1000.0);
    c
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let image = |series, i, class: &str, modality: &str, what: &str, slice: u32| {
        let half = (SIDE as f64 - 1.0) / 2.0 * SPACING;
        let origin = [-half, -half, f64::from(slice) * GAP];
        Dicom::new(3700, series, i, class, modality, what)
            .patient("Example^Time", "EX-3700", "19600606", "F")
            .study("20260603", "Heart in time")
            .plane(origin, AXIAL, [SPACING; 2], GAP)
    };
    for slice in 1..=SLICES {
        for phase in 1..=PHASES {
            // Slice by slice.
            let i = (slice - 1) * PHASES + phase;
            let bytes = image(1, i, MR_CLASS, "MR", "Cine", slice)
                .set(0x0018, 0x1060, "DS", &((phase - 1) * STEP).to_string())
                .signed(&picture(slice, phase, PHASES, 900.0), 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("cine/{i:03}.dcm"), bytes)?;
            // Phase by phase, with contrast that comes and goes.
            let i = (phase - 1) * SLICES + slice;
            let contrast = 1.0 - (f64::from(phase) - 5.0).abs() / 8.0;
            let picture = picture(slice, phase, PHASES * 100, (900.0 * contrast) as f32);
            let bytes = image(2, i, MR_CLASS, "MR", "Perfusion", slice)
                .set(0x0020, 0x0100, "IS", &phase.to_string())
                .set(0x0020, 0x0105, "IS", &PHASES.to_string())
                .signed(&picture, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("perfusion/{i:03}.dcm"), bytes)?;
        }
        for phase in 1..=NAMED {
            let i = (phase - 1) * SLICES + slice;
            let bytes = image(3, i, CT_CLASS, "CT", "Named phases", slice)
                .set(0x0018, 0x0022, "CS", &format!("TP{phase:02}"))
                .set(0x0018, 0x1060, "DS", &(phase * 100).to_string())
                .signed(&picture(slice, phase, NAMED, 800.0), 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("named/{i:03}.dcm"), bytes)?;
        }
        for (k, b) in [0, 1000].into_iter().enumerate() {
            let i = (slice - 1) * 2 + k as u32 + 1;
            let bytes = image(4, i, MR_CLASS, "MR", "Diffusion", slice)
                .set_bytes(0x0018, 0x9087, "FD", f64::from(b).to_le_bytes().to_vec())
                .signed(&picture(slice, k as u32 + 1, 2, 700.0), 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("diffusion/{i:03}.dcm"), bytes)?;
        }
    }
    true_size(&mut files)?;
    side_by_side(&mut files)?;
    Ok(files.count)
}

/// A bright square of `side` pixels.
fn known_square(pixels: usize, side: usize) -> Canvas {
    let mut c = Canvas::new(pixels, pixels, 60.0);
    let from = (pixels - side) / 2;
    c.square(from, from, side, 800.0);
    c.text("100", from + side / 5, pixels / 2, side / 50, 200.0);
    c
}

/// The numbers of the images in the series of 3702.
pub const COUNTS: [u32; 5] = [12, 6, 4, 3, 2];

fn side_by_side(files: &mut Files) -> std::io::Result<()> {
    let names = ["Twelve", "Six coronal", "Four", "Three", "Two"];
    for (k, (name, count)) in names.into_iter().zip(COUNTS).enumerate() {
        let series = k as u32 + 1;
        for i in 1..=count {
            let half = (SIDE as f64 - 1.0) / 2.0 * SPACING;
            let place = f64::from(i) * GAP;
            let (origin, plane) = match series {
                2 => ([-half, place, half], "1\\0\\0\\0\\0\\-1"),
                _ => ([-half, -half, place], AXIAL),
            };
            let mut c = Canvas::new(SIDE, SIDE, 0.0);
            c.paint(|x, y| {
                let from = ((x - 64.0) / 60.0).powi(2) + ((y - 64.0) / 48.0).powi(2);
                (from < 1.0).then_some(180.0 + (x * 0.35) as f32)
            });
            c.text(&i.to_string(), 64, 64, 8, 1000.0);
            let mut image = Dicom::new(3702, series, i, CT_CLASS, "CT", name)
                .patient("Example^Together", "EX-3702", "19800808", "F")
                .study("20260602", "Side by side")
                .plane(origin, plane, [SPACING; 2], GAP);
            if series == 2 {
                image = image.set(0x0020, 0x0052, "UI", "2.25.301794261948172.3702.2");
            }
            let bytes = image.signed(&c, 0.0, 1.0).bytes(EXPLICIT);
            files.write(&format!("side-{series}/{i:02}.dcm"), bytes)?;
        }
    }
    Ok(())
}

fn true_size(files: &mut Files) -> std::io::Result<()> {
    let image = |series, i, class: &str, modality: &str, what: &str| {
        Dicom::new(3701, series, i, class, modality, what)
            .patient("Example^Ruler", "EX-3701", "19700707", "M")
            .study("20260604", "True size")
    };
    for (series, name, spacing) in [(1, "Half millimetres", 0.5), (2, "Millimetres", 1.0)] {
        for i in 1..=3 {
            let origin = [0.0, 0.0, f64::from(i) * 5.0];
            let c = known_square((160.0 / spacing) as usize, (SQUARE / spacing) as usize);
            let bytes = image(series, i, CT_CLASS, "CT", name)
                .plane(origin, AXIAL, [spacing; 2], 5.0)
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("size-{series}/{i}.dcm"), bytes)?;
        }
    }
    let detector = image(3, 1, DX_CLASS, "DX", "At the detector")
        .set(0x0018, 0x1164, "DS", "0.5\\0.5")
        .signed(&known_square(320, 200), 0.0, 1.0);
    let bare =
        image(4, 1, DX_CLASS, "DX", "Without a size").signed(&known_square(320, 200), 0.0, 1.0);
    files.write("size-3/1.dcm", detector.bytes(EXPLICIT))?;
    files.write("size-4/1.dcm", bare.bytes(EXPLICIT))
}
