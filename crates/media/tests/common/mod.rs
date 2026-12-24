//! Made-up DICOM files. Nothing in them comes from a real study.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const EXPLICIT: &str = "1.2.840.10008.1.2.1";
pub const IMPLICIT: &str = "1.2.840.10008.1.2";
pub const BIG: &str = "1.2.840.10008.1.2.2";
pub const DEFLATED: &str = "1.2.840.10008.1.2.1.99";
pub const RLE: &str = "1.2.840.10008.1.2.5";
pub const H264: &str = "1.2.840.10008.1.2.4.102";
pub const CT: &str = "1.2.840.10008.5.1.4.1.1.2";

#[derive(Clone)]
pub struct Dicom {
    pub fields: BTreeMap<(u16, u16), (&'static str, Vec<u8>)>,
}

impl Dicom {
    /// A CT image of 4 x 4 pixels.
    pub fn new(patient: u32, study: u32, series: u32, image: u32) -> Self {
        let mut d = Self {
            fields: BTreeMap::new(),
        }
        .set(0x0008_0008, "CS", "ORIGINAL\\PRIMARY\\AXIAL")
        .set(0x0008_0016, "UI", CT)
        .set(
            0x0008_0018,
            "UI",
            &format!("1.9.{patient}.{study}.{series}.{image}"),
        )
        .set(0x0008_0020, "DA", "20240115")
        .set(0x0008_0030, "TM", "101500")
        .set(0x0008_0050, "SH", &format!("ACC{study}"))
        .set(0x0008_0060, "CS", "CT")
        .set(0x0008_1030, "LO", "Head")
        .set(0x0010_0010, "PN", &format!("Test^Patient{patient}"))
        .set(0x0010_0020, "LO", &format!("ID{patient}"))
        .set(0x0010_0030, "DA", "19700101")
        .set(0x0020_000D, "UI", &format!("1.9.{patient}.{study}"))
        .set(
            0x0020_000E,
            "UI",
            &format!("1.9.{patient}.{study}.{series}"),
        )
        .set(0x0020_0010, "SH", &format!("S{study}"))
        .set(0x0020_0011, "IS", &series.to_string())
        .set(0x0020_0013, "IS", &image.to_string())
        .set(0x0020_0032, "DS", &format!("0\\0\\{image}"))
        .set(0x0020_0037, "DS", "1\\0\\0\\0\\1\\0")
        .set(0x0020_0052, "UI", &format!("1.9.{patient}.{study}.0"))
        .set(0x0028_0004, "CS", "MONOCHROME2")
        .set(0x0028_0030, "DS", "0.5\\0.5");
        for (tag, value) in [
            (0x0028_0002, 1),
            (0x0028_0010, 4),
            (0x0028_0011, 4),
            (0x0028_0100, 16),
            (0x0028_0101, 16),
            (0x0028_0102, 15),
            (0x0028_0103, 0),
        ] {
            d = d.us(tag, value);
        }
        let pixels = (0..16u16).flat_map(|v| (v * 256 + image as u16).to_le_bytes());
        d.raw(0x7FE0_0010, "OW", &pixels.collect::<Vec<_>>())
    }

    pub fn set(self, tag: u32, vr: &'static str, value: &str) -> Self {
        self.raw(tag, vr, value.as_bytes())
    }

    pub fn us(self, tag: u32, value: u16) -> Self {
        self.raw(tag, "US", &value.to_le_bytes())
    }

    pub fn raw(mut self, tag: u32, vr: &'static str, value: &[u8]) -> Self {
        let mut value = value.to_vec();
        if value.len() % 2 == 1 {
            value.push(if vr == "UI" || vr == "OB" { 0 } else { b' ' });
        }
        self.fields.insert(split(tag), (vr, value));
        self
    }

    /// A sequence of items, each made with [`Dicom::empty`].
    pub fn items(self, tag: u32, items: &[Dicom]) -> Self {
        let mut value = Vec::new();
        for item in items {
            let body = item.body(EXPLICIT);
            value.extend([0xFE, 0xFF, 0x00, 0xE0]);
            value.extend((body.len() as u32).to_le_bytes());
            value.extend(body);
        }
        self.raw(tag, "SQ", &value)
    }

    pub fn empty() -> Self {
        Self {
            fields: BTreeMap::new(),
        }
    }

    pub fn without(mut self, tag: u32) -> Self {
        self.fields.remove(&split(tag));
        self
    }

    /// An object of another class without an image.
    pub fn object(self, class: &str, modality: &str) -> Self {
        let mut out = self
            .set(0x0008_0016, "UI", class)
            .set(0x0008_0060, "CS", modality);
        out.fields.retain(|(group, _), _| *group < 0x0028);
        out
    }

    /// The data set. Sequences are not possible in Implicit VR.
    pub fn body(&self, syntax: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for ((group, element), (vr, value)) in &self.fields {
            let len = value.len() as u32;
            if syntax == BIG {
                out.extend(group.to_be_bytes());
                out.extend(element.to_be_bytes());
                out.extend(vr.as_bytes());
                if *vr == "OW" {
                    out.extend([0, 0]);
                    out.extend(len.to_be_bytes());
                } else {
                    out.extend((len as u16).to_be_bytes());
                }
                match *vr {
                    "OW" | "US" => out.extend(value.chunks(2).flat_map(|c| [c[1], c[0]])),
                    _ => out.extend(value),
                }
                continue;
            }
            out.extend(group.to_le_bytes());
            out.extend(element.to_le_bytes());
            if syntax == IMPLICIT {
                out.extend(len.to_le_bytes());
            } else if ["OB", "OW", "SQ", "UN", "UT"].contains(vr) {
                out.extend(vr.as_bytes());
                out.extend([0, 0]);
                if syntax == RLE && (*group, *element) == (0x7FE0, 0x0010) {
                    out.extend([0xFF; 4]);
                    out.extend(rle(value));
                    continue;
                }
                out.extend(len.to_le_bytes());
            } else {
                out.extend(vr.as_bytes());
                out.extend((len as u16).to_le_bytes());
            }
            out.extend(value);
        }
        out
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.encoded(EXPLICIT)
    }

    pub fn encoded(&self, syntax: &str) -> Vec<u8> {
        let value = |tag: u32| self.fields.get(&split(tag)).map(|f| f.1.clone());
        let mut out = vec![0; 128];
        out.extend(b"DICM");
        let meta = Self::empty()
            .raw(0x0002_0002, "UI", &value(0x0008_0016).unwrap_or_default())
            .raw(0x0002_0003, "UI", &value(0x0008_0018).unwrap_or_default())
            .set(0x0002_0010, "UI", syntax);
        out.extend(meta.body(EXPLICIT));
        let body = self.body(syntax);
        if syntax == DEFLATED {
            let mut encoder =
                flate2::write::DeflateEncoder::new(&mut out, flate2::Compression::default());
            std::io::Write::write_all(&mut encoder, &body).unwrap();
            encoder.finish().unwrap();
        } else {
            out.extend(body);
        }
        out
    }

    pub fn write(&self, folder: &Path, name: &str) -> PathBuf {
        write(folder, name, &self.bytes())
    }
}

pub fn write(folder: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

fn split(tag: u32) -> (u16, u16) {
    ((tag >> 16) as u16, tag as u16)
}

/// An empty offset table and one fragment, with literal runs only.
fn rle(pixels: &[u8]) -> Vec<u8> {
    let plane = |first: usize| {
        let bytes: Vec<u8> = pixels.iter().skip(first).step_by(2).copied().collect();
        let mut out = Vec::new();
        for run in bytes.chunks(128) {
            out.push(run.len() as u8 - 1);
            out.extend(run);
        }
        out.resize(out.len().next_multiple_of(2), 0);
        out
    };
    let (high, low) = (plane(1), plane(0));
    let mut frame = Vec::new();
    for v in [2u32, 64, 64 + high.len() as u32] {
        frame.extend(v.to_le_bytes());
    }
    frame.resize(64, 0);
    frame.extend(high);
    frame.extend(low);
    let mut out = vec![0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0, 0xFE, 0xFF, 0x00, 0xE0];
    out.extend((frame.len() as u32).to_le_bytes());
    out.extend(frame);
    out.extend([0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    out
}

/// What a set of many files should give.
pub struct Many {
    pub paths: Vec<PathBuf>,
    /// Files that belong in the export.
    pub unique: u64,
    pub patients: u64,
    pub studies: u64,
    pub series: u64,
    pub duplicates: u64,
    pub conflicts: u64,
}

/// The character set and the name in it. Encoded by hand, as in PS3.5 Annexes
/// H to K where they have the same name.
pub fn names() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    let greek = "Διονυσιος";
    vec![
        ("", b"Plain^Name".to_vec(), "Plain^Name"),
        ("ISO_IR 100", b"M\xFCller^J\xF6rg".to_vec(), "Müller^Jörg"),
        ("ISO_IR 192", "Łukasz^Żółć".into(), "Łukasz^Żółć"),
        (
            "ISO_IR 126",
            vec![0xC4, 0xE9, 0xEF, 0xED, 0xF5, 0xF3, 0xE9, 0xEF, 0xF2],
            greek,
        ),
        (
            "ISO_IR 144",
            vec![0xBB, 0xEE, 0xDA, 0x63, 0x65, 0xDC, 0xD1, 0xE3, 0xE0, 0xD3],
            "Люкceмбург",
        ),
        (
            "\\ISO 2022 IR 87",
            b"Yamada^Tarou=\x1B$B;3ED\x1B(B^\x1B$BB@O:\x1B(B".to_vec(),
            "Yamada^Tarou=山田^太郎",
        ),
        (
            "GB18030",
            b"Wang^XiaoDong=\xCD\xF5^\xD0\xA1\xB6\xAB".to_vec(),
            "Wang^XiaoDong=王^小东",
        ),
    ]
}

/// 2,000 files: names in several scripts, missing values, duplicates and
/// conflicts, and other objects than images.
pub fn many(folder: &Path) -> Many {
    let names = names();
    let mut out = Many {
        paths: Vec::new(),
        unique: 0,
        patients: names.len() as u64,
        studies: 0,
        series: 0,
        duplicates: 0,
        conflicts: 0,
    };
    let mut add = |bytes: &[u8], number: usize| {
        // In folders and with names that would not do on a medium.
        let name = format!("in {}/Some patient {number}.dcm", number % 13);
        out.paths.push(write(folder, &name, bytes));
    };
    let mut number = 0;
    for (p, (set, name, _)) in names.iter().enumerate() {
        for study in 1..=4 {
            out.studies += 1;
            for series in 1..=5 {
                out.series += 1;
                for image in 1..=13 {
                    let mut d =
                        Dicom::new(p as u32, study, series, image).raw(0x0010_0010, "PN", name);
                    if !set.is_empty() {
                        d = d.set(0x0008_0005, "CS", set);
                    }
                    d = match (study, series) {
                        // Every type 1 value that can be missing.
                        (2, 1) => d
                            .without(0x0008_0020)
                            .without(0x0008_0030)
                            .without(0x0020_0010)
                            .without(0x0020_0011)
                            .without(0x0020_0013),
                        (2, 2) => d.set(0x0020_0013, "IS", "").without(0x0008_0060),
                        (3, 5) => d.object("1.2.840.10008.5.1.4.1.1.88.11", "SR").set(
                            0x0040_A491,
                            "CS",
                            "COMPLETE",
                        ),
                        _ => d,
                    };
                    number += 1;
                    out.unique += 1;
                    add(&d.bytes(), number);
                    if image == 7 && series == 4 {
                        number += 1;
                        out.duplicates += 1;
                        add(&d.bytes(), number);
                    }
                    if image == 8 && series == 4 {
                        number += 1;
                        out.conflicts += 1;
                        add(&d.set(0x0008_1030, "LO", "Other").bytes(), number);
                    }
                    // Up to 2,000 with a second set of the first study.
                    if image <= 9 && study == 1 && series <= 2 {
                        number += 1;
                        out.duplicates += 1;
                        let again = Dicom::new(p as u32, study, series, image);
                        let mut again = again.raw(0x0010_0010, "PN", name);
                        if !set.is_empty() {
                            again = again.set(0x0008_0005, "CS", set);
                        }
                        add(&again.bytes(), number);
                    }
                }
            }
        }
    }
    out
}

/// All files below a folder with `/` between the names, sorted.
pub fn listing(folder: &Path) -> Vec<String> {
    fn go(folder: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in folder.read_dir().unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().unwrap().is_dir() {
                go(&entry.path(), &format!("{name}/"), out);
            } else {
                out.push(name);
            }
        }
    }
    let mut out = Vec::new();
    go(folder, "", &mut out);
    out.sort();
    out
}
