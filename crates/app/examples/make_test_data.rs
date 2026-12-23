//! Writes made-up DICOM studies, for tests and pictures of the program:
//!
//! `cargo run -p viewer-app --example make_test_data -- FOLDER [CT SLICES]`
//!
//! Nothing here comes from a patient. Every image carries its number, so that a picture
//! proves which one is shown.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const EXPLICIT: &str = "1.2.840.10008.1.2.1";
const JPEG: &str = "1.2.840.10008.1.2.4.50";
const CT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.2";
const MR_CLASS: &str = "1.2.840.10008.5.1.4.1.1.4";
const DX_CLASS: &str = "1.2.840.10008.5.1.4.1.1.1.1";
const US_CLASS: &str = "1.2.840.10008.5.1.4.1.1.6.1";
const US_MULTI_CLASS: &str = "1.2.840.10008.5.1.4.1.1.3.1";

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(folder) = args.next().map(PathBuf::from) else {
        eprintln!("usage: make_test_data FOLDER [CT SLICES]");
        std::process::exit(2);
    };
    let slices = args
        .next()
        .map_or(60, |n| n.to_string_lossy().parse().expect("a number"));
    match make(&folder, slices) {
        Ok(files) => println!("{files} files in {}", folder.display()),
        Err(e) => {
            eprintln!("{}: {e}", folder.display());
            std::process::exit(1);
        }
    }
}

pub fn make(folder: &Path, slices: u32) -> std::io::Result<usize> {
    let mut files = 0;
    let mut write = |path: String, bytes: Vec<u8>| {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(folder))?;
        files += 1;
        std::fs::write(path, bytes)
    };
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
    Ok(files)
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

// Drawing

struct Canvas {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Canvas {
    fn new(width: usize, height: usize, value: f32) -> Self {
        Self {
            width,
            height,
            values: vec![value; width * height],
        }
    }

    fn paint(&mut self, value: impl Fn(f64, f64) -> Option<f32>) {
        for (i, v) in self.values.iter_mut().enumerate() {
            let (x, y) = (i % self.width, i / self.width);
            if let Some(new) = value(x as f64, y as f64) {
                *v = new;
            }
        }
    }

    fn square(&mut self, left: usize, top: usize, side: usize, value: f32) {
        for y in top..(top + side).min(self.height) {
            for x in left..(left + side).min(self.width) {
                self.values[y * self.width + x] = value;
            }
        }
    }

    /// Letters of 3 x 5 squares around a centre.
    fn text(&mut self, text: &str, x: usize, y: usize, scale: usize, value: f32) {
        let width = text.len() * 4 * scale - scale;
        let (left, top) = (x - width / 2, y - 5 * scale / 2);
        for (i, letter) in text.chars().enumerate() {
            for (row, line) in glyph(letter).iter().enumerate() {
                for (column, dot) in line.bytes().enumerate() {
                    if dot == b'#' {
                        let x = left + (i * 4 + column) * scale;
                        self.square(x, top + row * scale, scale, value);
                    }
                }
            }
        }
    }

    /// As 16-bit numbers, so that `value = stored * slope + intercept`.
    fn stored(&self, intercept: f32, slope: f32) -> Vec<u8> {
        let store = |v: &f32| (((v - intercept) / slope).round() as i16).to_le_bytes();
        self.values.iter().flat_map(store).collect()
    }
}

fn glyph(letter: char) -> [&'static str; 5] {
    match letter {
        '0' => ["###", "#.#", "#.#", "#.#", "###"],
        '1' => [".#.", "##.", ".#.", ".#.", "###"],
        '2' => ["###", "..#", "###", "#..", "###"],
        '3' => ["###", "..#", ".##", "..#", "###"],
        '4' => ["#.#", "#.#", "###", "..#", "..#"],
        '5' => ["###", "#..", "###", "..#", "###"],
        '6' => ["###", "#..", "###", "#.#", "###"],
        '7' => ["###", "..#", ".#.", ".#.", ".#."],
        '8' => ["###", "#.#", "###", "#.#", "###"],
        '9' => ["###", "#.#", "###", "..#", "###"],
        'R' => ["##.", "#.#", "##.", "#.#", "#.#"],
        'G' => ["###", "#..", "#.#", "#.#", "###"],
        'B' => ["##.", "#.#", "##.", "#.#", "##."],
        _ => [".", ".", ".", ".", "."],
    }
}

// The file format

struct Dicom {
    fields: BTreeMap<(u16, u16), (&'static str, Vec<u8>)>,
    class: String,
    uid: String,
}

impl Dicom {
    fn new(
        study: u32,
        series: u32,
        image: u32,
        class: &str,
        modality: &str,
        description: &str,
    ) -> Self {
        // UIDs made from a random number under 2.25.
        let root = format!("2.25.301794261948172.{study}");
        let uid = format!("{root}.{series}.{image}");
        Self {
            fields: BTreeMap::new(),
            class: class.into(),
            uid: uid.clone(),
        }
        .set(0x0008, 0x0005, "CS", "ISO_IR 192")
        .set(0x0008, 0x0016, "UI", class)
        .set(0x0008, 0x0018, "UI", &uid)
        .set(0x0008, 0x0060, "CS", modality)
        .set(0x0008, 0x103E, "LO", description)
        .set(0x0020, 0x000D, "UI", &root)
        .set(0x0020, 0x000E, "UI", &format!("{root}.{series}"))
        .set(0x0020, 0x0011, "IS", &series.to_string())
        .set(0x0020, 0x0013, "IS", &image.to_string())
    }

    fn set(mut self, group: u16, element: u16, vr: &'static str, value: &str) -> Self {
        self.fields.insert((group, element), (vr, text(vr, value)));
        self
    }

    fn number(mut self, element: u16, value: u16) -> Self {
        self.fields
            .insert((0x0028, element), ("US", value.to_le_bytes().to_vec()));
        self
    }

    fn patient(self, name: &str, id: &str, born: &str, sex: &str) -> Self {
        self.set(0x0010, 0x0010, "PN", name)
            .set(0x0010, 0x0020, "LO", id)
            .set(0x0010, 0x0030, "DA", born)
            .set(0x0010, 0x0040, "CS", sex)
    }

    fn study(self, date: &str, description: &str) -> Self {
        self.set(0x0008, 0x0020, "DA", date)
            .set(0x0008, 0x0030, "TM", "101500")
            .set(0x0008, 0x1030, "LO", description)
    }

    /// `spacing` is between rows, then between columns.
    fn plane(self, origin: [f64; 3], directions: &str, spacing: [f64; 2], thick: f64) -> Self {
        let [x, y, z] = origin;
        let frame = format!("{}.1", self.uid.rsplitn(3, '.').last().unwrap_or("2.25.1"));
        self.set(0x0020, 0x0032, "DS", &format!("{x:.4}\\{y:.4}\\{z:.4}"))
            .set(0x0020, 0x0037, "DS", directions)
            .set(0x0020, 0x0052, "UI", &frame)
            .set(
                0x0028,
                0x0030,
                "DS",
                &format!("{}\\{}", spacing[0], spacing[1]),
            )
            .set(0x0018, 0x0050, "DS", &thick.to_string())
    }

    fn signed(self, c: &Canvas, intercept: f32, slope: f32) -> Self {
        self.set(0x0028, 0x1052, "DS", &intercept.to_string())
            .set(0x0028, 0x1053, "DS", &slope.to_string())
            .pixels(
                c.width as u16,
                c.height as u16,
                1,
                "MONOCHROME2",
                16,
                c.stored(intercept, slope),
            )
            .number(0x0103, 1)
    }

    fn pixels(
        mut self,
        columns: u16,
        rows: u16,
        samples: u16,
        photometric: &str,
        bits: u16,
        mut bytes: Vec<u8>,
    ) -> Self {
        if bytes.len() % 2 == 1 {
            bytes.push(0);
        }
        self.fields.insert((0x7FE0, 0x0010), ("OW", bytes));
        let d = self
            .set(0x0028, 0x0004, "CS", photometric)
            .number(0x0002, samples)
            .number(0x0010, rows)
            .number(0x0011, columns)
            .number(0x0100, bits)
            .number(0x0101, bits)
            .number(0x0102, bits - 1)
            .number(0x0103, 0);
        if samples > 1 { d.number(0x0006, 0) } else { d }
    }

    /// Replaces the pixels with something that only claims to be JPEG.
    fn damaged_jpeg(mut self) -> Self {
        let mut bytes = Vec::new();
        // An empty offset table, one fragment, and the end of the sequence.
        let mut item = |tag: u16, value: &[u8]| {
            bytes.extend(0xFFFEu16.to_le_bytes());
            bytes.extend(tag.to_le_bytes());
            bytes.extend((value.len() as u32).to_le_bytes());
            bytes.extend(value);
        };
        item(0xE000, &[]);
        item(0xE000, &[0xFF, 0xD8, 0x13, 0x37, 0x13, 0x37, 0xFF, 0xD9]);
        item(0xE0DD, &[]);
        self.fields.insert((0x7FE0, 0x0010), ("OB", bytes));
        self.number(0x0100, 8)
            .number(0x0101, 8)
            .number(0x0102, 7)
            .number(0x0103, 0)
    }

    fn bytes(&self, transfer_syntax: &str) -> Vec<u8> {
        let mut meta = Vec::new();
        element(&mut meta, (2, 1), "OB", &[0, 1], false);
        for (number, value) in [
            (2, self.class.as_str()),
            (3, &self.uid),
            (0x10, transfer_syntax),
            (0x12, "2.25.301794261948172"),
        ] {
            element(&mut meta, (2, number), "UI", &text("UI", value), false);
        }
        let mut out = vec![0; 128];
        out.extend(b"DICM");
        let length = (meta.len() as u32).to_le_bytes();
        element(&mut out, (2, 0), "UL", &length, false);
        out.extend(meta);
        for (tag, (vr, value)) in &self.fields {
            let encapsulated = *tag == (0x7FE0, 0x0010) && transfer_syntax != EXPLICIT;
            element(&mut out, *tag, vr, value, encapsulated);
        }
        out
    }
}

fn text(vr: &str, value: &str) -> Vec<u8> {
    let mut bytes = value.as_bytes().to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(if vr == "UI" { 0 } else { b' ' });
    }
    bytes
}

fn element(out: &mut Vec<u8>, tag: (u16, u16), vr: &str, value: &[u8], undefined: bool) {
    out.extend(tag.0.to_le_bytes());
    out.extend(tag.1.to_le_bytes());
    out.extend(vr.as_bytes());
    if matches!(vr, "OB" | "OW") {
        out.extend([0, 0]);
        let length = if undefined {
            u32::MAX
        } else {
            value.len() as u32
        };
        out.extend(length.to_le_bytes());
    } else {
        out.extend((value.len() as u16).to_le_bytes());
    }
    out.extend(value);
}
