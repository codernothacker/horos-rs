//! Files that hold nothing but pixels, with the shape that a person has typed: a preview, how
//! well the shape fits the file, and DICOM files made of it.
//!
//! Integers and colours become Secondary Capture images. That class has no room for floating
//! point values, so those become Parametric Maps, whose (Double) Float Pixel Data keep them
//! as they are. Each image is a file of its own. No size is trusted: an image is read and
//! written in pieces of [`PIECE`] bytes at most, whatever was typed.

use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

use crate::file::{DicomFile, MAX_FRAME_BYTES};
use crate::raw_header::RawPlace;

const PIECE: usize = 1 << 20;
/// Longest side of a preview.
const PREVIEW: u32 = 512;
/// More would not be told apart by an Instance Number that everybody can read.
const MOST_FRAMES: u32 = 1_000_000;
const IMPLEMENTATION: &str = "2.25.176320958841127703526419985304617720943";

/// Position Reference Indicator of images whose position and direction are only a guess. What is
/// made of them says it too.
pub const SIDES_UNKNOWN: &str = "SIDES UNKNOWN";

/// Whether position and direction are only a guess, see [`SIDES_UNKNOWN`].
pub fn sides_are_unknown(file: &DicomFile) -> bool {
    let said = file.data_set().get(tags::POSITION_REFERENCE_INDICATOR);
    let said = said.and_then(|e| e.to_str().ok());
    said.is_some_and(|v| v.trim_matches(['\0', ' ']) == SIDES_UNKNOWN)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawKind {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    F32,
    F64,
    /// Red, green and blue of a pixel one after the other.
    Rgb8,
}

impl RawKind {
    pub const ALL: [Self; 9] = [
        Self::U8,
        Self::I8,
        Self::U16,
        Self::I16,
        Self::U32,
        Self::I32,
        Self::F32,
        Self::F64,
        Self::Rgb8,
    ];

    /// Bytes of one value.
    pub fn sample(self) -> usize {
        match self {
            Self::U8 | Self::I8 | Self::Rgb8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    fn samples(self) -> usize {
        if self == Self::Rgb8 { 3 } else { 1 }
    }

    fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    fn value(self, b: &[u8]) -> f64 {
        match self {
            Self::U8 | Self::Rgb8 => b[0].into(),
            Self::I8 => (b[0] as i8).into(),
            Self::U16 => u16::from_le_bytes([b[0], b[1]]).into(),
            Self::I16 => i16::from_le_bytes([b[0], b[1]]).into(),
            Self::U32 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]).into(),
            Self::I32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]).into(),
            Self::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]).into(),
            Self::F64 => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        }
    }
}

/// What a person says about the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawFormat {
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub kind: RawKind,
    pub big_endian: bool,
    /// Bytes before the first image.
    pub offset: u64,
    /// Millimetres from pixel to pixel, to the right and down. `None` when nobody knows them:
    /// then no program can take a length for a true one.
    pub spacing: Option<[f64; 2]>,
    /// From image to image.
    pub distance: Option<f64>,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RawError {
    #[error("the width and the height have to be from 1 to 65535")]
    Side,
    #[error("the number of images has to be from 1 to {MOST_FRAMES}")]
    Frames,
    #[error("the distances have to be from 0.000001 to 10000 mm")]
    Distance,
    #[error("one image would be larger than {} MB", MAX_FRAME_BYTES >> 20)]
    TooLarge,
    #[error("the file is too short: {needed} bytes would be needed, and it has {there}")]
    TooShort { needed: u64, there: u64 },
    #[error("the file changed while it was read")]
    Changed,
    #[error("cancelled")]
    Cancelled,
    #[error("the file could not be read or written: {}", .0.kind())]
    Io(#[from] io::Error),
    #[error("the DICOM file could not be made")]
    Dicom,
}

/// How a shape fits a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawFit {
    pub frame_bytes: u64,
    pub needed: u64,
    /// Of the file.
    pub there: u64,
    /// Whole images of this shape after the offset.
    pub room: u64,
}

impl RawFit {
    pub fn is_exact(&self) -> bool {
        self.needed == self.there
    }

    pub fn is_enough(&self) -> bool {
        self.needed <= self.there
    }
}

/// Red, green and blue of each pixel, made smaller by leaving out rows and columns.
#[derive(Clone, Debug, PartialEq)]
pub struct RawPreview {
    pub size: [u32; 2],
    pub rgb: Vec<u8>,
    /// The least and the greatest value of what is shown.
    pub range: [f64; 2],
}

/// Texts and numbers for the DICOM files.
#[derive(Clone, Debug)]
pub struct RawAbout<'a> {
    pub patient_name: &'a str,
    pub patient_id: &'a str,
    pub study_description: &'a str,
    /// `YYYYMMDD` and `HHMMSS` of now.
    pub date: &'a str,
    pub time: &'a str,
    /// Where the images are, when a description says it. It counts only with all distances.
    pub place: Option<RawPlace>,
}

impl RawFormat {
    /// Compares with a file of so many bytes. Fails for shapes that nobody can use.
    pub fn fit(&self, there: u64) -> Result<RawFit, RawError> {
        let side = |n: u32| (1..=65_535).contains(&n);
        if !side(self.width) || !side(self.height) {
            return Err(RawError::Side);
        }
        if !(1..=MOST_FRAMES).contains(&self.frames) {
            return Err(RawError::Frames);
        }
        let known = self.spacing.into_iter().flatten().chain(self.distance);
        if !known.into_iter().all(|d| (1e-6..=1e4).contains(&d)) {
            return Err(RawError::Distance);
        }
        // At most 2^32 * 8, and 2^55 with all images.
        let frame_bytes = u64::from(self.height) * self.row() as u64;
        if frame_bytes > MAX_FRAME_BYTES {
            return Err(RawError::TooLarge);
        }
        let needed = self
            .offset
            .checked_add(frame_bytes * u64::from(self.frames));
        Ok(RawFit {
            frame_bytes,
            needed: needed.ok_or(RawError::TooShort {
                needed: u64::MAX,
                there,
            })?,
            there,
            room: there.saturating_sub(self.offset) / frame_bytes,
        })
    }

    fn row(&self) -> usize {
        self.width as usize * self.kind.sample() * self.kind.samples()
    }

    fn swap(&self, bytes: &mut [u8]) {
        let sample = self.kind.sample();
        if self.big_endian && sample > 1 {
            bytes.chunks_exact_mut(sample).for_each(<[u8]>::reverse);
        }
    }
}

fn start(
    format: &RawFormat,
    file: &mut (impl Read + Seek),
    frame: u32,
) -> Result<RawFit, RawError> {
    let there = file.seek(SeekFrom::End(0))?;
    let fit = format.fit(there)?;
    if frame >= format.frames {
        return Err(RawError::Frames);
    }
    let end = format.offset + (u64::from(frame) + 1) * fit.frame_bytes;
    if end > there {
        return Err(RawError::TooShort { needed: end, there });
    }
    file.seek(SeekFrom::Start(end - fit.frame_bytes))?;
    Ok(fit)
}

/// One image, from 0, as far as a small picture shows it.
pub fn raw_preview(
    format: &RawFormat,
    file: &mut (impl Read + Seek),
    frame: u32,
) -> Result<RawPreview, RawError> {
    let fit = start(format, file, frame)?;
    let first = format.offset + u64::from(frame) * fit.frame_bytes;
    let step = format.width.max(format.height).div_ceil(PREVIEW);
    let size = [format.width.div_ceil(step), format.height.div_ceil(step)];
    let (kind, samples) = (format.kind, format.kind.samples());
    let mut row = vec![0; format.row()];
    let mut values = Vec::with_capacity(size[0] as usize * size[1] as usize * samples);
    for y in 0..size[1] {
        let at = first + u64::from(y * step) * row.len() as u64;
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut row)?;
        format.swap(&mut row);
        let pixels = row.chunks_exact(kind.sample() * samples);
        for pixel in pixels.step_by(step as usize) {
            values.extend(pixel.chunks_exact(kind.sample()).map(|v| kind.value(v)));
        }
    }
    let known = values.iter().filter(|v| v.is_finite());
    let range = known.fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], v| {
        [a.min(*v), b.max(*v)]
    });
    let [low, high] = match kind {
        RawKind::Rgb8 => [0.0, 255.0],
        _ => range,
    };
    // Halves, because the whole distance may be more than there are numbers.
    let wide = high / 2.0 - low / 2.0;
    let shade = |v: f64| match () {
        _ if !v.is_finite() => 0,
        _ if wide > 0.0 => ((v / 2.0 - low / 2.0) / wide * 255.0).round() as u8,
        _ => 128,
    };
    let rgb = match kind {
        RawKind::Rgb8 => values.into_iter().map(shade).collect(),
        _ => values.into_iter().flat_map(|v| [shade(v); 3]).collect(),
    };
    Ok(RawPreview { size, rgb, range })
}

fn put(obj: &mut InMemDicomObject, tag: Tag, vr: VR, value: impl Into<PrimitiveValue>) {
    let value: PrimitiveValue = value.into();
    obj.put(DataElement::new(tag, vr, value));
}

fn sequence(obj: &mut InMemDicomObject, tag: Tag, items: Vec<InMemDicomObject>) {
    obj.put(DataElement::new(tag, VR::SQ, DataSetSequence::from(items)));
}

/// The number as DICOM writes it, in 16 letters at most.
fn decimal(n: f64) -> String {
    let short = n.to_string();
    if short.len() <= 16 {
        return short;
    }
    (0..=12)
        .rev()
        .map(|digits| format!("{n:.digits$}"))
        .find(|text| text.len() <= 16)
        .unwrap_or_else(|| format!("{n:.9e}"))
}

struct Uids {
    study: String,
    series: String,
    place: String,
}

fn text(text: &str, most: usize) -> String {
    let clean = text
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '\\');
    clean.take(most).collect()
}

/// Everything but the pixels.
fn header(
    format: &RawFormat,
    about: &RawAbout,
    uids_: &Uids,
    instance: &str,
    frame: u32,
) -> InMemDicomObject {
    let mut obj = InMemDicomObject::new_empty();
    let o = &mut obj;
    let float = format.kind.is_float();
    let spacing = format.spacing.map(|sizes| {
        let [across, down] = sizes.map(decimal);
        format!("{down}\\{across}")
    });
    let distance = format.distance.map(decimal);
    // Images have a place only when all distances are known.
    let position = format.distance.filter(|_| spacing.is_some());
    let place = about.place.filter(|_| position.is_some());
    let position = position.map(|d| {
        let far = f64::from(frame) * d;
        let at = match place {
            Some(p) => [0, 1, 2].map(|i| p.origin[i] + p.step[i] * far),
            None => [0.0, 0.0, far],
        };
        at.map(decimal).join("\\")
    });
    let axes = place.map_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0], |p| {
        let [[a, b, c], [d, e, f]] = p.axes;
        [a, b, c, d, e, f]
    });
    let axes = axes.map(decimal).join("\\");
    let mut derivation = "Made of a file with nothing but pixel values. Their shape and type were \
                          typed by a person."
        .to_owned();
    derivation += match (&spacing, &distance) {
        (Some(_), Some(_)) => " So were the distances.",
        (Some(_), None) => {
            " So was the size of the pixels. The distance of the images is not known."
        }
        (None, Some(_)) => {
            " So was the distance of the images. The size of the pixels is not known."
        }
        (None, None) => " The distances are not known.",
    };
    derivation += match (place, &position) {
        (Some(_), _) => " The position in the patient is that of a description beside the file.",
        (None, Some(_)) => {
            " The sides of the patient are not known: columns are taken to run to the left and \
             rows to the back."
        }
        (None, None) => " The sides of the patient are not known.",
    };
    let (name, reference) = match place {
        Some(_) => ("Raw", ""),
        None => ("Raw, sides unknown", SIDES_UNKNOWN),
    };
    let strings: [(Tag, VR, &str); 27] = [
        (tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192"),
        (tags::PATIENT_NAME, VR::PN, &text(about.patient_name, 64)),
        (tags::PATIENT_ID, VR::LO, &text(about.patient_id, 64)),
        (tags::PATIENT_BIRTH_DATE, VR::DA, ""),
        (tags::PATIENT_SEX, VR::CS, ""),
        (tags::STUDY_INSTANCE_UID, VR::UI, &uids_.study),
        (tags::STUDY_DATE, VR::DA, about.date),
        (tags::STUDY_TIME, VR::TM, about.time),
        (tags::STUDY_ID, VR::SH, ""),
        (tags::ACCESSION_NUMBER, VR::SH, ""),
        (tags::REFERRING_PHYSICIAN_NAME, VR::PN, ""),
        (
            tags::STUDY_DESCRIPTION,
            VR::LO,
            &text(about.study_description, 64),
        ),
        (tags::SERIES_INSTANCE_UID, VR::UI, &uids_.series),
        // As in Horos.
        (tags::SERIES_NUMBER, VR::IS, "101"),
        (tags::SERIES_DESCRIPTION, VR::LO, name),
        (tags::MODALITY, VR::CS, "OT"),
        (tags::LATERALITY, VR::CS, ""),
        (tags::MANUFACTURER, VR::LO, "Viewer"),
        (tags::SOP_INSTANCE_UID, VR::UI, instance),
        (tags::INSTANCE_CREATION_DATE, VR::DA, about.date),
        (tags::INSTANCE_CREATION_TIME, VR::TM, about.time),
        (tags::CONTENT_DATE, VR::DA, about.date),
        (tags::CONTENT_TIME, VR::TM, about.time),
        (tags::DERIVATION_DESCRIPTION, VR::ST, &derivation),
        (tags::FRAME_OF_REFERENCE_UID, VR::UI, &uids_.place),
        (tags::POSITION_REFERENCE_INDICATOR, VR::LO, reference),
        (tags::BURNED_IN_ANNOTATION, VR::CS, "NO"),
    ];
    for (tag, vr, value) in strings {
        put(o, tag, vr, value);
    }
    let number = (u64::from(frame) + 1).to_string();
    put(o, tags::INSTANCE_NUMBER, VR::IS, number.as_str());

    let bits = format.kind.sample() as u16 * 8;
    let signed = matches!(format.kind, RawKind::I8 | RawKind::I16 | RawKind::I32);
    // Both sides were compared with 65535.
    let numbers = [
        (tags::SAMPLES_PER_PIXEL, format.kind.samples() as u16),
        (tags::ROWS, format.height as u16),
        (tags::COLUMNS, format.width as u16),
        (tags::BITS_ALLOCATED, bits),
    ];
    for (tag, value) in numbers {
        put(o, tag, VR::US, value);
    }
    let photometric = match format.kind {
        RawKind::Rgb8 => "RGB",
        _ => "MONOCHROME2",
    };
    put(o, tags::PHOTOMETRIC_INTERPRETATION, VR::CS, photometric);

    if !float {
        put(
            o,
            tags::SOP_CLASS_UID,
            VR::UI,
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        );
        put(o, tags::IMAGE_TYPE, VR::CS, "DERIVED\\SECONDARY");
        put(o, tags::CONVERSION_TYPE, VR::CS, "WSD");
        put(o, tags::BITS_STORED, VR::US, bits);
        put(o, tags::HIGH_BIT, VR::US, bits - 1);
        put(o, tags::PIXEL_REPRESENTATION, VR::US, u16::from(signed));
        if format.kind == RawKind::Rgb8 {
            put(o, tags::PLANAR_CONFIGURATION, VR::US, 0_u16);
        }
        for (tag, value) in [
            (tags::PIXEL_SPACING, spacing.as_deref()),
            (tags::SLICE_THICKNESS, distance.as_deref()),
            (tags::SPACING_BETWEEN_SLICES, distance.as_deref()),
            (tags::IMAGE_POSITION_PATIENT, position.as_deref()),
            (
                tags::IMAGE_ORIENTATION_PATIENT,
                position.as_ref().map(|_| axes.as_str()),
            ),
        ] {
            if let Some(value) = value {
                put(o, tag, VR::DS, value);
            }
        }
        return obj;
    }

    let map = FloatImage {
        spacing: spacing.as_deref(),
        distance: distance.as_deref(),
        position: position.as_deref(),
        axes: &axes,
        place: &uids_.place,
        frame,
        double: format.kind == RawKind::F64,
        label: ["RAW_DATA", "RAW"],
        explanation: "Values of the raw file",
        window: None,
    };
    put_parametric_map(o, &map);
    obj
}

/// What a Parametric Map says about its only frame. Lengths and places are texts of DICOM.
#[derive(Clone, Copy, Debug)]
pub struct FloatImage<'a> {
    pub spacing: Option<&'a str>,
    pub distance: Option<&'a str>,
    /// With `axes`, or the image has no place.
    pub position: Option<&'a str>,
    pub axes: &'a str,
    /// UID of what the images have in common.
    pub place: &'a str,
    /// From 0.
    pub frame: u32,
    /// 64 bits.
    pub double: bool,
    /// Content Label and LUT Label.
    pub label: [&'a str; 2],
    pub explanation: &'a str,
    /// Centre and width of the window.
    pub window: Option<[&'a str; 2]>,
}

/// Everything that belongs to a Parametric Map (PS3.3 A.75) but not to a Secondary Capture.
pub fn put_parametric_map(o: &mut InMemDicomObject, map: &FloatImage) {
    const TYPE: &str = "DERIVED\\PRIMARY\\VOLUME\\QUANTITY";
    let code = |value: &str, scheme: &str, meaning: &str| {
        let mut item = InMemDicomObject::new_empty();
        put(&mut item, tags::CODE_VALUE, VR::SH, value);
        put(&mut item, tags::CODING_SCHEME_DESIGNATOR, VR::SH, scheme);
        put(&mut item, tags::CODE_MEANING, VR::LO, meaning);
        item
    };
    for (tag, vr, value) in [
        (tags::SOP_CLASS_UID, VR::UI, uids::PARAMETRIC_MAP_STORAGE),
        (tags::IMAGE_TYPE, VR::CS, TYPE),
        (tags::MANUFACTURER_MODEL_NAME, VR::LO, "Viewer"),
        (tags::DEVICE_SERIAL_NUMBER, VR::LO, "0"),
        (tags::SOFTWARE_VERSIONS, VR::LO, env!("CARGO_PKG_VERSION")),
        (tags::CONTENT_LABEL, VR::CS, map.label[0]),
        (tags::CONTENT_DESCRIPTION, VR::LO, ""),
        (tags::CONTENT_CREATOR_NAME, VR::PN, ""),
        (tags::CONTENT_QUALIFICATION, VR::CS, "RESEARCH"),
        (tags::RECOGNIZABLE_VISUAL_FEATURES, VR::CS, "NO"),
        (tags::LOSSY_IMAGE_COMPRESSION, VR::CS, "00"),
        (tags::PRESENTATION_LUT_SHAPE, VR::CS, "IDENTITY"),
        (tags::NUMBER_OF_FRAMES, VR::IS, "1"),
    ] {
        put(o, tag, vr, value);
    }
    sequence(o, tags::ACQUISITION_CONTEXT_SEQUENCE, Vec::new());

    let mut item = InMemDicomObject::new_empty();
    put(
        &mut item,
        tags::DIMENSION_ORGANIZATION_UID,
        VR::UI,
        map.place,
    );
    sequence(o, tags::DIMENSION_ORGANIZATION_SEQUENCE, vec![item]);
    let mut index = InMemDicomObject::new_empty();
    let pointer = match map.position {
        Some(_) => tags::IMAGE_POSITION_PATIENT,
        None => tags::INSTANCE_NUMBER,
    };
    put(
        &mut index,
        tags::DIMENSION_ORGANIZATION_UID,
        VR::UI,
        map.place,
    );
    put(
        &mut index,
        tags::DIMENSION_INDEX_POINTER,
        VR::AT,
        PrimitiveValue::Tags([pointer].as_slice().into()),
    );
    if map.position.is_some() {
        put(
            &mut index,
            tags::FUNCTIONAL_GROUP_POINTER,
            VR::AT,
            PrimitiveValue::Tags([tags::PLANE_POSITION_SEQUENCE].as_slice().into()),
        );
    }
    sequence(o, tags::DIMENSION_INDEX_SEQUENCE, vec![index]);

    let mut shared = InMemDicomObject::new_empty();
    let mut measures = InMemDicomObject::new_empty();
    for (tag, value) in [
        (tags::PIXEL_SPACING, map.spacing),
        (tags::SLICE_THICKNESS, map.distance),
        (tags::SPACING_BETWEEN_SLICES, map.distance),
    ] {
        if let Some(value) = value {
            put(&mut measures, tag, VR::DS, value);
        }
    }
    if map.spacing.is_some() || map.distance.is_some() {
        sequence(&mut shared, tags::PIXEL_MEASURES_SEQUENCE, vec![measures]);
    }
    if let Some([centre, width]) = map.window {
        let mut item = InMemDicomObject::new_empty();
        put(&mut item, tags::WINDOW_CENTER, VR::DS, centre);
        put(&mut item, tags::WINDOW_WIDTH, VR::DS, width);
        sequence(&mut shared, tags::FRAME_VOILUT_SEQUENCE, vec![item]);
    }
    if map.position.is_some() {
        let mut item = InMemDicomObject::new_empty();
        put(&mut item, tags::IMAGE_ORIENTATION_PATIENT, VR::DS, map.axes);
        sequence(&mut shared, tags::PLANE_ORIENTATION_SEQUENCE, vec![item]);
    }
    let mut kind = InMemDicomObject::new_empty();
    put(&mut kind, tags::FRAME_TYPE, VR::CS, TYPE);
    sequence(
        &mut shared,
        tags::PARAMETRIC_MAP_FRAME_TYPE_SEQUENCE,
        vec![kind],
    );
    let mut world = InMemDicomObject::new_empty();
    // All that the type can hold: the values mean themselves.
    let most = match map.double {
        false => f64::from(f32::MAX),
        true => f64::MAX,
    };
    for (tag, value) in [
        (
            tags::DOUBLE_FLOAT_REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            -most,
        ),
        (tags::DOUBLE_FLOAT_REAL_WORLD_VALUE_LAST_VALUE_MAPPED, most),
        (tags::REAL_WORLD_VALUE_INTERCEPT, 0.0),
        (tags::REAL_WORLD_VALUE_SLOPE, 1.0),
    ] {
        put(&mut world, tag, VR::FD, value);
    }
    put(&mut world, tags::LUT_LABEL, VR::SH, map.label[1]);
    put(&mut world, tags::LUT_EXPLANATION, VR::LO, map.explanation);
    let units = code("1", "UCUM", "no units");
    sequence(
        &mut world,
        tags::MEASUREMENT_UNITS_CODE_SEQUENCE,
        vec![units],
    );
    sequence(
        &mut shared,
        tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE,
        vec![world],
    );
    sequence(o, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);

    let mut own = InMemDicomObject::new_empty();
    let mut content = InMemDicomObject::new_empty();
    put(
        &mut content,
        tags::DIMENSION_INDEX_VALUES,
        VR::UL,
        map.frame + 1,
    );
    sequence(&mut own, tags::FRAME_CONTENT_SEQUENCE, vec![content]);
    if let Some(position) = map.position {
        let mut plane = InMemDicomObject::new_empty();
        put(&mut plane, tags::IMAGE_POSITION_PATIENT, VR::DS, position);
        sequence(&mut own, tags::PLANE_POSITION_SEQUENCE, vec![plane]);
    }
    sequence(o, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, vec![own]);
}

/// Writes a DICOM file for each image into `folder`, all of one new study and series, and gives
/// how many. `uid` makes a new UID each time, `done` hears how many are written.
pub fn raw_to_dicom(
    format: &RawFormat,
    file: &mut (impl Read + Seek),
    about: &RawAbout,
    folder: &Path,
    uid: &mut dyn FnMut() -> io::Result<String>,
    cancel: &AtomicBool,
    done: &dyn Fn(u32),
) -> Result<u32, RawError> {
    let there = file.seek(SeekFrom::End(0))?;
    let fit = format.fit(there)?;
    if !fit.is_enough() {
        return Err(RawError::TooShort {
            needed: fit.needed,
            there,
        });
    }
    let all = Uids {
        study: uid()?,
        series: uid()?,
        place: uid()?,
    };
    let class = match format.kind.is_float() {
        true => uids::PARAMETRIC_MAP_STORAGE,
        false => uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
    };
    let mut piece = vec![0; PIECE];
    for frame in 0..format.frames {
        let instance = uid()?;
        let meta = FileMetaTableBuilder::new()
            .media_storage_sop_class_uid(class)
            .media_storage_sop_instance_uid(instance.as_str())
            .implementation_class_uid(IMPLEMENTATION)
            .implementation_version_name("VIEWER_RAW_1")
            .transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let object = header(format, about, &all, &instance, frame);
        let object = object.with_meta(meta).map_err(|_| RawError::Dicom)?;
        let path: PathBuf = folder.join(format!("{frame:07}.dcm"));
        let mut out = BufWriter::new(std::fs::File::create_new(path)?);
        object.write_all(&mut out).map_err(|_| RawError::Dicom)?;
        // The pixels have the last tag of all, so they are written behind the others.
        let (element, vr) = match format.kind {
            RawKind::F32 => (0x0008_u16, *b"OF"),
            RawKind::F64 => (0x0009, *b"OD"),
            RawKind::U8 | RawKind::I8 | RawKind::Rgb8 => (0x0010, *b"OB"),
            _ => (0x0010, *b"OW"),
        };
        let even = fit.frame_bytes.next_multiple_of(2);
        out.write_all(&0x7FE0_u16.to_le_bytes())?;
        out.write_all(&element.to_le_bytes())?;
        out.write_all(&vr)?;
        out.write_all(&[0, 0])?;
        out.write_all(
            &u32::try_from(even)
                .map_err(|_| RawError::TooLarge)?
                .to_le_bytes(),
        )?;
        start(format, file, frame)?;
        let mut left = fit.frame_bytes as usize;
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(RawError::Cancelled);
            }
            // A piece has whole values, as PIECE can be divided by 8.
            let piece = &mut piece[..left.min(PIECE)];
            file.read_exact(piece)?;
            format.swap(piece);
            out.write_all(piece)?;
            left -= piece.len();
        }
        out.write_all(&[0][..(even - fit.frame_bytes) as usize])?;
        out.flush()?;
        done(frame + 1);
    }
    Ok(format.frames)
}
