//! ROIs saved by Horos and OsiriX.
//!
//! Horos stores the ROIs of one image as `NSArchiver` data of an array of `ROI`
//! objects, inside a DICOM SR file (`SRAnnotation.mm`). The bytes are the value of
//! Encapsulated Document [`ENCAPSULATED_DOCUMENT`]; if that is absent, Horos reads
//! [`LEGACY_ROI`]. Reports, annotations and window states use the same element, so
//! select SR files by their series description [`SERIES_DESCRIPTION`]. The image is
//! named by the SR's Image Reference item (SOP Instance UID), and its frame by the
//! SR's Instance Number. Exported `.roi` files hold the same archive, and `.rois_series` files
//! an array for each volume of the series, of an array for each image, of its ROIs.
//!
//! The field order is that of `-[ROI initWithCoder:]` (`ROI.m`). Horos writes class
//! version 11; versions 12 to 15 come from OsiriX.

use crate::typedstream::{self, Archive, ObjectId, Value};
use crate::{Layer, Mask, Picture, PictureError, Point, Roi, Shape};
use std::fmt;
use std::sync::Arc;

mod write;
pub use write::{Place, VERSION, WriteError, encode_rois, encode_series};

/// DICOM tag (group, element) that holds the archive.
pub const ENCAPSULATED_DOCUMENT: (u16, u16) = (0x0042, 0x0011);
/// Tag used by old OsiriX versions.
pub const LEGACY_ROI: (u16, u16) = (0x0071, 0x0011);
pub const SERIES_DESCRIPTION: &str = "OsiriX ROI SR";

/// Newest class version whose fields are known.
pub const MAX_VERSION: i64 = 15;

/// Horos `ToolMode` values that can be ROIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Length,
    Rect,
    Oval,
    OpenPolygon,
    ClosedPolygon,
    Angle,
    Text,
    Arrow,
    Pencil,
    Point2D,
    Brush,
    Layer,
    Axis,
    Cobb,
    /// Two parallel lines and a perpendicular.
    Tagt,
    /// OsiriX only. Horos drops these two when it reads them.
    Ball,
    OvalAngle,
    Other(i32),
}

impl From<i32> for Kind {
    fn from(code: i32) -> Self {
        match code {
            5 => Kind::Length,
            6 => Kind::Rect,
            9 => Kind::Oval,
            10 => Kind::OpenPolygon,
            11 => Kind::ClosedPolygon,
            12 => Kind::Angle,
            13 => Kind::Text,
            14 => Kind::Arrow,
            15 => Kind::Pencil,
            19 => Kind::Point2D,
            20 => Kind::Brush,
            24 => Kind::Layer,
            26 => Kind::Axis,
            27 => Kind::Cobb,
            29 => Kind::Tagt,
            30 => Kind::Ball,
            31 => Kind::OvalAngle,
            other => Kind::Other(other),
        }
    }
}

/// An ROI as stored. `points`, `rect` and `image_origin` are untouched: `points` and
/// `rect` are in Horos pixel coordinates (integer = top-left corner of a pixel).
/// Fields newer than `version` have the defaults Horos gives them.
#[derive(Clone, Debug, PartialEq)]
pub struct ArchivedRoi {
    pub version: i64,
    pub kind: Kind,
    pub points: Vec<Point>,
    /// x, y, width, height. For an oval: centre and radii. For a point and text: position.
    pub rect: [f64; 4],
    pub thickness: f64,
    pub fill: bool,
    pub opacity: f64,
    /// 0..=65535 each.
    pub color: [f64; 3],
    /// For a text ROI, the text itself.
    pub name: Option<String>,
    pub comments: Option<String>,
    /// Column and row spacing in mm when the ROI was saved; 0 if unknown. Horos
    /// rescales an ROI if the image now has another spacing or origin.
    pub pixel_spacing: [f64; 2],
    pub image_origin: Point,
    /// Only for [`Kind::Brush`].
    pub brush: Option<Mask>,
    /// Slice index of each point, for polygons drawn across slices.
    pub z_positions: Vec<f64>,
    pub text_box_offset: [f64; 2],
    pub calcium_threshold: i64,
    pub display_calcium_scoring: bool,
    /// ROIs with the same non-zero value are selected together.
    pub group_id: f64,
    /// PNG or JPEG 2000 data of a [`Kind::Layer`].
    pub layer_image: Option<Vec<u8>>,
    /// A layer has the alpha of its picture. Otherwise the brighter, the less can be seen
    /// through it.
    pub layer_alpha: bool,
    /// A layer is shown in a colour of its own.
    pub layer_tinted: bool,
    /// Text shown beside the ROI when it was saved. Display strings, not data.
    pub text_lines: [Option<String>; 5],
    pub display_text: bool,
    pub selectable: bool,
    pub locked: bool,
    /// Shown on every image of the series.
    pub aliased: bool,
    /// Curve choice stored with the ROI. `None`: Horos follows its user setting.
    pub spline: Option<bool>,
    pub study_instance_uid: Option<String>,
    /// OsiriX oval with angle: the two angles, as stored.
    pub oval_angles: Option<[f64; 2]>,
    /// OsiriX rotation, as stored.
    pub rotation: f64,
    pub z_location: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportError {
    Archive(typedstream::Error),
    /// The archive is valid but is not an ROI or an array of ROIs.
    NotRois,
    UnsupportedVersion(i64),
    /// A field is missing or has the wrong type; the number is its position.
    BadField(usize),
    /// More or fewer fields than this version has.
    FieldCount,
    /// Decoded data would exceed [`Limits::max_output`].
    TooLarge,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Archive(e) => e.fmt(f),
            ImportError::NotRois => f.write_str("the archive does not contain ROIs"),
            ImportError::UnsupportedVersion(v) => write!(f, "unknown ROI version {v}"),
            ImportError::BadField(n) => write!(f, "ROI field {n} is missing or invalid"),
            ImportError::FieldCount => f.write_str("wrong number of ROI fields"),
            ImportError::TooLarge => f.write_str("the ROIs exceed the size limit"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<typedstream::Error> for ImportError {
    fn from(e: typedstream::Error) -> Self {
        ImportError::Archive(e)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub archive: typedstream::Limits,
    /// Bytes of points, masks, images and text over all ROIs. Needed because many
    /// ROIs in an archive can refer to the same large object.
    pub max_output: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            archive: typedstream::Limits::default(),
            max_output: 256 << 20,
        }
    }
}

/// Reads an archived array of ROIs, or a single ROI. A damaged ROI in a readable
/// archive gives an `Err` entry, so the others are not lost and the caller can warn.
pub fn decode_rois(data: &[u8]) -> Result<Vec<Result<ArchivedRoi, ImportError>>, ImportError> {
    decode_rois_with_limits(data, Limits::default())
}

pub fn decode_rois_with_limits(
    data: &[u8],
    limits: Limits,
) -> Result<Vec<Result<ArchivedRoi, ImportError>>, ImportError> {
    let archive = Archive::parse_with_limits(data, limits.archive)?;
    let mut decoder = Decoder {
        archive: &archive,
        output_left: limits.max_output,
    };
    let [Value::Object(root)] = archive.roots() else {
        return Err(ImportError::NotRois);
    };
    let single = [Value::Object(*root)];
    let items = if archive.is_kind_of(*root, "ROI") {
        &single
    } else {
        decoder.array(*root).ok_or(ImportError::NotRois)?
    };
    decoder.rois(items)
}

/// The ROIs of one image, each as it could be read.
pub type OfImage = Vec<Result<ArchivedRoi, ImportError>>;

/// Reads a `.rois_series` file: for each volume of the series, for each image, its ROIs. The
/// images have no names, only their order.
pub fn decode_series(data: &[u8]) -> Result<Vec<Vec<OfImage>>, ImportError> {
    decode_series_with_limits(data, Limits::default())
}

pub fn decode_series_with_limits(
    data: &[u8],
    limits: Limits,
) -> Result<Vec<Vec<OfImage>>, ImportError> {
    let archive = Archive::parse_with_limits(data, limits.archive)?;
    let mut decoder = Decoder {
        archive: &archive,
        output_left: limits.max_output,
    };
    let [root] = archive.roots() else {
        return Err(ImportError::NotRois);
    };
    let mut volumes = Vec::new();
    for volume in decoder.items(root)? {
        let mut images = Vec::new();
        for image in decoder.items(volume)? {
            // The same list can be named again and again, also when it is empty.
            decoder.spend(size_of::<OfImage>())?;
            let items = decoder.items(image)?;
            images.push(decoder.rois(items)?);
        }
        decoder.spend(size_of::<Vec<OfImage>>())?;
        volumes.push(images);
    }
    Ok(volumes)
}

struct Decoder<'d, 'a> {
    archive: &'d Archive<'a>,
    output_left: usize,
}

impl<'d, 'a> Decoder<'d, 'a> {
    fn spend(&mut self, bytes: usize) -> Result<(), ImportError> {
        self.output_left = self
            .output_left
            .checked_sub(bytes)
            .ok_or(ImportError::TooLarge)?;
        Ok(())
    }

    fn items(&self, value: &Value<'a>) -> Result<&'d [Value<'a>], ImportError> {
        let Value::Object(id) = value else {
            return Err(ImportError::NotRois);
        };
        self.array(*id).ok_or(ImportError::NotRois)
    }

    fn rois(&mut self, items: &[Value<'a>]) -> Result<OfImage, ImportError> {
        let mut rois = Vec::new();
        for item in items {
            let roi = match item {
                Value::Object(id) if self.archive.is_kind_of(*id, "ROI") => self.roi(*id),
                _ => Err(ImportError::NotRois),
            };
            if roi == Err(ImportError::TooLarge) {
                return Err(ImportError::TooLarge);
            }
            // Those that cannot be read need memory as well.
            if roi.is_err() {
                self.spend(size_of::<ArchivedRoi>())?;
            }
            rois.push(roi);
        }
        Ok(rois)
    }

    fn array(&self, id: ObjectId) -> Option<&'d [Value<'a>]> {
        let (count, items) = self.archive.values(id).split_first()?;
        let ok = self.archive.is_kind_of(id, "NSArray")
            && matches!(count, Value::Int(n) if usize::try_from(*n) == Ok(items.len()));
        ok.then_some(items)
    }

    fn string(&self, id: ObjectId) -> Option<&'a [u8]> {
        match self.archive.values(id) {
            [Value::Bytes(b)] if self.archive.is_kind_of(id, "NSString") => Some(b),
            _ => None,
        }
    }

    fn number(&self, id: ObjectId) -> Option<f64> {
        if !self.archive.is_kind_of(id, "NSNumber") {
            return None;
        }
        // An NSNumber is its type encoding, then the value.
        match self.archive.values(id) {
            [Value::Bytes(_), Value::Int(n)] => Some(*n as f64),
            [Value::Bytes(_), Value::Real(n)] => Some(*n).filter(|n| n.is_finite()),
            _ => None,
        }
    }

    fn data(&self, id: ObjectId) -> Option<&'a [u8]> {
        match self.archive.values(id) {
            [Value::Int(n), Value::Bytes(b)]
                if self.archive.is_kind_of(id, "NSData") && usize::try_from(*n) == Ok(b.len()) =>
            {
                Some(b)
            }
            _ => None,
        }
    }

    fn roi(&mut self, id: ObjectId) -> Result<ArchivedRoi, ImportError> {
        self.spend(size_of::<ArchivedRoi>())?;
        let version = self.archive.class_version(id, "ROI").unwrap_or_default();
        if !(0..=MAX_VERSION).contains(&version) {
            return Err(ImportError::UnsupportedVersion(version));
        }
        let mut f = Fields {
            values: self.archive.values(id),
            next: 0,
            decoder: self,
        };
        // One struct expression would hide that the order of these reads matters.
        let points = f.points()?;
        let rect = f.numbers_in_braces::<4>()?;
        let kind = Kind::from(f.integer()? as i32);
        f.number()?; // needQuartz
        let thickness = f.number()?;
        let fill = f.bool()?;
        let opacity = f.number()?;
        let color = [f.number()?, f.number()?, f.number()?];
        let name = f.text()?;
        let comments = f.text()?;
        let spacing_x = f.number()?;
        let [x, y] = f.numbers_in_braces()?;
        let spacing_y = if version >= 2 { f.number()? } else { spacing_x };

        let mut roi = ArchivedRoi {
            version,
            kind,
            points,
            rect,
            thickness,
            fill,
            opacity,
            color,
            name,
            comments,
            pixel_spacing: [spacing_x, spacing_y],
            image_origin: Point::new(x, y),
            brush: None,
            z_positions: Vec::new(),
            text_box_offset: [0.0; 2],
            calcium_threshold: 0,
            display_calcium_scoring: false,
            group_id: 0.0,
            layer_image: None,
            layer_alpha: true,
            layer_tinted: false,
            text_lines: Default::default(),
            display_text: true,
            selectable: true,
            locked: false,
            aliased: false,
            spline: None,
            study_instance_uid: None,
            oval_angles: None,
            rotation: 0.0,
            z_location: None,
        };
        if kind == Kind::Brush {
            roi.brush = Some(f.brush()?);
        }
        if version >= 3 {
            roi.z_positions = f.number_array()?;
        }
        if version >= 4 {
            roi.text_box_offset = [f.number()?, f.number()?];
        }
        if version >= 5 {
            roi.calcium_threshold = f.integer()?;
            roi.display_calcium_scoring = f.bool()?;
        }
        if version >= 6 {
            roi.group_id = f.number()?;
            if kind == Kind::Layer {
                roi.layer_image = f.data()?;
            }
            for line in &mut roi.text_lines {
                *line = f.text()?;
            }
        }
        if version >= 7 {
            roi.layer_alpha = f.bool()?;
            let can_colorize = f.bool()?;
            roi.layer_tinted = f.any()?.is_some() && can_colorize;
            roi.display_text = f.bool()?;
        }
        if version >= 8 {
            f.any()?; // canResizeLayer
        }
        if version >= 9 {
            roi.selectable = f.bool()?;
            roi.locked = f.bool()?;
        }
        if version >= 10 {
            roi.aliased = f.bool()?;
        }
        if version >= 11 {
            let is_spline = f.bool()?;
            roi.spline = f.bool()?.then_some(is_spline);
        }
        if version >= 12 {
            roi.study_instance_uid = f.text()?;
        }
        if version >= 13 && kind == Kind::OvalAngle {
            roi.oval_angles = Some([f.number()?, f.number()?]);
        }
        if version >= 14 {
            roi.rotation = f.number()?;
        }
        if version >= 15 {
            roi.z_location = Some(f.number()?);
        }
        // Horos never reads the rest of a ball, so its fields are not known.
        if f.next != f.values.len() && kind != Kind::Ball {
            return Err(ImportError::FieldCount);
        }
        Ok(roi)
    }
}

/// Reads the fields of one ROI in order.
struct Fields<'f, 'd, 'a> {
    values: &'d [Value<'a>],
    next: usize,
    decoder: &'f mut Decoder<'d, 'a>,
}

impl<'d, 'a> Fields<'_, 'd, 'a> {
    fn bad<T>(&self) -> Result<T, ImportError> {
        Err(ImportError::BadField(self.next))
    }

    fn any(&mut self) -> Result<Option<ObjectId>, ImportError> {
        let value = self.values.get(self.next).ok_or(ImportError::FieldCount)?;
        self.next += 1;
        match value {
            Value::Nil => Ok(None),
            Value::Object(id) => Ok(Some(*id)),
            _ => self.bad(),
        }
    }

    /// Next field through `read`; nil and other classes are errors.
    fn required<T>(
        &mut self,
        read: impl FnOnce(&Decoder<'d, 'a>, ObjectId) -> Option<T>,
    ) -> Result<T, ImportError> {
        let id = self.any()?;
        id.and_then(|id| read(self.decoder, id))
            .map_or_else(|| self.bad(), Ok)
    }

    fn number(&mut self) -> Result<f64, ImportError> {
        self.required(Decoder::number)
    }

    fn integer(&mut self) -> Result<i64, ImportError> {
        self.number().map(|n| n as i64)
    }

    fn bool(&mut self) -> Result<bool, ImportError> {
        self.number().map(|n| n != 0.0)
    }

    fn text(&mut self) -> Result<Option<String>, ImportError> {
        let Some(id) = self.any()? else {
            return Ok(None);
        };
        let Some(bytes) = self.decoder.string(id) else {
            return self.bad();
        };
        // Invalid UTF-8 can grow threefold.
        self.decoder.spend(bytes.len().saturating_mul(3))?;
        Ok(Some(String::from_utf8_lossy(bytes).into_owned()))
    }

    fn data(&mut self) -> Result<Option<Vec<u8>>, ImportError> {
        let Some(id) = self.any()? else {
            return Ok(None);
        };
        let Some(bytes) = self.decoder.data(id) else {
            return self.bad();
        };
        self.decoder.spend(bytes.len())?;
        Ok(Some(bytes.to_vec()))
    }

    fn numbers_in_braces<const N: usize>(&mut self) -> Result<[f64; N], ImportError> {
        let text = self.required(Decoder::string)?;
        parse_braces(text).map_or_else(|| self.bad(), Ok)
    }

    fn points(&mut self) -> Result<Vec<Point>, ImportError> {
        let items = self.required(Decoder::array)?;
        self.decoder.spend(size_of_val(items))?;
        let point = |item: &Value<'a>| {
            let Value::Object(id) = item else { return None };
            let archive = self.decoder.archive;
            match archive.values(*id) {
                [Value::Object(s)] if archive.is_kind_of(*id, "MyPoint") => {
                    parse_braces(self.decoder.string(*s)?).map(|[x, y]| Point::new(x, y))
                }
                _ => None,
            }
        };
        let points: Option<Vec<_>> = items.iter().map(point).collect();
        points.map_or_else(|| self.bad(), Ok)
    }

    fn number_array(&mut self) -> Result<Vec<f64>, ImportError> {
        let Some(id) = self.any()? else {
            return Ok(Vec::new());
        };
        let Some(items) = self.decoder.array(id) else {
            return self.bad();
        };
        self.decoder.spend(size_of_val(items))?;
        let number = |item: &Value<'a>| match item {
            Value::Object(id) => self.decoder.number(*id),
            _ => None,
        };
        let numbers: Option<Vec<_>> = items.iter().map(number).collect();
        numbers.map_or_else(|| self.bad(), Ok)
    }

    fn brush(&mut self) -> Result<Mask, ImportError> {
        let mut int = || self.integer();
        // Width and height are each followed by an unused number, and the position
        // of the first pixel by that of the last, which Horos computes itself.
        let [width, _, height, _, x, y, _, _] = [
            int()?,
            int()?,
            int()?,
            int()?,
            int()?,
            int()?,
            int()?,
            int()?,
        ];
        let data = self.data()?.unwrap_or_default();
        let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
            return self.bad();
        };
        let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) else {
            return self.bad();
        };
        Mask::new(x, y, w, h, data).map_or_else(|| self.bad(), Ok)
    }
}

/// Parses `{1, 2}` or `{{1, 2}, {3, 4}}` (`NSStringFromPoint`, `NSStringFromRect`).
fn parse_braces<const N: usize>(text: &[u8]) -> Option<[f64; N]> {
    let text = std::str::from_utf8(text).ok().filter(|t| t.len() <= 1024)?;
    let mut out = [0.0; N];
    let mut parts = text
        .split(|c: char| "{}, ".contains(c))
        .filter(|p| !p.is_empty());
    for v in &mut out {
        *v = parts.next()?.parse().ok().filter(|v: &f64| v.is_finite())?;
    }
    parts.next().is_none().then_some(out)
}

/// Why an archived ROI has no counterpart in [`Shape`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvertError {
    UnsupportedKind(Kind),
    /// Rotated OsiriX ROI: ignoring the rotation would change what it measures.
    Rotated,
    /// Too few points for this kind.
    MissingPoints,
    /// Of a layer.
    Picture(PictureError),
    /// A layer in a colour of its own.
    Tinted,
}

impl ConvertError {
    /// The ROI can be read, and is of a kind that this program does not have. Otherwise it is
    /// damaged.
    pub fn is_other_kind(&self) -> bool {
        matches!(
            self,
            ConvertError::UnsupportedKind(_)
                | ConvertError::Tinted
                | ConvertError::Picture(PictureError::OtherFormat)
        )
    }
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConvertError::UnsupportedKind(k) => write!(f, "ROIs of kind {k:?} are not supported"),
            ConvertError::Rotated => f.write_str("rotated ROIs are not supported"),
            ConvertError::MissingPoints => f.write_str("the ROI has too few points"),
            ConvertError::Picture(e) => e.fmt(f),
            ConvertError::Tinted => f.write_str("coloured layers are not supported"),
        }
    }
}

impl std::error::Error for ConvertError {}

impl ArchivedRoi {
    /// Converts to this crate's model and pixel coordinates (0.5 is subtracted, see
    /// the crate documentation). [`ArchivedRoi::spline`] becomes [`Roi::smooth`]; if
    /// the archive does not have it, see [`Roi::smoothing_unknown`].
    pub fn to_roi(&self) -> Result<Roi, ConvertError> {
        if self.rotation != 0.0 {
            return Err(ConvertError::Rotated);
        }
        let at = |x: f64, y: f64| Point::new(x - 0.5, y - 0.5);
        let points = || self.points.iter().map(|p| at(p.x, p.y)).collect::<Vec<_>>();
        let [x, y, w, h] = self.rect;
        let shape = match (self.kind, points().as_slice()) {
            (Kind::Rect, _) => Shape::Rect {
                a: at(x, y),
                b: at(x + w, y + h),
            },
            (Kind::Oval, _) => Shape::Oval {
                center: at(x, y),
                rx: w.abs(),
                ry: h.abs(),
            },
            (Kind::Point2D, _) => Shape::Point(at(x, y)),
            (Kind::Text, _) => Shape::Text {
                at: at(x, y),
                text: self.name.clone().unwrap_or_default(),
            },
            (Kind::Brush, _) => Shape::Brush(self.brush.clone().unwrap_or_else(Mask::empty)),
            (Kind::Length, &[a, b, ..]) => Shape::Length { a, b },
            (Kind::Angle, &[a, vertex, b, ..]) => Shape::Angle { a, vertex, b },
            (Kind::Cobb, &[a, b, c, d, ..]) => Shape::Cobb {
                first: [a, b],
                second: [c, d],
            },
            (Kind::Axis, &[a, b, c, d, ..]) => Shape::Axis([a, b, c, d]),
            // Two lines from their feet, then the line that they stand on. Horos takes pixels
            // for squares there.
            (Kind::Tagt, &[_, first, _, second, a, b, ..]) => Shape::Perpendicular {
                line: [a, b],
                ends: [first, second],
                aspect: 1.0,
            },
            (Kind::Arrow, &[head, tail]) => Shape::Arrow { head, tail },
            (Kind::Layer, &[a, b, c, d]) => {
                if self.layer_tinted {
                    return Err(ConvertError::Tinted);
                }
                let png = self.layer_image.as_deref().unwrap_or_default();
                let mut picture = Picture::from_png(png).map_err(ConvertError::Picture)?;
                if !self.layer_alpha {
                    picture = picture.brightness_as_alpha();
                }
                Shape::Layer(Layer {
                    corners: [a, b, c, d],
                    picture: Arc::new(picture),
                })
            }
            // Horos turns an arrow with more points into an open polygon.
            (Kind::OpenPolygon, [_, ..]) | (Kind::Arrow, [_, _, _, ..]) => {
                Shape::OpenPolygon(points())
            }
            (Kind::ClosedPolygon, [_, ..]) => Shape::ClosedPolygon(points()),
            (Kind::Pencil, [_, ..]) => Shape::Pencil(points()),
            (
                Kind::Length
                | Kind::Angle
                | Kind::Cobb
                | Kind::Axis
                | Kind::Tagt
                | Kind::Arrow
                | Kind::OpenPolygon
                | Kind::ClosedPolygon
                | Kind::Pencil
                | Kind::Layer,
                _,
            ) => return Err(ConvertError::MissingPoints),
            (kind, _) => return Err(ConvertError::UnsupportedKind(kind)),
        };
        Ok(Roi {
            shape,
            smooth: self.spline,
            name: self.name.clone().unwrap_or_default(),
            comments: self.comments.clone().unwrap_or_default(),
            color: self.color.map(|c| (c / 65535.0).clamp(0.0, 1.0) as f32),
            opacity: self.opacity.clamp(0.0, 1.0) as f32,
            thickness: self.thickness as f32,
            locked: self.locked,
            selectable: self.selectable,
            // A time, only compared with others. 0 is no group.
            group: (self.group_id.is_finite() && self.group_id != 0.0)
                .then(|| self.group_id.to_bits()),
        })
    }
}
