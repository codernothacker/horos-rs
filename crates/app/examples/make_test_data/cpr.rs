//! For the part `cpr` of the flow. Studies are numbered from 5000.
//!
//! 5000 "Curved": a tube along half a circle in a plane oblique to all axes. Its ends are flat,
//! so that its length and its diameter are both known. Once whole and once interrupted.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::f64::consts::PI;
use std::path::Path;

pub const STUDIES: u32 = 1;

/// Of the circle, mm.
pub const RADIUS: f64 = 40.0;
/// Inner diameter of the tube, mm.
pub const LUMEN: f64 = 12.0;
/// Values in the tube and around it.
pub const FULL: f32 = 300.0;
pub const AROUND: f32 = 40.0;
/// The path begins and ends this far beyond the tube, mm.
pub const BEYOND: f64 = 8.0;

type Point = [f64; 3];

const CENTER: Point = [0.0, 10.0, 45.0];
/// From the center to the start, and the direction in which the tube starts.
const U: Point = [0.8, 0.36, 0.48];
const V: Point = [0.0, -0.8, 0.6];

/// Along the middle of the tube.
pub fn length() -> f64 {
    PI * RADIUS
}

/// The middle of the tube at a distance from its start. Before and after it the line is
/// straight.
pub fn middle(along: f64) -> Point {
    let part = along.clamp(0.0, length());
    let (sin, cos) = (part / RADIUS).sin_cos();
    let rest = along - part;
    std::array::from_fn(|i| {
        CENTER[i] + U[i] * (RADIUS * cos - rest * sin) + V[i] * (RADIUS * sin + rest * cos)
    })
}

/// Points for a path through the whole tube and a little beyond its ends.
pub fn path() -> Vec<Point> {
    let inside = (0..=12).map(|i| length() * f64::from(i) / 12.0);
    let before = [-BEYOND, -BEYOND / 2.0];
    let after = [length() + BEYOND / 2.0, length() + BEYOND];
    let all = before.into_iter().chain(inside).chain(after);
    all.map(middle).collect()
}

fn dot(a: Point, b: Point) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Smooth over one millimetre, as voxels are that only partly lie in something.
fn value(p: Point, interrupted: bool) -> f32 {
    if (p[0] / 48.0).powi(2) + (p[1] / 46.0).powi(2) > 1.0 {
        return -1000.0;
    }
    let d: Point = std::array::from_fn(|i| p[i] - CENTER[i]);
    let (u, v) = (dot(d, U), dot(d, V));
    let off = (dot(d, d) - u * u - v * v).max(0.0).sqrt();
    let beside = (u.hypot(v) - RADIUS).hypot(off);
    let along = v.atan2(u);
    let mut inside = LUMEN / 2.0 - beside;
    // `v` is the distance from the flat ends.
    inside = inside.min(v);
    if interrupted {
        let gap = (along - PI / 2.0).abs() - 0.18;
        inside = inside.min(gap * RADIUS);
    }
    let share = (inside + 0.5).clamp(0.0, 1.0) as f32;
    AROUND + share * (FULL - AROUND)
}

const SIZE: usize = 104;
const THICK: f64 = 1.25;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let corner = -(SIZE as f64 - 1.0) / 2.0;
    for (series, name) in [(1, "Curved tube"), (2, "Interrupted tube")] {
        for i in 1..=72 {
            let z = f64::from(i) * THICK;
            let mut c = Canvas::new(SIZE, SIZE, 0.0);
            c.paint(|x, y| Some(value([corner + x, corner + y, z], series == 2)));
            let bytes = Dicom::new(5000, series, i, CT_CLASS, "CT", name)
                .patient("Example^Curved", "EX-5000", "19600606", "O")
                .study("20260701", "Curved")
                .plane([corner, corner, z], "1\\0\\0\\0\\1\\0", [1.0; 2], THICK)
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("curved/{series}/{i:02}.dcm"), bytes)?;
        }
    }
    Ok(files.count)
}
