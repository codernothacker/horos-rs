//! For the part `fly` of the flow and the tests of 3D Endoscopy: study 4100 "Hollow". A body
//! with a bent tube of air that has folds, as in a colon, and a bent vessel with contrast. The
//! middle of both is known: two straight legs and half a circle between them.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

pub const STUDIES: u32 = 1;

type Point = [f64; 3];

const SIZE: usize = 120;
const SLICES: u32 = 90;
const SPACING: f64 = 1.2;
const CORNER: f64 = -(SIZE as f64 - 1.0) / 2.0 * SPACING;

/// Of the half circle, in mm.
pub const BEND: f64 = 34.0;
/// Where the legs begin and end, and where the half circle does.
const LOW: f64 = 22.0;
const HIGH: f64 = 52.0;
/// The planes of the two middles.
pub const AIR_Y: f64 = -13.0;
pub const VESSEL_Y: f64 = 19.0;
pub const AIR_RADIUS: f64 = 9.0;
pub const VESSEL_RADIUS: f64 = 4.0;

/// The middle of a tube at a part of its way, 0 to 1.
pub fn middle(part: f64, y: f64) -> Point {
    let (leg, bend) = (HIGH - LOW, std::f64::consts::PI * BEND);
    let at = part * (2.0 * leg + bend);
    if at < leg {
        return [-BEND, y, LOW + at];
    }
    if at > leg + bend {
        return [BEND, y, HIGH - (at - leg - bend)];
    }
    let (sin, cos) = ((at - leg) / BEND).sin_cos();
    [-BEND * cos, y, HIGH + BEND * sin]
}

/// How far a point is from the middle of a tube, and how far along the way.
pub fn from_middle([x, y, z]: Point, plane: f64) -> [f64; 2] {
    let (leg, bend) = (HIGH - LOW, std::f64::consts::PI * BEND);
    let (across, along) = if z > HIGH {
        let angle = (z - HIGH).atan2(-x);
        (x.hypot(z - HIGH) - BEND, leg + angle * BEND)
    } else {
        let along = z.max(LOW) - LOW;
        let below = (LOW - z).max(0.0);
        let across = (x.abs() - BEND).hypot(below);
        let whole = 2.0 * leg + bend;
        (across, if x < 0.0 { along } else { whole - along })
    };
    [across.hypot(y - plane), along]
}

fn hollow(p: Point) -> f32 {
    let [x, y, z] = p;
    if (x / 62.0).powi(2) + (y / 42.0).powi(2) > 1.0 || !(6.0..=100.0).contains(&z) {
        return -1000.0;
    }
    let [far, along] = from_middle(p, AIR_Y);
    // Folds, each 14 mm.
    let fold = (std::f64::consts::PI * along / 14.0).sin().powi(8);
    if far < AIR_RADIUS - 2.6 * fold {
        return -950.0;
    }
    let [far, _] = from_middle(p, VESSEL_Y);
    if far < VESSEL_RADIUS {
        return 380.0;
    }
    40.0
}

/// Edges with a third of the way inside, as in real images.
fn soft([x, y, z]: Point) -> f32 {
    let mut sum = 0.0;
    for i in 0..27 {
        let by = |n: i32| f64::from(i / n % 3 - 1) * SPACING / 3.0;
        sum += hollow([x + by(1), y + by(3), z + by(9)]);
    }
    sum / 27.0
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for i in 1..=SLICES {
        let z = f64::from(i) * SPACING;
        let mut c = Canvas::new(SIZE, SIZE, 0.0);
        c.paint(|x, y| Some(soft([CORNER + x * SPACING, CORNER + y * SPACING, z])));
        let bytes = Dicom::new(4100, 1, i, CT_CLASS, "CT", "Hollow organs")
            .patient("Example^Hollow", "EX-4100", "19660606", "O")
            .study("20260703", "Hollow")
            .plane(
                [CORNER, CORNER, z],
                "1\\0\\0\\0\\1\\0",
                [SPACING; 2],
                SPACING,
            )
            .signed(&c, 0.0, 1.0)
            .bytes(EXPLICIT);
        files.write(&format!("hollow/{i:02}.dcm"), bytes)?;
    }
    Ok(files.count)
}
