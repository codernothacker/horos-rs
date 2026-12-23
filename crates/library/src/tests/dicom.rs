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

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0; 128];
        out.extend(b"DICM");
        out.extend([2, 0, 0x10, 0]);
        out.extend(b"UI");
        out.extend(20u16.to_le_bytes());
        out.extend(b"1.2.840.10008.1.2.1\0");
        for ((group, element), (vr, value)) in &self.fields {
            out.extend(group.to_le_bytes());
            out.extend(element.to_le_bytes());
            out.extend(vr.as_bytes());
            if *vr == "OW" {
                out.extend([0, 0]);
                out.extend((value.len() as u32).to_le_bytes());
            } else {
                out.extend((value.len() as u16).to_le_bytes());
            }
            out.extend(value);
        }
        out
    }

    pub fn write(&self, path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, self.bytes()).unwrap();
    }
}
