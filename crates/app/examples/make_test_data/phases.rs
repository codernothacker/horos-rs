//! For the part `phases` of the flow. Studies are numbered from 3700.
//!
//! - 3700 "Heart in time": a cine by trigger times, stored slice by slice; a perfusion with as
//!   many slices by temporal positions, stored phase by phase; a series that the library divides
//!   because the scanner names its phases; and two b-values, which are no phases.
//!
//! The large number is the slice, the small one below it the phase, both from 1.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, MR_CLASS};
use std::path::Path;

pub const STUDIES: u32 = 1;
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
    Ok(files.count)
}
