//! For the base part of the flow and the tests. The numbers in the tests depend on it.

use super::dicom::{
    CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files, JPEG, MR_CLASS, US_CLASS, US_MULTI_CLASS,
};
use std::path::Path;

pub fn make(folder: &Path, slices: u32) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let mut write = |path: String, bytes: Vec<u8>| files.write(&path, bytes);
    for i in 1..=slices {
        write(
            format!("ct/{i:04}.dcm"),
            ct_slice(i, slices).bytes(EXPLICIT),
        )?;
    }
    for i in 1..=12 {
        write(
            format!("ct-coronal/{i:02}.dcm"),
            ct_coronal(i).bytes(EXPLICIT),
        )?;
    }
    for i in 1..=24 {
        write(format!("mr/{i:02}.dcm"), mr_oblique(i).bytes(EXPLICIT))?;
    }
    write("mixed/colour.dcm".into(), colour().bytes(EXPLICIT))?;
    write(
        "mixed/monochrome1.dcm".into(),
        monochrome1().bytes(EXPLICIT),
    )?;
    write(
        "mixed/multiframe.dcm".into(),
        multi_frame(10).bytes(EXPLICIT),
    )?;
    for i in 1..=5 {
        let image = one_of_five(i);
        // The third cannot be decoded, although its header is fine.
        let bytes = if i == 3 {
            image.damaged_jpeg().bytes(JPEG)
        } else {
            image.bytes(EXPLICIT)
        };
        write(format!("mixed/five/{i}.dcm"), bytes)?;
    }
    // Refused by the import.
    let mut cut = ct_slice(1, slices).bytes(EXPLICIT);
    cut.truncate(700);
    write("damaged/cut-off.dcm".into(), cut)?;
    write("notes.txt".into(), b"Not a DICOM file.\n".to_vec())?;
    Ok(files.count)
}

// The studies

fn ct_slice(i: u32, slices: u32) -> Dicom {
    let n = 256;
    let spacing = 1.4;
    let z = f64::from(i) * 300.0 / f64::from(slices);
    let mut c = Canvas::new(n, n, -1000.0);
    let t = f64::from(i) / f64::from(slices);
    c.paint(|x, y| {
        let (x, y) = ((x - 127.5) * spacing, (y - 127.5) * spacing);
        let inside = |cx: f64, cy: f64, rx: f64, ry: f64| {
            ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) < 1.0
        };
        if !inside(0.0, 0.0, 160.0, 115.0) {
            return None;
        }
        let lung = 60.0 * (std::f64::consts::PI * t).sin();
        Some(match () {
            _ if !inside(0.0, 0.0, 154.0, 109.0) => -90.0,
            _ if inside(0.0, 82.0, 17.0, 17.0) => 650.0,
            _ if inside(-82.0, -5.0, lung * 0.8, lung) => -820.0,
            _ if inside(82.0, -5.0, lung * 0.8, lung) => -820.0,
            _ if inside(60.0 * (t * 9.0).cos(), 30.0 * (t * 9.0).sin(), 8.0, 8.0) => 320.0,
            _ => 45.0,
        })
    });
    // Known values: -160, -80, 0, 80, 160 and 240 HU.
    for step in 0..6 {
        c.square(80 + step * 16, 206, 16, -160.0 + 80.0 * step as f32);
    }
    c.text(&i.to_string(), 128, 100, 9, 400.0);
    Dicom::new(1, 1, i, CT_CLASS, "CT", "Axial 5 mm")
        .patient("Example^Anna", "EX-0001", "19610412", "F")
        .study("20260105", "Chest")
        .plane(
            [-178.5, -178.5, z],
            "1\\0\\0\\0\\1\\0",
            [spacing, spacing],
            5.0,
        )
        .set(0x0028, 0x1050, "DS", "40\\-500")
        .set(0x0028, 0x1051, "DS", "400\\1400")
        .set(0x0028, 0x1055, "LO", "Soft tissue\\Lung")
        .signed(&c, -1024.0, 1.0)
}

/// Pixels twice as high as they are wide. The ring is round when the aspect is right.
fn ct_coronal(i: u32) -> Dicom {
    let mut c = Canvas::new(256, 128, -1000.0);
    c.paint(|x, y| {
        let r = (x - 127.5).hypot((y - 63.5) * 2.0);
        match r {
            _ if r > 120.0 => None,
            _ if r > 108.0 => Some(700.0),
            _ => Some(30.0),
        }
    });
    c.text(&i.to_string(), 128, 64, 6, 400.0);
    Dicom::new(1, 2, i, CT_CLASS, "CT", "Coronal, tall pixels")
        .patient("Example^Anna", "EX-0001", "19610412", "F")
        .study("20260105", "Chest")
        .plane(
            [-127.5, f64::from(i) * 10.0 - 60.0, 278.0],
            "1\\0\\0\\0\\0\\-1",
            [2.0, 1.0],
            10.0,
        )
        .set(0x0028, 0x1050, "DS", "40")
        .set(0x0028, 0x1051, "DS", "400")
        .signed(&c, -1024.0, 1.0)
}

fn mr_oblique(i: u32) -> Dicom {
    let mut c = Canvas::new(192, 192, 0.0);
    c.paint(|x, y| {
        let r = ((x - 95.5) / 80.0).hypot((y - 95.5) / 88.0);
        let wave = 1.0 + 0.25 * (x * 0.12 + f64::from(i) * 0.4).sin();
        match r {
            _ if r > 1.0 => None,
            _ if r > 0.93 => Some(900.0),
            _ => Some((420.0 * wave) as f32),
        }
    });
    c.text(&i.to_string(), 96, 96, 7, 1100.0);
    // Tilted by 30 degrees about the left-right axis.
    let (s, co) = 30f64.to_radians().sin_cos();
    let d = f64::from(i) * 4.0;
    Dicom::new(2, 1, i, MR_CLASS, "MR", "T2 oblique")
        .patient("Example^Bruno", "EX-0002", "19750930", "M")
        .study("20260211", "Head")
        .plane(
            [-114.6, -114.6 * co - d * s, -114.6 * s + d * co],
            &format!("1\\0\\0\\0\\{co:.6}\\{s:.6}"),
            [1.2, 1.2],
            4.0,
        )
        .signed(&c, 0.0, 1.0)
}

fn mixed(series: u32, image: u32, class: &str, modality: &str, description: &str) -> Dicom {
    Dicom::new(3, series, image, class, modality, description)
        .patient("Example^Clara", "EX-0003", "19880701", "F")
        .study("20260320", "Mixed image types")
}

fn colour() -> Dicom {
    let mut bytes = Vec::new();
    let mut label = Canvas::new(240, 160, 0.0);
    label.text("RGB", 120, 120, 8, 1.0);
    for y in 0..160 {
        for x in 0..240 {
            let on = label.values[y * 240 + x] > 0.0;
            bytes.extend(match (y, x / 80) {
                _ if on => [255, 255, 255],
                (0..80, 0) => [220, 30, 30],
                (0..80, 1) => [30, 200, 40],
                (0..80, _) => [40, 60, 230],
                _ => [(x * 255 / 239) as u8, 80, 60],
            });
        }
    }
    mixed(1, 1, US_CLASS, "US", "Colour").pixels(240, 160, 3, "RGB", 8, bytes)
}

fn monochrome1() -> Dicom {
    let mut c = Canvas::new(300, 360, 3600.0);
    // High values are dark here: a bright hand-like shape on a dark ground.
    c.paint(|x, y| {
        let palm = ((x - 150.0) / 75.0).hypot((y - 250.0) / 80.0) < 1.0;
        let finger = (0..4).any(|f| {
            let at = 95.0 + 37.0 * f64::from(f);
            (x - at).abs() < 13.0 && y > 50.0 && y < 250.0
        });
        (palm || finger).then_some(900.0)
    });
    c.text("1", 150, 250, 14, 3000.0);
    // Measured at the detector, so lengths carry a remark.
    mixed(2, 1, DX_CLASS, "DX", "MONOCHROME1")
        .set(0x0018, 0x1164, "DS", "0.5\\0.5")
        .set(0x0028, 0x1050, "DS", "2048")
        .set(0x0028, 0x1051, "DS", "4096")
        .set(0x0008, 0x0068, "CS", "FOR PRESENTATION")
        .pixels(300, 360, 1, "MONOCHROME1", 16, c.stored(0.0, 1.0))
}

fn multi_frame(frames: u32) -> Dicom {
    let mut bytes = Vec::new();
    for f in 1..=frames {
        let mut c = Canvas::new(200, 200, 20.0);
        let turn = f64::from(f) / f64::from(frames) * std::f64::consts::TAU;
        c.paint(|x, y| {
            let (x, y) = (x - 99.5, y - 99.5);
            let near = (y.atan2(x) - turn).rem_euclid(std::f64::consts::TAU) < 0.5;
            let r = x.hypot(y);
            (r < 95.0).then_some(if near && r > 50.0 { 230.0 } else { 90.0 })
        });
        c.text(&f.to_string(), 100, 100, 8, 255.0);
        bytes.extend(c.values.iter().map(|v| *v as u8));
    }
    mixed(3, 1, US_MULTI_CLASS, "US", "Multi-frame")
        .set(0x0028, 0x0008, "IS", &frames.to_string())
        .set(0x0018, 0x1063, "DS", "100")
        .pixels(200, 200, 1, "MONOCHROME2", 8, bytes)
}

/// Without a position in the patient.
fn one_of_five(i: u32) -> Dicom {
    let mut c = Canvas::new(160, 160, 100.0);
    c.square(20, 20, 120, 500.0);
    c.text(&i.to_string(), 80, 80, 12, 1000.0);
    mixed(4, i, CT_CLASS, "CT", "Third image damaged")
        .set(0x0028, 0x1050, "DS", "500")
        .set(0x0028, 0x1051, "DS", "1000")
        .signed(&c, 0.0, 1.0)
}
