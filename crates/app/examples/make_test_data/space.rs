//! For the parts `space3d`, `bodies3d`, `beat3d`, `appearance3d` and `hands3d` of the flow. Studies are numbered from 4600.
//!
//! - 4600 "Bones": a soft body with two hard balls at different depths, and a rod between them.
//!   How far they are apart is known, also in depth.
//! - 4601 "Beat": a ball that is at another place in each of five phases, and brighter each time.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

#[allow(dead_code)] // For the tests of the program.
pub const STUDIES: u32 = 2;
pub const SLICES: u32 = 64;

type Point = [f64; 3];

const SIZE: usize = 128;
const SPACING: f64 = 1.5;
const CORNER: f64 = -(SIZE as f64 - 1.0) / 2.0 * SPACING;

pub const BALL_A: Point = [-35.0, -20.0, 36.0];
pub const BALL_B: Point = [32.0, 25.0, 96.0];
pub const RADIUS: f64 = 11.0;

fn distance(p: Point, q: Point) -> f64 {
    let d: f64 = p.iter().zip(q).map(|(a, b)| (a - b).powi(2)).sum();
    d.sqrt()
}

/// From a point to the line between both balls.
fn from_rod(p: Point) -> f64 {
    let along: Point = std::array::from_fn(|i| BALL_B[i] - BALL_A[i]);
    let length: f64 = along.iter().map(|v| v * v).sum();
    let part: f64 = (0..3).map(|i| (p[i] - BALL_A[i]) * along[i]).sum();
    let part = (part / length).clamp(0.0, 1.0);
    distance(p, std::array::from_fn(|i| BALL_A[i] + part * along[i]))
}

fn body(p: Point) -> f32 {
    let [x, y, z] = p;
    if distance(p, BALL_A).min(distance(p, BALL_B)) < RADIUS {
        return 900.0;
    }
    if from_rod(p) < 3.5 {
        return 500.0;
    }
    let inside = (x / 80.0).powi(2) + (y / 58.0).powi(2) <= 1.0 && (8.0..=122.0).contains(&z);
    if inside { 40.0 } else { -1000.0 }
}

pub const PHASES: u32 = 5;
/// Of a phase, images 2.5 mm apart.
pub const BEAT_SLICES: u32 = 32;
const BEAT_SIZE: usize = 96;
const BEAT_SPACING: f64 = 1.5;
pub const BEAT_RADIUS: f64 = 12.0;

/// Where the ball is in a phase, from 0.
pub fn ball(phase: u32) -> Point {
    [-40.0 + 20.0 * f64::from(phase), 0.0, 40.0]
}

pub fn brightness(phase: u32) -> f32 {
    400.0 + 100.0 * phase as f32
}

fn beat(files: &mut Files) -> std::io::Result<()> {
    let corner = -(BEAT_SIZE as f64 - 1.0) / 2.0 * BEAT_SPACING;
    for phase in 0..PHASES {
        for i in 1..=BEAT_SLICES {
            let z = f64::from(i) * 2.5;
            let mut c = Canvas::new(BEAT_SIZE, BEAT_SIZE, -1000.0);
            c.paint(|x, y| {
                let p = [corner + x * BEAT_SPACING, corner + y * BEAT_SPACING, z];
                if distance(p, ball(phase)) < BEAT_RADIUS {
                    return Some(brightness(phase));
                }
                let body = (p[0] / 66.0).powi(2) + (p[1] / 40.0).powi(2) <= 1.0;
                (body && (6.0..=76.0).contains(&z)).then_some(20.0)
            });
            let image = phase * BEAT_SLICES + i;
            let bytes = Dicom::new(4601, 1, image, CT_CLASS, "CT", "Beat")
                .patient("Example^Beat", "EX-4601", "19620202", "O")
                .study("20260812", "Beat")
                .plane(
                    [corner, corner, z],
                    "1\\0\\0\\0\\1\\0",
                    [BEAT_SPACING; 2],
                    2.5,
                )
                .set(0x0018, 0x1060, "DS", &(phase * 150).to_string())
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("beat/{image:03}.dcm"), bytes)?;
        }
    }
    Ok(())
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    beat(&mut files)?;
    for i in 1..=SLICES {
        let z = f64::from(i) * 2.0;
        let mut c = Canvas::new(SIZE, SIZE, 0.0);
        c.paint(|x, y| Some(body([CORNER + x * SPACING, CORNER + y * SPACING, z])));
        let bytes = Dicom::new(4600, 1, i, CT_CLASS, "CT", "Bones")
            .patient("Example^Space", "EX-4600", "19660606", "O")
            .study("20260811", "Bones")
            .plane([CORNER, CORNER, z], "1\\0\\0\\0\\1\\0", [SPACING; 2], 2.0)
            .signed(&c, 0.0, 1.0)
            .bytes(EXPLICIT);
        files.write(&format!("space/{i:02}.dcm"), bytes)?;
    }
    Ok(files.count)
}
