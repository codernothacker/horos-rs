//! For the shutter part of the flow. The study has the number 9910.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use std::path::Path;

/// In the library.
pub const STUDIES: u32 = 1;
pub const WIDTH: usize = 240;
pub const HEIGHT: usize = 180;

/// Light everywhere, so that what is covered is seen.
fn image(series: u32, number: u32, name: &str) -> Dicom {
    let mut canvas = Canvas::new(WIDTH, HEIGHT, 0.0);
    canvas.paint(|x, y| Some((400.0 + 2.0 * x + y) as f32));
    canvas.square(110, 80, 20, 0.0);
    canvas.text(&number.to_string(), 120, 60, 4, 0.0);
    canvas.text(&series.to_string(), 20, 20, 3, 0.0);
    Dicom::new(9910, series, number, CT_CLASS, "CT", name)
        .patient("Example^Shutter", "EX-9910", "19700101", "O")
        .study("20260915", "Shutters")
        .set(0x0028, 0x1050, "DS", "600")
        .set(0x0028, 0x1051, "DS", "900")
        .signed(&canvas, 0.0, 1.0)
}

fn us(set: Dicom, group: u16, element: u16, value: u16) -> Dicom {
    set.set_bytes(group, element, "US", value.to_le_bytes().to_vec())
}

fn rectangle(set: Dicom) -> Dicom {
    set.set(0x0018, 0x1602, "IS", "41")
        .set(0x0018, 0x1604, "IS", "200")
        .set(0x0018, 0x1606, "IS", "31")
        .set(0x0018, 0x1608, "IS", "150")
}

fn circle(set: Dicom) -> Dicom {
    set.set(0x0018, 0x1610, "IS", "91\\121")
        .set(0x0018, 0x1612, "IS", "75")
}

fn polygon(set: Dicom) -> Dicom {
    set.set(0x0018, 0x1620, "IS", "11\\121\\91\\221\\171\\121\\91\\21")
}

/// An ellipse is free, and the group 6000 is what lies around it.
fn bitmap(set: Dicom) -> Dicom {
    let mut bits = vec![0; (WIDTH * HEIGHT).div_ceil(16) * 2];
    for i in 0..WIDTH * HEIGHT {
        let x = ((i % WIDTH) as f64 - 120.0) / 100.0;
        let y = ((i / WIDTH) as f64 - 90.0) / 60.0;
        if x * x + y * y > 1.0 {
            bits[i / 8] |= 1 << (i % 8);
        }
    }
    let set = us(set, 0x6000, 0x0010, HEIGHT as u16);
    let set = us(set, 0x6000, 0x0011, WIDTH as u16);
    let set = us(set, 0x6000, 0x0100, 1);
    let set = us(set, 0x6000, 0x0102, 0);
    let set = set.set(0x6000, 0x0040, "CS", "G");
    let set = set.set_bytes(0x6000, 0x0050, "SS", vec![1, 0, 1, 0]);
    us(
        set.set_bytes(0x6000, 0x3000, "OW", bits),
        0x0018,
        0x1623,
        0x6000,
    )
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    type Change = fn(Dicom) -> Dicom;
    let all: [(&str, &str, Change); 6] = [
        ("Rectangle", "RECTANGULAR", rectangle),
        ("Circle", "CIRCULAR", circle),
        ("Polygon", "POLYGONAL", polygon),
        ("All three", "RECTANGULAR\\CIRCULAR\\POLYGONAL", |set| {
            // In a dark grey.
            us(polygon(circle(rectangle(set))), 0x0018, 0x1622, 0x4040)
        }),
        ("Bitmap", "BITMAP", bitmap),
        ("Without", "", |set| set),
    ];
    for (series, (name, shape, change)) in (1..).zip(all) {
        for number in 1..=3 {
            let mut set = change(image(series, number, name));
            if !shape.is_empty() {
                set = set.set(0x0018, 0x1600, "CS", shape);
            }
            let path = format!("shutter/{series}-{number}.dcm");
            files.write(&path, set.bytes(EXPLICIT))?;
        }
    }
    Ok(files.count)
}
