//! The description beside a file with nothing but pixels: a MetaImage header (`.mhd`), which
//! ITK, 3D Slicer, ImageJ and others read, with lines of our own that say what it cannot. The
//! import of raw data reads both.
//!
//! `ElementSpacing` is only there when all distances are known, because every reader takes it
//! for true ones.

use crate::raw::{RawFormat, RawKind};
use std::fmt::Write;
use viewer_types::{Pixels, PlaneGeometry};

/// No description is as long as this.
pub const RAW_HEADER_MAX: u64 = 1 << 16;

/// Where images are in the patient, in the coordinates of DICOM: to the left, back and head.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawPlace {
    /// Centre of the first pixel, mm.
    pub origin: [f64; 3],
    /// The way along a row, and down a column.
    pub axes: [[f64; 3]; 2],
    /// From an image to the next one, along or against the third axis.
    pub step: [f64; 3],
}

/// What is known about the order of images.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RawOrder {
    /// Equal distances, straight one over the other. The distance is above 0.
    Regular(RawPlace, f64),
    /// A single image.
    Single(RawPlace),
    /// From the least to the greatest distance.
    Uneven([f64; 2]),
    /// Each is moved to the side against the one before, as with a tilted gantry.
    Sheared,
    /// They look in different directions, or show other parts.
    Mixed,
    Unknown,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

impl RawOrder {
    /// Of images in the order in which they are written.
    pub fn of(planes: &[Option<PlaneGeometry>]) -> Self {
        /// Of a length of 1.
        const DIRECTION: f64 = 1e-3;
        /// Of the distance of the images, and mm.
        const EVEN: f64 = 0.01;
        let known: Option<Vec<PlaneGeometry>> = planes.iter().copied().collect();
        let Some(planes) = known.filter(|p| !p.is_empty()) else {
            return Self::Unknown;
        };
        let first = planes[0];
        let normal = cross(first.row_dir, first.col_dir);
        let place = |step| RawPlace {
            origin: first.origin,
            axes: [first.row_dir, first.col_dir],
            step,
        };
        let count = planes.len();
        if count == 1 {
            return Self::Single(place(normal));
        }
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < DIRECTION);
        let same = |p: &PlaneGeometry| {
            near(p.row_dir, first.row_dir)
                && near(p.col_dir, first.col_dir)
                && (p.col_spacing - first.col_spacing).abs() < 1e-6
                && (p.row_spacing - first.row_spacing).abs() < 1e-6
        };
        if !planes.iter().all(same) {
            return Self::Mixed;
        }
        let from_first = |p: &PlaneGeometry| {
            let to: [f64; 3] = std::array::from_fn(|i| p.origin[i] - first.origin[i]);
            to
        };
        let heights: Vec<f64> = planes.iter().map(|p| dot(from_first(p), normal)).collect();
        let steps: Vec<f64> = heights.windows(2).map(|w| w[1] - w[0]).collect();
        let least = steps.iter().copied().fold(f64::INFINITY, f64::min);
        let most = steps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = heights[count - 1] / (count - 1) as f64;
        let room = (mean.abs() * EVEN).max(1e-3);
        if mean.abs() < 1e-3 || most - mean > room || mean - least > room {
            let sizes = [least.abs(), most.abs()];
            return Self::Uneven([sizes[0].min(sizes[1]), sizes[0].max(sizes[1])]);
        }
        let last = from_first(&planes[count - 1]);
        let aside = (0..3).map(|i| last[i] - normal[i] * heights[count - 1]);
        if aside.map(|v| v * v).sum::<f64>().sqrt() > room * (count - 1) as f64 {
            return Self::Sheared;
        }
        Self::Regular(place(normal.map(|n| n * mean.signum())), mean.abs())
    }

    pub fn place(&self) -> Option<RawPlace> {
        match self {
            Self::Regular(place, _) | Self::Single(place) => Some(*place),
            _ => None,
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Regular(_, distance) => distance.to_string(),
            Self::Single(_) => "one image".into(),
            Self::Uneven([least, most]) => format!("not equal, from {least:.3} to {most:.3}"),
            Self::Sheared => "images are moved to the side against each other".into(),
            Self::Mixed => "images have different directions".into(),
            Self::Unknown => "unknown".into(),
        }
    }
}

/// Adds the values of an image, little endian and without loss. False when this kind cannot
/// hold them all; nothing useful is added then.
pub fn raw_values(kind: RawKind, pixels: &Pixels, out: &mut Vec<u8>) -> bool {
    match (kind, pixels) {
        (RawKind::Rgb8, Pixels::Rgba8(dots)) => {
            out.extend(
                dots.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]]),
            );
            true
        }
        (RawKind::I16, Pixels::Gray(values)) => values.iter().all(|v| {
            let short = *v as i16;
            out.extend(short.to_le_bytes());
            f32::from(short) == *v
        }),
        (RawKind::U16, Pixels::Gray(values)) => values.iter().all(|v| {
            let short = *v as u16;
            out.extend(short.to_le_bytes());
            f32::from(short) == *v
        }),
        (RawKind::F32, Pixels::Gray(values)) => {
            out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
            true
        }
        _ => false,
    }
}

/// What the description says.
#[derive(Clone, Debug, PartialEq)]
pub struct RawDescription {
    pub format: RawFormat,
    pub order: RawOrder,
    /// Name of the file with the pixels, in the same folder.
    pub file: String,
    /// More for people: a name without spaces and `=`, and a text.
    pub more: Vec<(&'static str, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RawHeaderError {
    #[error("the description is no MetaImage header")]
    NotOne,
    #[error("the description is of a kind that is not known here: {0}")]
    Unknown(&'static str),
}

fn numbers(values: &[f64]) -> String {
    // Without the sign of a zero.
    let texts: Vec<_> = values.iter().map(|v| (v + 0.0).to_string()).collect();
    texts.join(" ")
}

fn line(out: &mut String, name: &str, text: &str) {
    let text: String = text.chars().filter(|c| !c.is_control()).take(400).collect();
    let _ = writeln!(out, "{name} = {}", text.trim());
}

impl RawDescription {
    pub fn write(&self) -> String {
        let f = &self.format;
        let mut out = String::new();
        let o = &mut out;
        let single = f.frames == 1;
        let sizes = match single {
            true => format!("{} {}", f.width, f.height),
            false => format!("{} {} {}", f.width, f.height, f.frames),
        };
        line(o, "ObjectType", "Image");
        line(o, "NDims", if single { "2" } else { "3" });
        line(o, "BinaryData", "True");
        let order = if f.big_endian { "True" } else { "False" };
        line(o, "BinaryDataByteOrderMSB", order);
        line(o, "CompressedData", "False");
        if f.offset > 0 {
            line(o, "HeaderSize", &f.offset.to_string());
        }
        line(o, "DimSize", &sizes);
        let spacing = match (f.spacing, f.distance) {
            (Some([w, h]), _) if single => Some(vec![w, h]),
            (Some([w, h]), Some(d)) => Some(vec![w, h, d]),
            _ => None,
        };
        if let (Some(spacing), place) = (&spacing, self.order.place()) {
            if let Some(p) = place.filter(|_| !single) {
                let [row, column] = p.axes;
                line(o, "Offset", &numbers(&p.origin));
                line(
                    o,
                    "TransformMatrix",
                    &numbers(&[row, column, p.step].concat()),
                );
            }
            line(o, "ElementSpacing", &numbers(spacing));
        }

        // Ours. Other programs skip them.
        let signed = matches!(f.kind, RawKind::I8 | RawKind::I16 | RawKind::I32);
        let kind = match f.kind {
            RawKind::Rgb8 => "3 x 8 bit, unsigned: red, green, blue".to_owned(),
            RawKind::F32 | RawKind::F64 => {
                format!("{} bit floating point (IEEE 754)", f.kind.sample() * 8)
            }
            kind if signed => format!("{} bit integer, signed", kind.sample() * 8),
            kind => format!("{} bit integer, unsigned", kind.sample() * 8),
        };
        line(o, "PixelType", &kind);
        if f.kind.sample() > 1 {
            let order = match f.big_endian {
                true => "big endian: highest byte first",
                false => "little endian: lowest byte first",
            };
            line(o, "ByteOrder", order);
        }
        line(
            o,
            "PixelOrder",
            "along the row, then the rows from top to bottom, then the images",
        );
        line(o, "RescaleSlope", "1");
        line(o, "RescaleIntercept", "0");
        let spacing = f.spacing.map_or("unknown".into(), |s| numbers(&s));
        line(o, "PixelWidthAndHeightInMm", &spacing);
        line(o, "DistanceOfImagesInMm", &self.order.text());
        if let Some(place) = self.order.place() {
            line(o, "ImageOrientationPatient", &numbers(&place.axes.concat()));
            line(o, "FirstImagePositionPatient", &numbers(&place.origin));
            if !single {
                line(o, "DirectionToNextImage", &numbers(&place.step));
            }
        } else {
            let known = self
                .more
                .iter()
                .any(|(name, _)| *name == "PositionsOfImages");
            let text = match known {
                true => "in the file of PositionsOfImages, for each image",
                false => "unknown",
            };
            line(o, "ImageOrientationPatient", text);
        }
        for (name, text) in &self.more {
            line(o, name, text);
        }

        if f.kind == RawKind::Rgb8 {
            line(o, "ElementNumberOfChannels", "3");
        }
        let kind = match f.kind {
            RawKind::U8 | RawKind::Rgb8 => "MET_UCHAR",
            RawKind::I8 => "MET_CHAR",
            RawKind::U16 => "MET_USHORT",
            RawKind::I16 => "MET_SHORT",
            RawKind::U32 => "MET_UINT",
            RawKind::I32 => "MET_INT",
            RawKind::F32 => "MET_FLOAT",
            RawKind::F64 => "MET_DOUBLE",
        };
        line(o, "ElementType", kind);
        // Has to be the last one.
        line(o, "ElementDataFile", &self.file);
        out
    }

    /// Reads our own descriptions and those of other programs. Texts for people are left out.
    pub fn read(text: &str) -> Result<Self, RawHeaderError> {
        use RawHeaderError::{NotOne, Unknown};
        let lines: Vec<(&str, &str)> = text
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(name, value)| (name.trim(), value.trim()))
            .collect();
        let get = |name: &str| lines.iter().find(|l| l.0 == name).map(|l| l.1);
        let list = |name: &str| -> Option<Vec<f64>> {
            let values = get(name)?.split_whitespace().map(|v| v.parse::<f64>());
            let values: Vec<f64> = values.collect::<Result<_, _>>().ok()?;
            values.iter().all(|v| v.is_finite()).then_some(values)
        };
        let is = |name: &str| get(name).is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let sizes = get("DimSize").ok_or(NotOne)?;
        let sizes = sizes.split_whitespace().map(|v| v.parse::<u32>());
        let sizes: Vec<u32> = sizes.collect::<Result<_, _>>().map_err(|_| NotOne)?;
        let (width, height, frames) = match sizes[..] {
            [w, h] => (w, h, 1),
            [w, h, n] => (w, h, n),
            _ => return Err(Unknown("it has neither two nor three dimensions")),
        };
        if get("BinaryData").is_some_and(|v| v.eq_ignore_ascii_case("false")) {
            return Err(Unknown("the values are written as text"));
        }
        if is("CompressedData") {
            return Err(Unknown("the values are compressed"));
        }
        let channels = get("ElementNumberOfChannels").unwrap_or("1");
        let kind = match (get("ElementType").ok_or(NotOne)?, channels) {
            ("MET_UCHAR", "3") | ("MET_UCHAR_ARRAY", "3") => RawKind::Rgb8,
            ("MET_UCHAR", "1") => RawKind::U8,
            ("MET_CHAR", "1") => RawKind::I8,
            ("MET_USHORT", "1") => RawKind::U16,
            ("MET_SHORT", "1") => RawKind::I16,
            ("MET_UINT" | "MET_ULONG", "1") => RawKind::U32,
            ("MET_INT" | "MET_LONG", "1") => RawKind::I32,
            ("MET_FLOAT", "1") => RawKind::F32,
            ("MET_DOUBLE", "1") => RawKind::F64,
            _ => return Err(Unknown("the type of its values")),
        };
        let offset = match get("HeaderSize").map(str::parse::<u64>) {
            None => 0,
            Some(Ok(n)) => n,
            Some(Err(_)) => return Err(Unknown("where the pixels begin")),
        };
        let file = get("ElementDataFile").ok_or(NotOne)?;
        // Only beside the description: it must not lead to other places.
        let plain = !file.contains(['/', '\\', ':', '%']) && ![".", "..", ""].contains(&file);
        if !plain || file == "LOCAL" || file == "LIST" {
            return Err(Unknown("the pixels are not in one file beside it"));
        }

        let positive = |v: &[f64]| v.iter().all(|v| *v > 0.0);
        let common = list("ElementSpacing").filter(|v| positive(v));
        let own = get("PixelWidthAndHeightInMm");
        let spacing = match own {
            Some(_) => list("PixelWidthAndHeightInMm").filter(|v| positive(v)),
            None => common.clone(),
        };
        let spacing = spacing.and_then(|v| Some([*v.first()?, *v.get(1)?]));
        let distance = match get("DistanceOfImagesInMm") {
            Some(_) => list("DistanceOfImagesInMm").filter(|v| positive(v)),
            None => common.and_then(|v| v.get(2).map(|d| vec![*d])),
        };
        let distance = distance.and_then(|v| v.first().copied());
        let distance = distance.filter(|_| frames > 1);

        let order = place(&list, own.is_some(), frames);
        Ok(Self {
            format: RawFormat {
                width,
                height,
                frames,
                kind,
                big_endian: is("BinaryDataByteOrderMSB") || is("ElementByteOrderMSB"),
                offset,
                spacing,
                distance,
            },
            order: match (order, distance) {
                (Some(place), _) if frames == 1 => RawOrder::Single(place),
                (Some(place), Some(distance)) => RawOrder::Regular(place, distance),
                _ => RawOrder::Unknown,
            },
            file: file.to_owned(),
            more: Vec::new(),
        })
    }
}

/// Our own lines, or those of MetaImage. `None` when axes are none.
fn place(list: &dyn Fn(&str) -> Option<Vec<f64>>, ours: bool, frames: u32) -> Option<RawPlace> {
    let three = |v: &[f64]| -> Option<[f64; 3]> { v.try_into().ok() };
    let (axes, origin, step) = if ours {
        let axes = list("ImageOrientationPatient")?;
        let origin = list("FirstImagePositionPatient")?;
        (axes, origin, list("DirectionToNextImage"))
    } else {
        let matrix = list("TransformMatrix")?;
        let origin = list("Offset").or_else(|| list("Position"))?;
        let step = matrix.get(6..9).map(<[f64]>::to_vec);
        (matrix.get(..6)?.to_vec(), origin, step)
    };
    if axes.len() != 6 {
        return None;
    }
    let (row, column) = (three(&axes[..3])?, three(&axes[3..])?);
    let normal = cross(row, column);
    let step = match step {
        Some(step) => three(&step)?,
        None if frames == 1 => normal,
        None => return None,
    };
    let unit = |v| (dot(v, v) - 1.0).abs() < 1e-3;
    let good = unit(row)
        && unit(column)
        && dot(row, column).abs() < 1e-3
        && (dot(step, normal).abs() - 1.0).abs() < 1e-3;
    good.then_some(RawPlace {
        origin: three(&origin)?,
        axes: [row, column],
        step,
    })
}
