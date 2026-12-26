//! Made-up images and random ROIs. No data of a real patient.

#![allow(dead_code)]

use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use viewer_dicom_core::DicomFile;
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_store::{
    Header, ImageRois, Report, RoiEntry, RoiSet, Saved, Software, SourceImage, Timestamp, read,
};

pub const CT: &str = "1.2.840.10008.5.1.4.1.1.2";
pub const US_MULTI: &str = "1.2.840.10008.5.1.4.1.1.3.1";
pub const DX: &str = "1.2.840.10008.5.1.4.1.1.1.1";
pub const BASIC_TEXT_SR: &str = "1.2.840.10008.5.1.4.1.1.88.11";
pub const STUDY: &str = "2.25.1000";
pub const EXPLICIT: &str = "1.2.840.10008.1.2.1";

pub fn put(obj: &mut InMemDicomObject, tag: Tag, vr: VR, value: impl Into<PrimitiveValue>) {
    obj.put(DataElement::new(tag, vr, value.into()));
}

pub fn put_items(obj: &mut InMemDicomObject, tag: Tag, items: Vec<InMemDicomObject>) {
    obj.put(DataElement::new(tag, VR::SQ, DataSetSequence::from(items)));
}

pub fn encode(obj: InMemDicomObject, class: &str, uid: &str) -> Vec<u8> {
    encode_as(obj, class, uid, EXPLICIT)
}

pub fn encode_as(obj: InMemDicomObject, class: &str, uid: &str, syntax: &str) -> Vec<u8> {
    let meta = FileMetaTableBuilder::new()
        .media_storage_sop_class_uid(class)
        .media_storage_sop_instance_uid(uid)
        .transfer_syntax(syntax);
    let mut out = Vec::new();
    let file = obj.with_meta(meta).unwrap();
    file.write_all(&mut out).unwrap();
    out
}

pub struct Picture<'a> {
    pub class: &'a str,
    pub uid: &'a str,
    pub columns: u16,
    pub rows: u16,
    pub frames: u16,
}

impl Picture<'_> {
    /// CT images get a position from the last part of their UID.
    pub fn bytes(&self) -> Vec<u8> {
        let mut o = InMemDicomObject::new_empty();
        let o_ = &mut o;
        put(o_, tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192");
        put(o_, tags::SOP_CLASS_UID, VR::UI, self.class);
        put(o_, tags::SOP_INSTANCE_UID, VR::UI, self.uid);
        put(o_, tags::PATIENT_NAME, VR::PN, "Müller^Jürgen=山田^太郎");
        put(o_, tags::PATIENT_ID, VR::LO, "=1+1");
        put(o_, tags::PATIENT_BIRTH_DATE, VR::DA, "19700102");
        put(o_, tags::PATIENT_SEX, VR::CS, "O");
        put(o_, tags::STUDY_DATE, VR::DA, "20200304");
        put(o_, tags::STUDY_TIME, VR::TM, "101112");
        put(o_, tags::STUDY_ID, VR::SH, "7");
        put(o_, tags::ACCESSION_NUMBER, VR::SH, "A7");
        put(o_, tags::STUDY_DESCRIPTION, VR::LO, "Phantom");
        put(o_, tags::STUDY_INSTANCE_UID, VR::UI, STUDY);
        let series = format!("{STUDY}.{}", self.class.len());
        put(o_, tags::SERIES_INSTANCE_UID, VR::UI, series);
        put(o_, tags::SAMPLES_PER_PIXEL, VR::US, 1u16);
        put(o_, tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2");
        put(o_, tags::ROWS, VR::US, self.rows);
        put(o_, tags::COLUMNS, VR::US, self.columns);
        put(o_, tags::BITS_ALLOCATED, VR::US, 8u16);
        put(o_, tags::BITS_STORED, VR::US, 8u16);
        put(o_, tags::HIGH_BIT, VR::US, 7u16);
        put(o_, tags::PIXEL_REPRESENTATION, VR::US, 0u16);
        if self.frames > 1 {
            put(o_, tags::NUMBER_OF_FRAMES, VR::IS, self.frames.to_string());
        }
        match self.class {
            CT => {
                put(o_, tags::MODALITY, VR::CS, "CT");
                put(o_, tags::FRAME_OF_REFERENCE_UID, VR::UI, "2.25.1001");
                let z = self.uid.rsplit('.').next().unwrap();
                let position = format!("-100.5\\-90.25\\{z}");
                put(o_, tags::IMAGE_POSITION_PATIENT, VR::DS, position);
                let axes = "1\\0\\0\\0\\0.8\\0.6";
                put(o_, tags::IMAGE_ORIENTATION_PATIENT, VR::DS, axes);
                put(o_, tags::PIXEL_SPACING, VR::DS, "0.5\\0.75");
                put(o_, tags::SLICE_THICKNESS, VR::DS, "2.5");
            }
            DX => {
                put(o_, tags::MODALITY, VR::CS, "DX");
                put(o_, tags::IMAGER_PIXEL_SPACING, VR::DS, "0.1\\0.1");
                put(o_, tags::LOSSY_IMAGE_COMPRESSION, VR::CS, "01");
                put(o_, tags::LOSSY_IMAGE_COMPRESSION_RATIO, VR::DS, "10");
                let method = tags::LOSSY_IMAGE_COMPRESSION_METHOD;
                put(o_, method, VR::CS, "ISO_10918_1");
            }
            _ => put(o_, tags::MODALITY, VR::CS, "US"),
        }
        let n = usize::from(self.rows) * usize::from(self.columns) * usize::from(self.frames);
        let pixels: Vec<u8> = (0..n.next_multiple_of(2))
            .map(|i| (i % 251) as u8)
            .collect();
        let pixels = PrimitiveValue::U8(pixels.into());
        put(o_, tags::PIXEL_DATA, VR::OB, pixels);
        encode(o, self.class, self.uid)
    }

    pub fn file(&self) -> DicomFile {
        DicomFile::from_bytes(self.bytes()).unwrap()
    }
}

pub fn ct(z: u32, columns: u16, rows: u16) -> DicomFile {
    Picture {
        class: CT,
        uid: &format!("2.25.77.{z}"),
        columns,
        rows,
        frames: 1,
    }
    .file()
}

pub fn set(images: Vec<(&DicomFile, u32, Vec<RoiEntry>)>) -> RoiSet {
    RoiSet {
        header: Header::of_file(images[0].0).unwrap(),
        images: images
            .into_iter()
            .map(|(file, frame, rois)| ImageRois {
                image: SourceImage::of_file(file, frame).unwrap(),
                rois,
            })
            .collect(),
    }
}

pub fn software() -> Software {
    Software {
        name: "Test viewer".into(),
        manufacturer: "Nobody".into(),
        version: "0.1".into(),
    }
}

pub fn now(second: u8) -> Timestamp {
    Timestamp::new(2026, 12, 24, 10, 11, second).unwrap()
}

pub fn save(set: &RoiSet) -> Saved {
    viewer_roi_store::save(set, &[], &software(), now(0)).unwrap()
}

pub fn load(saved: &Saved) -> Report {
    load_with(saved.report.bytes.clone(), saved)
}

pub fn load_with(report: Vec<u8>, saved: &Saved) -> Report {
    read(report, &mut |uid| {
        let files = saved.segmentations.iter();
        let found = files.clone().find(|f| f.sop_instance_uid == uid);
        found.map(|f| f.bytes.clone())
    })
    .unwrap()
}

/// Changes the data set of a file.
pub fn edit(bytes: &[u8], change: impl FnOnce(&mut InMemDicomObject)) -> Vec<u8> {
    let file = DicomFile::from_bytes(bytes.to_vec()).unwrap();
    let mut obj = file.data_set().clone();
    change(&mut obj);
    let meta = file.metadata();
    let class = meta.sop_class_uid.clone().unwrap();
    let uid = meta.sop_instance_uid.clone().unwrap();
    encode(obj, &class, &uid)
}

pub fn concept(value: &str, meaning: &str) -> InMemDicomObject {
    let mut code = InMemDicomObject::new_empty();
    put(&mut code, tags::CODE_VALUE, VR::SH, value);
    put(&mut code, tags::CODING_SCHEME_DESIGNATOR, VR::SH, "99HUG");
    put(&mut code, tags::CODE_MEANING, VR::LO, meaning);
    code
}

/// After `SRAnnotation.mm`, with this archive of ROIs on the image `2.25.77.3`.
pub fn horos_file(uid: &str, archive: Vec<u8>, tag: Tag, frame: &str) -> Vec<u8> {
    let mut o = InMemDicomObject::new_empty();
    put(&mut o, tags::SOP_CLASS_UID, VR::UI, BASIC_TEXT_SR);
    put(&mut o, tags::SOP_INSTANCE_UID, VR::UI, uid);
    put(&mut o, tags::MODALITY, VR::CS, "SR");
    put(&mut o, tags::MANUFACTURER, VR::LO, "Horos");
    put(&mut o, tags::SERIES_DESCRIPTION, VR::LO, "OsiriX ROI SR");
    put(&mut o, tags::STUDY_INSTANCE_UID, VR::UI, STUDY);
    put(&mut o, tags::SERIES_INSTANCE_UID, VR::UI, "2.25.4");
    put(&mut o, tags::SERIES_NUMBER, VR::IS, "5002");
    put(&mut o, tags::INSTANCE_NUMBER, VR::IS, frame);
    put(&mut o, tags::VALUE_TYPE, VR::CS, "CONTAINER");
    let title = concept("1", "ROI Annotations");
    put_items(&mut o, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![title]);
    let mut target = InMemDicomObject::new_empty();
    put(&mut target, tags::REFERENCED_SOP_CLASS_UID, VR::UI, CT);
    put(
        &mut target,
        tags::REFERENCED_SOP_INSTANCE_UID,
        VR::UI,
        "2.25.77.3",
    );
    put(&mut target, tags::REFERENCED_FRAME_NUMBER, VR::IS, frame);
    let mut image = InMemDicomObject::new_empty();
    put(&mut image, tags::RELATIONSHIP_TYPE, VR::CS, "CONTAINS");
    put(&mut image, tags::VALUE_TYPE, VR::CS, "IMAGE");
    let name = concept("IHE.10", "Image Reference");
    put_items(&mut image, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![name]);
    put_items(&mut image, tags::REFERENCED_SOP_SEQUENCE, vec![target]);
    put_items(&mut o, tags::CONTENT_SEQUENCE, vec![image]);
    let mut archive = archive;
    if archive.len() % 2 == 1 {
        archive.push(0);
    }
    put(&mut o, tag, VR::OB, PrimitiveValue::U8(archive.into()));
    encode(o, BASIC_TEXT_SR, uid)
}

/// Calls `f` for every content item, and puts the changed items back.
pub fn each_item(obj: &mut InMemDicomObject, f: &mut dyn FnMut(&mut InMemDicomObject)) {
    f(obj);
    if let Some(sequence) = obj.take(tags::CONTENT_SEQUENCE) {
        let mut items = sequence.items().unwrap().to_vec();
        for item in &mut items {
            each_item(item, f);
        }
        put_items(obj, tags::CONTENT_SEQUENCE, items);
    }
}

pub fn text_of(obj: &InMemDicomObject, tag: Tag) -> String {
    let text = obj.get(tag).and_then(|e| e.to_str().ok());
    text.map(|t| t.trim().to_owned()).unwrap_or_default()
}

/// xorshift64*
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())].clone()
    }

    /// Up to `beyond` pixels outside the image; often exactly on its border.
    pub fn point(&mut self, (columns, rows): (u16, u16), beyond: f64) -> Point {
        let mut one = |size: u16| {
            let (low, high) = (-0.5, f64::from(size) - 0.5);
            match self.below(8) {
                0 => low,
                1 => high,
                2 => self.below(usize::from(size)) as f64,
                _ => low - beyond + self.unit() * (high - low + 2.0 * beyond),
            }
        };
        Point::new(one(columns), one(rows))
    }

    pub fn shape(&mut self, kind: usize, size: (u16, u16), beyond: f64) -> Shape {
        let p = [(); 4].map(|()| self.point(size, beyond));
        let n = 1 + self.below(12);
        let many: Vec<Point> = (0..n).map(|_| self.point(size, beyond)).collect();
        match kind % 14 {
            0 => Shape::Length { a: p[0], b: p[1] },
            1 => Shape::Angle {
                a: p[0],
                vertex: p[1],
                b: p[2],
            },
            2 => Shape::Cobb {
                first: [p[0], p[1]],
                second: [p[2], p[3]],
            },
            3 => Shape::Rect { a: p[0], b: p[1] },
            4 => {
                // Inside, unless `beyond` says otherwise.
                let room = |c: f64, size: u16| (c + 0.5).min(f64::from(size) - 0.5 - c).max(0.0);
                Shape::Oval {
                    center: p[0],
                    rx: self.unit() * (room(p[0].x, size.0) + beyond),
                    ry: self.unit() * (room(p[0].y, size.1) + beyond),
                }
            }
            5 => Shape::ClosedPolygon(many),
            6 => Shape::OpenPolygon(many),
            7 => Shape::Pencil(many),
            8 => Shape::Point(p[0]),
            9 => Shape::Text {
                at: p[0],
                text: self.text(),
            },
            10 => Shape::Arrow {
                head: p[0],
                tail: p[1],
            },
            12 => Shape::Axis(p),
            13 => Shape::Perpendicular {
                line: [p[0], p[1]],
                ends: [p[2], p[3]],
                aspect: 0.25 + self.unit(),
            },
            _ => {
                let (w, h) = (1 + self.below(20) as u32, 1 + self.below(20) as u32);
                let data = (0..w * h).map(|_| self.pick(&[0, 1, 1, 255])).collect();
                let most = |size: u16, n: u32| (usize::from(size) - n as usize) as f64;
                let place = |r: &mut Self, size: u16, n: u32| {
                    (r.unit() * (most(size, n) + 2.0 * beyond) - beyond).round() as i32
                };
                let (x, y) = (place(self, size.0, w), place(self, size.1, h));
                Shape::Brush(Mask::new(x, y, w, h, data).unwrap())
            }
        }
    }

    pub fn text(&mut self) -> String {
        self.pick(&[
            "",
            "Läsion 1",
            "左肺 結節",
            "كتلة",
            "🫁 a\\b^c=d",
            "  spaces around  ",
            "two\nlines\tand tab",
            "nul\0 and esc\u{1b}[31m",
            "=HYPERLINK(\"x\")",
            "\"quoted\", 'and' {json}",
        ])
        .to_owned()
    }

    pub fn roi(&mut self, kind: usize, size: (u16, u16), beyond: f64) -> Roi {
        Roi {
            shape: self.shape(kind, size, beyond),
            smooth: self.pick(&[None, Some(false), Some(true)]),
            name: self.text(),
            comments: self.text(),
            color: [(); 3].map(|()| self.unit() as f32),
            opacity: self.unit() as f32,
            thickness: (self.unit() * 9.0) as f32,
            locked: self.below(2) == 0,
            selectable: self.below(2) == 0,
            // The bits of a time, as Horos has them.
            group: kind
                .is_multiple_of(3)
                .then(|| (774_000_000.25 + kind as f64).to_bits()),
        }
    }
}
