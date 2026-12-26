//! Files of ROIs as Horos has them: `.roi` for one image and `.rois_series` for all images of a
//! series. Neither says which image it belongs to, so the user shows the image or the series
//! first. The ROIs of a `.rois_series` file are in the order of the images, and it is only
//! opened when it is for as many images as the series has.

use super::images::{Facts, InFile, Place};
use super::store::count;
use super::xml_file;
use crate::films;
use crate::settings::write_whole;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use viewer_roi::horos::{
    self, ArchivedRoi, ConvertError, ImportError, Kind, decode_rois, decode_series,
};
use viewer_roi::{LengthUnit, Point, Roi, Shape, Spacing, length};
use viewer_roi_tools::{ImageKey, Style};

/// Far more than Horos ever writes.
const LARGEST: u64 = 256 << 20;

pub const NO_SERIES: &str = "A .rois_series file does not say which images its ROIs belong to. \
     Show the series first, then open the file there.";

pub const NO_IMAGE: &str = "A .roi file does not say which image it belongs to. Show the image \
     first, then open the file there.";

/// ROIs of files, and what the user has to know about them.
#[derive(Debug, Default)]
pub struct Opened {
    pub rois: Vec<(ImageKey, Roi)>,
    pub notes: Vec<String>,
    /// Of XML files. The user looks at where they would go before they are added.
    pub offered: xml_file::Offered,
}

fn has_ending(path: &Path, ending: &str) -> bool {
    let own = path.extension().and_then(|e| e.to_str());
    own.is_some_and(|e| e.eq_ignore_ascii_case(ending))
}

pub fn is_series_file(path: &Path) -> bool {
    has_ending(path, "rois_series")
}

/// "Export to XML" of Horos.
fn is_xml_file(path: &Path) -> bool {
    has_ending(path, "xml")
}

/// Whether [`open`] is for this file.
pub fn is_horos_file(path: &Path) -> bool {
    has_ending(path, "roi") || is_series_file(path) || is_xml_file(path)
}

/// What to say when files are dropped where no image is.
pub fn refused_without_image(paths: &[PathBuf]) -> &'static str {
    if paths.iter().all(|p| is_series_file(p)) {
        NO_SERIES
    } else {
        NO_IMAGE
    }
}

/// The layers of all files together, in bytes. A small file can hold large pictures.
const PICTURES: usize = 512 << 20;

/// What was found in the files while they are read.
struct Reading {
    out: Opened,
    other_kinds: Vec<(String, usize)>,
    other_study: usize,
    other_size: usize,
    other_place: usize,
    outside: usize,
    on_series: usize,
    unknown_curve: usize,
    /// Those of `.rois_series` files.
    by_order: usize,
    pictures_left: usize,
}

impl Reading {
    /// `name` is that of the file. It may name a patient, but only the user sees it here.
    fn take(
        &mut self,
        archived: Result<ArchivedRoi, ImportError>,
        key: ImageKey,
        facts: &Facts,
        name: &str,
    ) {
        let archived = match archived {
            Ok(archived) => archived,
            Err(why) => {
                self.tell(format!("An ROI in {name} cannot be read: {why}."));
                return;
            }
        };
        let too_large = archived.layer_image.is_some() && self.pictures_left == 0;
        let roi = match archived.to_roi() {
            _ if too_large => {
                self.tell(format!(
                    "Layers in {name} were left out: they are too large."
                ));
                return;
            }
            Ok(roi) => roi,
            Err(ConvertError::UnsupportedKind(kind)) => {
                add(&mut self.other_kinds, kind_name(kind));
                return;
            }
            Err(why) => {
                self.tell(format!("An ROI in {name} was left out: {why}."));
                return;
            }
        };
        if let Shape::Layer(layer) = &roi.shape {
            let bytes = layer.picture.rgba().len();
            self.pictures_left = self.pictures_left.saturating_sub(bytes);
        }
        if !is_on_image(&roi, facts) {
            self.outside += 1;
            return;
        }
        let study = facts.study.as_ref().map(|s| s.study_instance_uid());
        let its = archived.study_instance_uid.as_deref();
        let its = its.map(str::trim).filter(|s| !s.is_empty());
        self.other_study += usize::from(its.is_some() && study.is_some() && its != study);
        let same = same_size(archived.pixel_spacing, facts.source.spacing);
        self.other_size += usize::from(!same);
        self.other_place += usize::from(!same_place(archived.image_origin, facts));
        self.on_series += usize::from(archived.aliased);
        self.unknown_curve += usize::from(roi.smoothing_unknown());
        self.out.rois.push((key, roi));
    }

    /// Once, also when it is so for thousands.
    fn tell(&mut self, note: String) {
        if self.out.notes.len() < 50 && !self.out.notes.contains(&note) {
            self.out.notes.push(note);
        }
    }
}

/// Reads files for the image that is described by `facts`, or for its series. That is `None`
/// when the library does not know the order of its images.
pub fn open(
    paths: &[PathBuf],
    key: ImageKey,
    facts: &Facts,
    series: Option<&[(ImageKey, Place)]>,
    images: &films::Source,
    style: &Style,
) -> Opened {
    let mut r = Reading {
        out: Opened::default(),
        other_kinds: Vec::new(),
        other_study: 0,
        other_size: 0,
        other_place: 0,
        outside: 0,
        on_series: 0,
        unknown_curve: 0,
        by_order: 0,
        pictures_left: PICTURES,
    };
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if is_xml_file(path) {
            let here = (key, facts);
            if let Err(why) =
                xml_file::open(&mut r.out.offered, path, &name, here, series, images, style)
            {
                r.tell(format!("{name} was not opened: {why}."));
            }
            continue;
        }
        let bytes = match read(path, LARGEST) {
            Ok(bytes) => bytes,
            Err(why) => {
                r.tell(format!("{name} is not a readable ROI file: {why}."));
                continue;
            }
        };
        if is_series_file(path) {
            let before = r.out.rois.len();
            if let Err(why) = open_series(&mut r, &bytes, &name, series, images) {
                r.tell(format!("{name} was not opened: {why}."));
            }
            r.by_order += r.out.rois.len() - before;
            continue;
        }
        match decode_rois(&bytes) {
            Ok(archived) => {
                if archived.is_empty() {
                    r.tell(format!("{name} has no ROIs."));
                }
                for archived in archived {
                    r.take(archived, key, facts, &name);
                }
            }
            Err(why) => r.tell(format!("{name} is not a readable ROI file: {why}.")),
        }
    }
    told(r)
}

/// Nothing is taken of a file that does not fit the series.
fn open_series(
    r: &mut Reading,
    bytes: &[u8],
    name: &str,
    series: Option<&[(ImageKey, Place)]>,
    images: &films::Source,
) -> Result<(), String> {
    let series = series.ok_or("the order of the images of this series is not known")?;
    let mut volumes = decode_series(bytes).map_err(|e| e.to_string())?;
    let volume = volumes.pop().ok_or("it has no images")?;
    if !volumes.is_empty() {
        let all = volumes.len() + 1;
        return Err(format!(
            "it is for {all} volumes that follow each other in time, and only one can be opened"
        ));
    }
    if volume.len() != series.len() {
        return Err(format!(
            "it is for {}, and the series that is shown has {}, so the ROIs would be on wrong \
             ones",
            count(volume.len(), "image", "images"),
            series.len()
        ));
    }
    if volume.iter().all(Vec::is_empty) {
        return Err("it has no ROIs".into());
    }
    let with = volume
        .into_iter()
        .zip(series)
        .filter(|(v, _)| !v.is_empty());
    for (rois, (key, place)) in with {
        let facts = match Facts::read(*key, place, images) {
            Ok(facts) => facts,
            Err(why) => {
                let rois = count(rois.len(), "ROI", "ROIs");
                r.tell(format!("{rois} of {name} left out. {why}"));
                continue;
            }
        };
        for archived in rois {
            r.take(archived, *key, &facts, name);
        }
    }
    Ok(())
}

/// The notes about all files.
fn told(r: Reading) -> Opened {
    let Reading {
        mut out,
        other_kinds,
        other_study,
        other_size,
        other_place,
        outside,
        on_series,
        unknown_curve,
        by_order,
        ..
    } = r;
    let rois = |n| count(n, "ROI", "ROIs");
    let were = |n| if n == 1 { "was" } else { "were" };
    let here = out.rois.len() - by_order;
    if here > 0 {
        out.notes.push(format!(
            "{} from Horos {} placed on the image that was shown. The files do not say which \
             image they belong to, so make sure that it is the right one.",
            rois(here),
            were(here)
        ));
    }
    if by_order > 0 {
        out.notes.push(format!(
            "{} from Horos {} placed on the images of the series, the first of the file on the \
             first here. The file does not name them, so make sure that Horos had the same \
             series in the same order.",
            rois(by_order),
            were(by_order)
        ));
    }
    if other_study > 0 {
        out.notes.push(format!(
            "{}: drawn on an image of another study.",
            rois(other_study)
        ));
    }
    if other_size > 0 {
        out.notes.push(format!(
            "{}: drawn on an image with pixels of another size. The outline has the same pixels \
             here, so lengths and areas in mm are not those of Horos.",
            rois(other_size)
        ));
    }
    if other_place > 0 {
        out.notes.push(format!(
            "{}: drawn on an image at another place in the patient. The outline has the same \
             pixels here.",
            rois(other_place)
        ));
    }
    if on_series > 0 {
        out.notes.push(format!(
            "{}: shown on all images of the series in Horos, and on one image here.",
            rois(on_series)
        ));
    }
    if unknown_curve > 0 {
        out.notes.push(format!(
            "{}: Horos did not note whether the outline is a smooth curve. It is taken as one, \
             so length and area can differ a little from Horos.",
            count(unknown_curve, "outline", "outlines")
        ));
    }
    if outside > 0 {
        out.notes.push(format!(
            "{}: left out, because the outline does not touch this image.",
            rois(outside)
        ));
    }
    if !other_kinds.is_empty() {
        let all = other_kinds.iter().map(|k| k.1).sum();
        let kinds = other_kinds.iter().map(|(k, n)| format!("{k} ({n})"));
        out.notes.push(format!(
            "{}: left out, because this program does not have the kind: {}.",
            rois(all),
            kinds.collect::<Vec<_>>().join(", ")
        ));
    }
    out
}

fn add(list: &mut Vec<(String, usize)>, text: String) {
    match list.iter_mut().find(|p| p.0 == text) {
        Some(p) => p.1 += 1,
        None => list.push((text, 1)),
    }
}

/// As the menus of Horos call it.
pub fn kind_name(kind: Kind) -> String {
    match kind {
        Kind::Tagt => "TAGT".into(),
        Kind::Other(code) => format!("number {code}"),
        kind => format!("{kind:?}"),
    }
}

pub(super) fn read(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let failed = |e: std::io::Error| format!("it cannot be read, {}", e.kind());
    let file = std::fs::File::open(path).map_err(failed)?;
    let mut bytes = Vec::new();
    // The size of a file can change while it is read.
    let read = file.take(most + 1).read_to_end(&mut bytes);
    if read.map_err(failed)? as u64 > most {
        return Err("it is too large".into());
    }
    Ok(bytes)
}

pub(super) fn is_on_image(roi: &Roi, facts: &Facts) -> bool {
    let points = match &roi.shape {
        Shape::Brush(mask) => {
            let (x, y, w, h) = mask.bounds();
            if w == 0 || h == 0 {
                return false;
            }
            let last = |from: i32, size: u32| f64::from(from) + f64::from(size) - 1.0;
            vec![
                Point::new(x.into(), y.into()),
                Point::new(last(x, w), last(y, h)),
            ]
        }
        Shape::Oval { center, rx, ry } => vec![
            Point::new(center.x - rx, center.y - ry),
            Point::new(center.x + rx, center.y + ry),
        ],
        shape => shape.ends(),
    };
    if points.is_empty() || !points.iter().all(Point::is_finite) {
        return false;
    }
    let meets = |of: fn(&Point) -> f64, size: u32| {
        let low = points.iter().map(of).fold(f64::MAX, f64::min);
        let high = points.iter().map(of).fold(f64::MIN, f64::max);
        high >= -0.5 && low <= f64::from(size) - 0.5
    };
    meets(|p| p.x, facts.info.width) && meets(|p| p.y, facts.info.height)
}

/// Horos notes 0 where it knows no size.
fn same_size([column, row]: [f64; 2], here: Spacing) -> bool {
    let step = |x, y| Shape::Length {
        a: Point::new(0.0, 0.0),
        b: Point::new(x, y),
    };
    let known = here.unit() == LengthUnit::Millimetre;
    let near = |there: f64, here: Option<f64>| {
        if there <= 0.0 || !known {
            return (there <= 0.0) != known;
        }
        here.is_some_and(|here| (there / here - 1.0).abs() < 1e-4)
    };
    near(column, length(&step(1.0, 0.0), here)) && near(row, length(&step(0.0, 1.0), here))
}

/// Whether the plane of the image goes through the same point. Horos notes 0, 0 where it knows
/// none, and older versions always.
fn same_place(there: Point, facts: &Facts) -> bool {
    let nothing = there.x == 0.0 && there.y == 0.0;
    let here = place_of(facts).origin;
    let near = |a: f64, b: f64| (a - b).abs() <= 0.01 + 1e-4 * b.abs();
    nothing || facts.source.geometry.is_none() || near(there.x, here.x) && near(there.y, here.y)
}

/// As Horos has it from the same file. Whatever was calibrated by hand here is not known there,
/// and Horos would scale the ROIs.
fn place_of(facts: &Facts) -> horos::Place {
    let spacing = match facts.in_file {
        InFile::True(size) | InFile::AtDetector(size) => Some(size),
        InFile::Ultrasound | InFile::Unknown => None,
    };
    let plane = facts.source.geometry;
    horos::Place::new(spacing, plane.map(|p| (p.origin, [p.row_dir, p.col_dir])))
}

/// ROIs of an image that go into a file.
#[derive(Clone)]
pub struct OfImage {
    pub key: ImageKey,
    pub place: Place,
    pub rois: Vec<Arc<Roi>>,
}

/// What the user wants to save, as it was when that was chosen.
#[derive(Clone)]
pub struct Order {
    /// One image, or all of the series in their order, also those without ROIs.
    pub images: Vec<OfImage>,
    pub whole_series: bool,
    /// Not in the archive of Horos, but as XML.
    pub xml: bool,
}

/// Writes a file that Horos can load. Returns what the user has to know.
pub fn write(order: &Order, path: &Path, images: &films::Source) -> Result<String, String> {
    if order.xml {
        return xml_file::write(&order.images, order.whole_series, path, images);
    }
    let mut lost: Vec<(String, usize)> = Vec::new();
    let mut names = 0;
    let mut saved = 0;
    let mut all = Vec::new();
    for image in &order.images {
        let mut out = Vec::new();
        if !image.rois.is_empty() {
            let facts = Facts::read(image.key, &image.place, images)?;
            let place = place_of(&facts);
            let study = facts.study.as_ref().map(|s| s.study_instance_uid());
            for roi in &image.rois {
                match ArchivedRoi::from_roi(roi, place) {
                    Ok(mut archived) => {
                        archived.study_instance_uid = study.map(str::to_owned);
                        out.push(archived);
                        names += usize::from(loses_name(roi));
                    }
                    Err(why) => add(&mut lost, why.to_string()),
                }
            }
        }
        saved += out.len();
        all.push(out);
    }
    if saved == 0 {
        let why = lost.first().map(|l| l.0.as_str());
        return Err(why.unwrap_or("there are no ROIs").into());
    }
    let bytes = if order.whole_series {
        horos::encode_series(&all)
    } else {
        horos::encode_rois(&all.concat())
    };
    let bytes = bytes.map_err(|e| e.to_string())?;
    write_whole(path, &bytes).map_err(|e| e.kind().to_string())?;
    let rois = |n| count(n, "ROI", "ROIs");
    let mut text = if order.whole_series {
        format!(
            "{} of a series with {} saved for Horos. The file does not name the images: load it \
             in Horos on the same series, in the same order.",
            rois(saved),
            count(all.len(), "image", "images")
        )
    } else {
        format!(
            "{} saved for Horos. The file does not name the image: load it in Horos on the same \
             one.",
            rois(saved)
        )
    };
    if names > 0 {
        text += &format!(
            " The names of {} are not in it: Horos has only their text.",
            count(names, "text ROI", "text ROIs")
        );
    }
    for (why, n) in lost {
        text += &format!(" {} left out: {why}.", rois(n));
    }
    Ok(text)
}

fn loses_name(roi: &Roi) -> bool {
    matches!(&roi.shape, Shape::Text { text, .. } if !roi.name.is_empty() && roi.name != *text)
}
