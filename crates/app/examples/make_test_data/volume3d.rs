//! For the part `volume3d` of the flow. Studies are numbered from 4000.
//!
//! - 4000 "Solid": a soft body with a cube, a sphere, a thin tube and an airway in it, and
//!   around it one letter for each side of the patient, which can be read from that side. A bright square in
//!   the first slice and one in the last show whether all slices are drawn. Once as straight
//!   slices, once with a tilted gantry, and one slice alone, which is no volume.
//! - 4001 "Two volumes": two b-values at each position.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, MR_CLASS};
use std::path::Path;

pub const STUDIES: u32 = 2;
pub const SLICES: u32 = 70;

type Point = [f64; 3];

/// Only in the first and only in the last slice, 5 mm wide.
pub const FIRST: Point = [-70.0, -70.0, 2.0];
pub const LAST: Point = [70.0, 70.0, 140.0];
pub const MARKER_HU: f32 = 3000.0;
pub const SPHERE: Point = [22.0, -8.0, 90.0];
pub const SPHERE_RADIUS: f64 = 13.0;
/// The middle of the cube, 24 mm wide.
pub const CUBE: Point = [-20.0, 6.0, 45.0];

/// 5 columns and 7 rows, the upper row first and the left column in the highest bit.
const LETTERS: [(char, [u8; 7]); 6] = [
    (
        'A',
        [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
    ),
    (
        'P',
        [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
    ),
    (
        'L',
        [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
    ),
    (
        'R',
        [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
    ),
    (
        'H',
        [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
    ),
    (
        'F',
        [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
    ),
];
/// Millimetres of one dot.
const DOT: f64 = 4.0;

/// Whether a letter has a dot at a place, in mm to the right of and below its middle.
fn inked(letter: char, right: f64, down: f64) -> bool {
    let (column, row) = (right / DOT + 2.5, down / DOT + 3.5);
    let rows = LETTERS.iter().find(|l| l.0 == letter).map(|l| l.1);
    let inside = (0.0..5.0).contains(&column) && (0.0..7.0).contains(&row);
    inside && rows.is_some_and(|r| r[row as usize] >> (4 - column as usize) & 1 == 1)
}

/// In patient coordinates: x to the left, y to the back, z to the head.
fn letter_at([x, y, z]: Point) -> bool {
    let at = |v: f64, middle: f64| (v - middle).abs() <= 3.0;
    // Those of opposite sides lie beside each other, so that neither hides the other.
    (at(y, -62.0) && inked('A', x + 25.0, 70.0 - z))
        || (at(y, 62.0) && inked('P', 25.0 - x, 70.0 - z))
        || (at(x, 66.0) && inked('L', y + 25.0, 70.0 - z))
        || (at(x, -66.0) && inked('R', 25.0 - y, 70.0 - z))
        || (at(z, 132.0) && inked('H', -20.0 - x, y))
        || (at(z, 10.0) && inked('F', x - 20.0, y))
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

fn solid(p: Point) -> f32 {
    let [x, y, z] = p;
    if letter_at(p) {
        return 900.0;
    }
    if (x / 50.0).powi(2) + (y / 40.0).powi(2) > 1.0 || !(20.0..=120.0).contains(&z) {
        return -1000.0;
    }
    if (0..3).all(|i| (p[i] - CUBE[i]).abs() <= 12.0) {
        return 700.0;
    }
    if distance(p, SPHERE) < SPHERE_RADIUS {
        return 500.0;
    }
    if from_line(p, [4.0, -22.0, 30.0], [4.0, -16.0, 112.0]) < 5.0 {
        return -950.0;
    }
    if from_line(p, [-35.0, -20.0, 100.0], [30.0, 22.0, 35.0]) < 1.6 {
        return 400.0;
    }
    40.0
}

const AXIAL: &str = "1\\0\\0\\0\\1\\0";
const SIZE: usize = 104;
const SPACING: f64 = 1.6;
const CORNER: f64 = -(SIZE as f64 - 1.0) / 2.0 * SPACING;

/// Pixels of a plane, from what is at each place.
fn drawn(origin: Point, column: Point) -> Canvas {
    let mut c = Canvas::new(SIZE, SIZE, 0.0);
    c.paint(|x, y| {
        let mut p: Point = std::array::from_fn(|i| origin[i] + column[i] * y * SPACING);
        p[0] += x * SPACING;
        Some(solid(p))
    });
    c
}

fn mark(c: &mut Canvas, [x, y, _]: Point) {
    let pixel = |v: f64| ((v - CORNER) / SPACING).round() as usize - 1;
    c.square(pixel(x), pixel(y), 3, MARKER_HU);
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let ct = |series, i, description: &str| {
        Dicom::new(4000, series, i, CT_CLASS, "CT", description)
            .patient("Example^Solid", "EX-4000", "19700707", "O")
            .study("20260701", "Solid")
    };
    for i in 1..=SLICES {
        let z = f64::from(i) * 2.0;
        let origin = [CORNER, CORNER, z];
        let mut c = drawn(origin, [0.0, 1.0, 0.0]);
        if i == 1 {
            mark(&mut c, FIRST);
        }
        if i == SLICES {
            mark(&mut c, LAST);
        }
        let straight = |series, name| {
            ct(series, i, name)
                .plane(origin, AXIAL, [SPACING; 2], 2.0)
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT)
        };
        files.write(&format!("solid/{i:02}.dcm"), straight(1, "Straight"))?;
        if i == 30 {
            files.write("solid-single.dcm", straight(3, "One slice"))?;
        }
        // The table moves along z, and the gantry leans by 15 degrees.
        let (sin, cos) = 15f64.to_radians().sin_cos();
        let origin = [CORNER, CORNER * cos, z - CORNER * sin];
        let column = [0.0, cos, -sin];
        let c = drawn(origin, column);
        let directions = format!("1\\0\\0\\0\\{:.8}\\{:.8}", column[1], column[2]);
        let bytes = ct(2, i, "Tilted")
            .plane(origin, &directions, [SPACING; 2], 2.0)
            .signed(&c, 0.0, 1.0)
            .bytes(EXPLICIT);
        files.write(&format!("solid-tilted/{i:02}.dcm"), bytes)?;
    }
    two_volumes(&mut files)?;
    Ok(files.count)
}

fn two_volumes(files: &mut Files) -> std::io::Result<()> {
    for (n, b) in [0f64, 800.0].into_iter().enumerate() {
        for i in 1..=24 {
            let mut c = Canvas::new(48, 48, 0.0);
            if (4..=20).contains(&i) {
                c.square(8 + 8 * n, 8, 24, 300.0 - 100.0 * n as f32);
            }
            let image = n as u32 * 24 + i;
            let bytes = Dicom::new(4001, 1, image, MR_CLASS, "MR", "Diffusion")
                .patient("Example^Volumes", "EX-4001", "19810808", "O")
                .study("20260702", "Two volumes")
                .plane([-47.0, -47.0, f64::from(i) * 4.0], AXIAL, [2.0; 2], 4.0)
                .set_bytes(0x0018, 0x9087, "FD", b.to_le_bytes().to_vec())
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("two-volumes/{image:02}.dcm"), bytes)?;
        }
    }
    Ok(())
}
