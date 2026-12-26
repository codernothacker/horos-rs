//! ROIs as Horos archives them (`-[ROI encodeWithCoder:]`, class version 11).

use super::{ArchivedRoi, Kind};
use crate::archiver::{Class, Number, Writer};
use crate::{Mask, PictureError, Point, Roi, Shape};
use std::fmt;

/// The version that Horos writes.
pub const VERSION: i64 = 11;

const ROI: Class = &[("ROI", VERSION as i32), ("NSObject", 0)];
const POINT: Class = &[("MyPoint", 0), ("NSObject", 0)];

/// Coordinates and sizes beyond this are a mistake.
const FAR: f64 = 1e9;
/// Horos and [`super::Limits`] read no larger files.
const MAX_FILE: usize = 256 << 20;

/// The image that an ROI is on, as Horos compares it with the image it is loaded on: when both
/// differ, Horos moves and scales the ROI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Column and row spacing in mm, or zeros when the file has none.
    pub spacing: [f64; 2],
    /// Image Position (Patient) times the direction of the rows, and times that of the columns
    /// (`+[DCMPix originCorrectedAccordingToOrientation:]`).
    pub origin: Point,
}

impl Place {
    /// `None`: the file does not say where the image is in the patient. Horos then takes the
    /// corner of the patient system and the usual directions.
    pub fn new(spacing: Option<[f64; 2]>, position: Option<([f64; 3], [[f64; 3]; 2])>) -> Self {
        let along = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let origin = position.map_or(Point::new(0.0, 0.0), |(at, [row, column])| {
            Point::new(along(at, row), along(at, column))
        });
        Place {
            spacing: spacing.unwrap_or_default(),
            origin,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// A coordinate or size that is no number, or one far outside of every image.
    BadNumber,
    /// A brush without pixels, or a polygon without points.
    Empty,
    /// Horos does not know this kind.
    Unsupported(Kind),
    TooLarge,
    Picture(PictureError),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::BadNumber => f.write_str("the ROI has a coordinate that is not possible"),
            WriteError::Empty => f.write_str("the ROI is empty"),
            WriteError::Unsupported(k) => write!(f, "ROIs of kind {k:?} cannot be written"),
            WriteError::TooLarge => f.write_str("the ROIs are too large for one file"),
            WriteError::Picture(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for WriteError {}

impl Kind {
    fn code(self) -> i32 {
        match self {
            Kind::Length => 5,
            Kind::Rect => 6,
            Kind::Oval => 9,
            Kind::OpenPolygon => 10,
            Kind::ClosedPolygon => 11,
            Kind::Angle => 12,
            Kind::Text => 13,
            Kind::Arrow => 14,
            Kind::Pencil => 15,
            Kind::Point2D => 19,
            Kind::Brush => 20,
            Kind::Layer => 24,
            Kind::Axis => 26,
            Kind::Cobb => 27,
            Kind::Tagt => 29,
            Kind::Ball => 30,
            Kind::OvalAngle => 31,
            Kind::Other(code) => code,
        }
    }
}

impl ArchivedRoi {
    /// The opposite of [`ArchivedRoi::to_roi`]: 0.5 is added to every coordinate.
    ///
    /// Horos has no place for the text of a text ROI beside its name, so a name that is not the
    /// text is lost.
    pub fn from_roi(roi: &Roi, place: Place) -> Result<Self, WriteError> {
        let out = |p: &Point| Point::new(p.x + 0.5, p.y + 0.5);
        let all = |p: &[Point]| p.iter().map(out).collect::<Vec<_>>();
        let (mut points, mut rect) = (Vec::new(), [0.0; 4]);
        let mut name = &roi.name;
        let (mut brush, mut layer_image) = (None, None);
        let mut at = |p: &Point, w: f64, h: f64| rect = [p.x + 0.5, p.y + 0.5, w, h];
        let kind = match &roi.shape {
            Shape::Length { a, b } => {
                points = all(&[*a, *b]);
                Kind::Length
            }
            Shape::Angle { a, vertex, b } => {
                points = all(&[*a, *vertex, *b]);
                Kind::Angle
            }
            Shape::Cobb { first, second } => {
                points = all(&[*first, *second].concat());
                Kind::Cobb
            }
            Shape::Axis(p) => {
                points = all(p);
                Kind::Axis
            }
            Shape::Perpendicular { line, ends, .. } => {
                let feet = roi.shape.feet().unwrap_or(*ends);
                points = all(&[feet[0], ends[0], feet[1], ends[1], line[0], line[1]]);
                Kind::Tagt
            }
            Shape::Arrow { head, tail } => {
                points = all(&[*head, *tail]);
                Kind::Arrow
            }
            Shape::Rect { a, b } => {
                let corner = Point::new(a.x.min(b.x), a.y.min(b.y));
                at(&corner, (b.x - a.x).abs(), (b.y - a.y).abs());
                Kind::Rect
            }
            Shape::Oval { center, rx, ry } => {
                at(center, rx.abs(), ry.abs());
                Kind::Oval
            }
            Shape::Point(p) => {
                at(p, 0.0, 0.0);
                Kind::Point2D
            }
            Shape::Text { at: p, text } => {
                at(p, 0.0, 0.0);
                name = text;
                Kind::Text
            }
            Shape::ClosedPolygon(p) => {
                points = all(p);
                Kind::ClosedPolygon
            }
            Shape::OpenPolygon(p) => {
                points = all(p);
                Kind::OpenPolygon
            }
            Shape::Pencil(p) => {
                points = all(p);
                Kind::Pencil
            }
            Shape::Brush(mask) => {
                brush = Some(mask.cropped());
                Kind::Brush
            }
            Shape::Layer(layer) => {
                points = all(&layer.corners);
                layer_image = Some(layer.picture.to_png().map_err(WriteError::Picture)?);
                Kind::Layer
            }
        };
        let is_curve = matches!(kind, Kind::ClosedPolygon | Kind::OpenPolygon | Kind::Pencil);
        if is_curve && points.is_empty() || brush.as_ref().is_some_and(|m| m.count() == 0) {
            return Err(WriteError::Empty);
        }
        // The numbers of our groups are any bits.
        let group = |bits: u64| {
            let time = f64::from_bits(bits);
            let ok = time.is_finite() && time != 0.0;
            if ok { time } else { (bits | 1) as f64 }
        };
        Ok(ArchivedRoi {
            version: VERSION,
            kind,
            points,
            rect,
            thickness: roi.thickness.into(),
            fill: false,
            opacity: roi.opacity.into(),
            color: roi.color.map(|c| (f64::from(c) * 65535.0).round()),
            name: Some(name.clone()),
            comments: Some(roi.comments.clone()),
            pixel_spacing: place.spacing,
            image_origin: place.origin,
            brush,
            z_positions: Vec::new(),
            text_box_offset: [0.0; 2],
            calcium_threshold: 0,
            display_calcium_scoring: false,
            group_id: roi.group.map_or(0.0, group),
            layer_image,
            layer_alpha: true,
            layer_tinted: false,
            text_lines: Default::default(),
            display_text: true,
            selectable: roi.selectable,
            locked: roi.locked,
            aliased: false,
            spline: roi.smooth.filter(|_| is_curve),
            study_instance_uid: None,
            oval_angles: None,
            rotation: 0.0,
            z_location: None,
        })
    }

    fn check(&self) -> Result<(), WriteError> {
        if matches!(self.kind, Kind::Ball | Kind::OvalAngle | Kind::Other(_)) {
            return Err(WriteError::Unsupported(self.kind));
        }
        let near = |v: f64| v.is_finite() && v.abs() <= FAR;
        let points = self.points.iter().chain([&self.image_origin]);
        let ok = points.into_iter().all(|p| near(p.x) && near(p.y))
            && (self.rect.iter())
                .chain(&self.color)
                .chain(&self.pixel_spacing)
                .chain(&self.text_box_offset)
                .chain(&self.z_positions)
                .chain([&self.thickness, &self.opacity])
                .all(|v| near(*v))
            && self.group_id.is_finite();
        ok.then_some(()).ok_or(WriteError::BadNumber)
    }
}

/// The file `.roi` ("Save Selected ROI(s)"): ROIs of one image.
pub fn encode_rois(rois: &[ArchivedRoi]) -> Result<Vec<u8>, WriteError> {
    let mut w = Writer::new();
    list(&mut w, rois)?;
    Ok(w.finish())
}

/// The file `.rois_series` ("Save All ROIs of this Series"): the ROIs of each image in the
/// order that the images are shown in, also of those without any. Horos has a list like that
/// for every volume of a series with time; this writes one.
pub fn encode_series(images: &[Vec<ArchivedRoi>]) -> Result<Vec<u8>, WriteError> {
    let mut w = Writer::new();
    let mut result = Ok(());
    w.mutable_array(&[images], |w, images| {
        w.mutable_array(images, |w, rois| {
            if result.is_ok() {
                result = list(w, rois);
            }
        });
    });
    result?;
    Ok(w.finish())
}

fn list(w: &mut Writer, rois: &[ArchivedRoi]) -> Result<(), WriteError> {
    for roi in rois {
        roi.check()?;
    }
    let mut full = false;
    w.mutable_array(rois, |w, roi| {
        full |= w.len() > MAX_FILE;
        if !full {
            w.object(ROI, |w| encode(w, roi));
        }
    });
    if full || w.len() > MAX_FILE {
        return Err(WriteError::TooLarge);
    }
    Ok(())
}

fn encode(w: &mut Writer, roi: &ArchivedRoi) {
    use Number::{Bool, Double, Float, Int};
    let braces = |p: &Point| format!("{{{}, {}}}", p.x, p.y);
    let text = |w: &mut Writer, text: &Option<String>| match text {
        Some(text) => w.string(text),
        None => w.nil(),
    };
    w.mutable_array(&roi.points, |w, p| {
        w.object(POINT, |w| w.string(&braces(p)));
    });
    let [x, y, width, height] = roi.rect;
    w.string(&format!("{{{{{x}, {y}}}, {{{width}, {height}}}}}"));
    let [r, g, b] = roi.color;
    let fill = if roi.fill { 1.0 } else { 0.0 };
    let need_quartz = 0.0;
    let kind = f64::from(roi.kind.code());
    for v in [kind, need_quartz, roi.thickness, fill, roi.opacity, r, g, b] {
        w.number(Float(v as f32));
    }
    text(w, &roi.name);
    text(w, &roi.comments);
    w.number(Float(roi.pixel_spacing[0] as f32));
    w.string(&braces(&roi.image_origin));
    w.number(Float(roi.pixel_spacing[1] as f32));
    if roi.kind == Kind::Brush {
        let empty = Mask::empty();
        let mask = roi.brush.as_ref().unwrap_or(&empty);
        let (x, y, width, height) = mask.bounds();
        let size = [width, height].map(|v| v.min(i32::MAX as u32) as i32);
        for v in [size[0], 0, size[1], 0, x, y] {
            w.number(Int(v));
        }
        w.number(Int(x.saturating_add(size[0])));
        w.number(Int(y.saturating_add(size[1])));
        w.data(mask.data());
    }
    w.mutable_array(&roi.z_positions, |w, z| w.number(Float(*z as f32)));
    for v in roi.text_box_offset {
        w.number(Float(v as f32));
    }
    w.number(Int(roi.calcium_threshold.clamp(0, 1 << 20) as i32));
    w.number(Bool(roi.display_calcium_scoring));
    w.number(Double(roi.group_id));
    if roi.kind == Kind::Layer {
        match &roi.layer_image {
            Some(png) => w.data(png),
            None => w.nil(),
        }
    }
    for line in &roi.text_lines {
        text(w, line);
    }
    w.number(Bool(roi.layer_alpha));
    w.number(Bool(false)); // canColorizeLayer
    w.nil(); // layerColor
    w.number(Bool(roi.display_text));
    w.number(Bool(false)); // canResizeLayer
    w.number(Bool(roi.selectable));
    w.number(Bool(roi.locked));
    w.number(Bool(roi.aliased));
    w.number(Bool(roi.spline == Some(true)));
    w.number(Bool(roi.spline.is_some()));
}
