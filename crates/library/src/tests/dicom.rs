//! Synthetic DICOM files, explicit VR little endian.

use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone)]
pub struct Dicom {
    fields: BTreeMap<(u16, u16), (&'static str, Vec<u8>)>,
}

impl Dicom {
    /// A 4x4 CT slice of study `1.<study>`.
    pub fn new(study: u32, series: u32, image: u32) -> Self {
        let us = |v: u16| v.to_le_bytes().to_vec();
        let pixels = (0..16u16).flat_map(|v| (v * 10).to_le_bytes()).collect();
        let mut d = Self {
            fields: BTreeMap::new(),
        }
        .set(0x0008, 0x0016, "UI", "1.2.840.10008.5.1.4.1.1.2")
        .set(0x0008, 0x0018, "UI", &format!("1.{study}.{series}.{image}"))
        .set(0x0008, 0x0020, "DA", "20240115")
        .set(0x0008, 0x0030, "TM", "101500")
        .set(0x0008, 0x0060, "CS", "CT")
        .set(0x0010, 0x0010, "PN", &format!("Test^Patient{study}"))
        .set(0x0010, 0x0020, "LO", &format!("ID{study}"))
        .set(0x0020, 0x000D, "UI", &format!("1.{study}"))
        .set(0x0020, 0x000E, "UI", &format!("1.{study}.{series}"))
        .set(0x0020, 0x0011, "IS", &series.to_string())
        .set(0x0020, 0x0013, "IS", &image.to_string())
        .position(f64::from(image))
        .set(0x0020, 0x0037, "DS", "1\\0\\0\\0\\1\\0")
        .set(0x0028, 0x0004, "CS", "MONOCHROME2")
        .set(0x0028, 0x0030, "DS", "1\\1");
        for (element, value) in [
            (0x0002, 1),
            (0x0010, 4),
            (0x0011, 4),
            (0x0100, 16),
            (0x0101, 16),
            (0x0102, 15),
            (0x0103, 0),
        ] {
            d.fields.insert((0x0028, element), ("US", us(value)));
        }
        d.fields.insert((0x7FE0, 0x0010), ("OW", pixels));
        d
    }

    pub fn set(mut self, group: u16, element: u16, vr: &'static str, value: &str) -> Self {
        let mut bytes = value.as_bytes().to_vec();
        if bytes.len() % 2 == 1 {
            bytes.push(if vr == "UI" { 0 } else { b' ' });
        }
        self.fields.insert((group, element), (vr, bytes));
        self
    }

    pub fn position(self, z: f64) -> Self {
        self.set(0x0020, 0x0032, "DS", &format!("0\\0\\{z}"))
    }

    pub fn without(mut self, group: u16, element: u16) -> Self {
        self.fields.remove(&(group, element));
        self
    }

    pub fn size(mut self, rows: u16, columns: u16) -> Self {
        let us = |v: u16| ("US", v.to_le_bytes().to_vec());
        self.fields.insert((0x0028, 0x0010), us(rows));
        self.fields.insert((0x0028, 0x0011), us(columns));
        let bytes = vec![0; usize::from(rows) * usize::from(columns) * 2];
        self.fields.insert((0x7FE0, 0x0010), ("OW", bytes));
        self
    }

    pub fn frames(mut self, n: usize) -> Self {
        let one = self.fields[&(0x7FE0, 0x0010)].1.clone();
        self.fields.insert((0x7FE0, 0x0010), ("OW", one.repeat(n)));
        self.set(0x0028, 0x0008, "IS", &n.to_string())
    }

    /// Any value, for private attributes and the like.
    pub fn raw(mut self, group: u16, element: u16, vr: &'static str, value: &[u8]) -> Self {
        self.fields.insert((group, element), (vr, value.to_vec()));
        self
    }

    /// Change one stored pixel.
    pub fn pixel(mut self, at: usize, value: u16) -> Self {
        let pixels = &mut self.fields.get_mut(&(0x7FE0, 0x0010)).unwrap().1;
        pixels[at * 2..at * 2 + 2].copy_from_slice(&value.to_le_bytes());
        self
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.encoded("1.2.840.10008.1.2.1", &[])
    }

    /// Single-frame 16-bit images can also be written with RLE or, with
    /// rubbish as pixel data, any other compression.
    pub fn encoded(&self, syntax: &str, more_meta: &[u8]) -> Vec<u8> {
        let mut out = vec![0; 128];
        out.extend(b"DICM");
        let mut uid = syntax.as_bytes().to_vec();
        uid.resize(uid.len().next_multiple_of(2), 0);
        out.extend([2, 0, 0x10, 0]);
        out.extend(b"UI");
        out.extend((uid.len() as u16).to_le_bytes());
        out.extend(uid);
        out.extend(more_meta);
        let mut set = Vec::new();
        for ((group, element), (vr, value)) in &self.fields {
            let pixels = (*group, *element) == (0x7FE0, 0x0010);
            match syntax {
                "1.2.840.10008.1.2" => implicit(&mut set, *group, *element, value),
                "1.2.840.10008.1.2.2" => big_endian(&mut set, *group, *element, vr, value),
                "1.2.840.10008.1.2.1" | "1.2.840.10008.1.2.1.99" => {
                    explicit(&mut set, *group, *element, vr, value);
                }
                _ if pixels => {
                    let frame = if syntax == "1.2.840.10008.1.2.5" {
                        rle(value)
                    } else {
                        vec![0xFF, 0xD8, 0xFF, 0xE0]
                    };
                    set.extend([0xE0, 0x7F, 0x10, 0, b'O', b'B', 0, 0]);
                    set.extend([0xFF; 4]);
                    set.extend([0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0]);
                    set.extend([0xFE, 0xFF, 0x00, 0xE0]);
                    set.extend((frame.len() as u32).to_le_bytes());
                    set.extend(frame);
                    set.extend([0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
                }
                _ => explicit(&mut set, *group, *element, vr, value),
            }
        }
        if syntax == "1.2.840.10008.1.2.1.99" {
            use std::io::Write;
            let level = flate2::Compression::default();
            let mut deflate = flate2::write::DeflateEncoder::new(Vec::new(), level);
            deflate.write_all(&set).unwrap();
            set = deflate.finish().unwrap();
        }
        out.extend(set);
        out
    }

    pub fn write(&self, path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, self.bytes()).unwrap();
    }
}

fn is_long(vr: &str) -> bool {
    matches!(vr, "OB" | "OW" | "UN" | "SQ" | "UT")
}

fn explicit(out: &mut Vec<u8>, group: u16, element: u16, vr: &str, value: &[u8]) {
    out.extend(group.to_le_bytes());
    out.extend(element.to_le_bytes());
    out.extend(vr.as_bytes());
    if is_long(vr) {
        out.extend([0, 0]);
        out.extend((value.len() as u32).to_le_bytes());
    } else {
        out.extend((value.len() as u16).to_le_bytes());
    }
    out.extend(value);
}

fn implicit(out: &mut Vec<u8>, group: u16, element: u16, value: &[u8]) {
    out.extend(group.to_le_bytes());
    out.extend(element.to_le_bytes());
    out.extend((value.len() as u32).to_le_bytes());
    out.extend(value);
}

fn big_endian(out: &mut Vec<u8>, group: u16, element: u16, vr: &str, value: &[u8]) {
    out.extend(group.to_be_bytes());
    out.extend(element.to_be_bytes());
    out.extend(vr.as_bytes());
    if is_long(vr) {
        out.extend([0, 0]);
        out.extend((value.len() as u32).to_be_bytes());
    } else {
        out.extend((value.len() as u16).to_be_bytes());
    }
    if matches!(vr, "US" | "OW") {
        out.extend(value.chunks(2).flat_map(|c| [c[1], c[0]]));
    } else {
        out.extend(value);
    }
}

/// PS3.5 annex G: a segment for the high bytes and one for the low bytes, all
/// in literal runs.
fn rle(pixels: &[u8]) -> Vec<u8> {
    let segment = |offset: usize| {
        let plane: Vec<u8> = pixels.iter().skip(offset).step_by(2).copied().collect();
        let mut out = Vec::new();
        for run in plane.chunks(128) {
            out.push(run.len() as u8 - 1);
            out.extend(run);
        }
        out.resize(out.len().next_multiple_of(2), 0);
        out
    };
    let (high, low) = (segment(1), segment(0));
    let mut out = Vec::new();
    for word in [2, 64, 64 + high.len() as u32] {
        out.extend(word.to_le_bytes());
    }
    out.resize(64, 0);
    out.extend(high);
    out.extend(low);
    out
}
