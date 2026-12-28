//! Drawing, and the file format. The parts share it, so change it only by adding.

use std::collections::BTreeMap;
use std::path::Path;

pub const EXPLICIT: &str = "1.2.840.10008.1.2.1";
pub const JPEG: &str = "1.2.840.10008.1.2.4.50";
pub const CT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.2";
pub const CR_CLASS: &str = "1.2.840.10008.5.1.4.1.1.1";
pub const MR_CLASS: &str = "1.2.840.10008.5.1.4.1.1.4";
pub const DX_CLASS: &str = "1.2.840.10008.5.1.4.1.1.1.1";
pub const US_CLASS: &str = "1.2.840.10008.5.1.4.1.1.6.1";
pub const H264: &str = "1.2.840.10008.1.2.4.102";
pub const MPEG2: &str = "1.2.840.10008.1.2.4.100";
pub const ENDOSCOPY_CLASS: &str = "1.2.840.10008.5.1.4.1.1.77.1.1.1";
pub const US_MULTI_CLASS: &str = "1.2.840.10008.5.1.4.1.1.3.1";

/// Writes files below a folder and counts them.
pub struct Files<'a> {
    folder: &'a Path,
    pub count: usize,
}

impl<'a> Files<'a> {
    pub fn new(folder: &'a Path) -> Self {
        Self { folder, count: 0 }
    }

    pub fn write(&mut self, path: &str, bytes: Vec<u8>) -> std::io::Result<()> {
        let path = self.folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(self.folder))?;
        self.count += 1;
        std::fs::write(path, bytes)
    }
}

// Drawing

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub values: Vec<f32>,
}

impl Canvas {
    pub fn new(width: usize, height: usize, value: f32) -> Self {
        Self {
            width,
            height,
            values: vec![value; width * height],
        }
    }

    pub fn paint(&mut self, value: impl Fn(f64, f64) -> Option<f32>) {
        for (i, v) in self.values.iter_mut().enumerate() {
            let (x, y) = (i % self.width, i / self.width);
            if let Some(new) = value(x as f64, y as f64) {
                *v = new;
            }
        }
    }

    pub fn square(&mut self, left: usize, top: usize, side: usize, value: f32) {
        for y in top..(top + side).min(self.height) {
            for x in left..(left + side).min(self.width) {
                self.values[y * self.width + x] = value;
            }
        }
    }

    /// Letters of 3 x 5 squares around a centre.
    pub fn text(&mut self, text: &str, x: usize, y: usize, scale: usize, value: f32) {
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
    pub fn stored(&self, intercept: f32, slope: f32) -> Vec<u8> {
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

/// The Study Instance UID of a study with this number.
pub fn study_uid(study: u32) -> String {
    format!("2.25.301794261948172.{study}")
}

pub struct Dicom {
    fields: BTreeMap<(u16, u16), (&'static str, Vec<u8>)>,
    class: String,
    uid: String,
}

impl Dicom {
    pub fn new(
        study: u32,
        series: u32,
        image: u32,
        class: &str,
        modality: &str,
        description: &str,
    ) -> Self {
        // UIDs made from a random number under 2.25.
        let root = study_uid(study);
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

    pub fn uid(&self) -> &str {
        &self.uid
    }

    pub fn set(mut self, group: u16, element: u16, vr: &'static str, value: &str) -> Self {
        self.fields.insert((group, element), (vr, text(vr, value)));
        self
    }

    /// A value of bytes, for example `OW` for an overlay.
    pub fn set_bytes(mut self, group: u16, element: u16, vr: &'static str, value: Vec<u8>) -> Self {
        self.fields.insert((group, element), (vr, value));
        self
    }

    fn number(mut self, element: u16, value: u16) -> Self {
        self.fields
            .insert((0x0028, element), ("US", value.to_le_bytes().to_vec()));
        self
    }

    pub fn patient(self, name: &str, id: &str, born: &str, sex: &str) -> Self {
        self.set(0x0010, 0x0010, "PN", name)
            .set(0x0010, 0x0020, "LO", id)
            .set(0x0010, 0x0030, "DA", born)
            .set(0x0010, 0x0040, "CS", sex)
    }

    pub fn study(self, date: &str, description: &str) -> Self {
        self.set(0x0008, 0x0020, "DA", date)
            .set(0x0008, 0x0030, "TM", "101500")
            .set(0x0008, 0x1030, "LO", description)
    }

    /// `spacing` is between rows, then between columns.
    pub fn plane(self, origin: [f64; 3], directions: &str, spacing: [f64; 2], thick: f64) -> Self {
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

    pub fn signed(self, c: &Canvas, intercept: f32, slope: f32) -> Self {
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

    pub fn pixels(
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
    pub fn damaged_jpeg(mut self) -> Self {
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

    /// A video in one fragment. The number of frames and the time of one in milliseconds are
    /// what the header says.
    pub fn video(mut self, size: [u16; 2], frames: u32, time: u32, stream: &[u8]) -> Self {
        let mut bytes = Vec::new();
        let mut item = |tag: u16, value: &[u8]| {
            bytes.extend(0xFFFEu16.to_le_bytes());
            bytes.extend(tag.to_le_bytes());
            bytes.extend((value.len().next_multiple_of(2) as u32).to_le_bytes());
            bytes.extend(value);
            bytes.resize(bytes.len().next_multiple_of(2), 0);
        };
        item(0xE000, &[]);
        item(0xE000, stream);
        item(0xE0DD, &[]);
        self = self
            .pixels(size[0], size[1], 3, "YBR_PARTIAL_420", 8, Vec::new())
            .set(0x0028, 0x0008, "IS", &frames.to_string())
            .set(0x0018, 0x1063, "DS", &time.to_string());
        self.fields.insert((0x7FE0, 0x0010), ("OB", bytes));
        self
    }

    pub fn bytes(&self, transfer_syntax: &str) -> Vec<u8> {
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

pub fn text(vr: &str, value: &str) -> Vec<u8> {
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
    if matches!(vr, "OB" | "OW" | "SQ") {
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

/// An item of a sequence with these elements.
pub fn item(elements: &[(u16, u16, &str, &[u8])]) -> Vec<u8> {
    let mut content = Vec::new();
    for (group, number, vr, value) in elements {
        element(&mut content, (*group, *number), vr, value, false);
    }
    let mut out = vec![0xFE, 0xFF, 0x00, 0xE0];
    out.extend((content.len() as u32).to_le_bytes());
    out.extend(content);
    out
}

/// ROIs as Horos stores them, after `SRAnnotation.mm`: `archive` holds those of one image.
pub fn horos_rois(file: Dicom, of_class: &str, of_image: &str, archive: &[u8]) -> Dicom {
    let sequence = |item: Vec<u8>| {
        let mut out = vec![0xFE, 0xFF, 0x00, 0xE0];
        out.extend((item.len() as u32).to_le_bytes());
        out.extend(item);
        out
    };
    let concept = |value: &str, meaning: &str| {
        let mut item = Vec::new();
        for (number, vr, value) in [
            (0x0100, "SH", value),
            (0x0102, "SH", "99HUG"),
            (0x0104, "LO", meaning),
        ] {
            element(&mut item, (8, number), vr, &text(vr, value), false);
        }
        sequence(item)
    };
    let mut image = Vec::new();
    let class = text("UI", of_class);
    element(&mut image, (8, 0x1150), "UI", &class, false);
    element(&mut image, (8, 0x1155), "UI", &text("UI", of_image), false);
    let mut content = Vec::new();
    let (image, name) = (sequence(image), concept("IHE.10", "Image Reference"));
    element(&mut content, (8, 0x1199), "SQ", &image, false);
    let relation = text("CS", "CONTAINS");
    element(&mut content, (0x40, 0xA010), "CS", &relation, false);
    let kind = text("CS", "IMAGE");
    element(&mut content, (0x40, 0xA040), "CS", &kind, false);
    element(&mut content, (0x40, 0xA043), "SQ", &name, false);
    let mut archive = archive.to_vec();
    archive.resize(archive.len().next_multiple_of(2), 0);
    file.set(0x0020, 0x0011, "IS", "5002")
        // Horos has the number of the frame here.
        .set(0x0020, 0x0013, "IS", "0")
        .set(0x0040, 0xA040, "CS", "CONTAINER")
        .set_bytes(0x0040, 0xA043, "SQ", concept("1", "ROI Annotations"))
        .set_bytes(0x0040, 0xA730, "SQ", sequence(content))
        .set_bytes(0x0042, 0x0011, "OB", archive)
}

/// One study with one series: axial slices without gaps, 2 mm apart, each with its number.
pub fn numbered_slices(files: &mut Files, study: u32, name: &str) -> std::io::Result<()> {
    for i in 1..=24 {
        let mut c = Canvas::new(64, 64, 0.0);
        c.square(8, 8, 48, 100.0);
        c.text(&i.to_string(), 32, 32, 4, 300.0);
        let slice = Dicom::new(study, 1, i, CT_CLASS, "CT", "Volume")
            .patient(
                &format!("Example^{name}"),
                &format!("EX-{study}"),
                "19650101",
                "O",
            )
            .study("20260701", name)
            .plane(
                [-63.0, -63.0, f64::from(i) * 2.0],
                "1\\0\\0\\0\\1\\0",
                [2.0, 2.0],
                2.0,
            )
            .signed(&c, 0.0, 1.0);
        files.write(&format!("volume/{i:02}.dcm"), slice.bytes(EXPLICIT))?;
    }
    Ok(())
}
