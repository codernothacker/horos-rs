//! Files that Horos wrote for single ROIs. A `.roi` file does not say which image it belongs
//! to, so the user shows the image first. A `.rois_series` file has the ROIs of many images
//! and does not name them either, so it is not opened at all.

use super::images::Facts;
use super::store::count;
use std::io::Read;
use std::path::{Path, PathBuf};
use viewer_roi::horos::{ConvertError, Kind, decode_rois};
use viewer_roi::{LengthUnit, Point, Roi, Shape, Spacing, length};

/// Far more than Horos ever writes.
const LARGEST: u64 = 256 << 20;

pub const SERIES_REFUSED: &str = "A .rois_series file does not say which images its ROIs belong \
     to, so it is not opened: ROIs could end up on wrong images. Save the ROIs one by one as \
     .roi files in Horos, or import the ROI files (SR) from the Horos database.";

pub const NO_IMAGE: &str = "A .roi file does not say which image it belongs to. Show the image \
     first, then open the file there.";

/// ROIs of files, and what the user has to know about them.
#[derive(Debug, Default)]
pub struct Opened {
    pub rois: Vec<Roi>,
    pub notes: Vec<String>,
}

fn has_ending(path: &Path, ending: &str) -> bool {
    let own = path.extension().and_then(|e| e.to_str());
    own.is_some_and(|e| e.eq_ignore_ascii_case(ending))
}

pub fn is_series_file(path: &Path) -> bool {
    has_ending(path, "rois_series")
}

/// Whether [`open`] is for this file.
pub fn is_horos_file(path: &Path) -> bool {
    has_ending(path, "roi") || is_series_file(path)
}

/// What to say when files are dropped where no image is.
pub fn refused_without_image(paths: &[PathBuf]) -> &'static str {
    if paths.iter().all(|p| is_series_file(p)) {
        SERIES_REFUSED
    } else {
        NO_IMAGE
    }
}

/// Reads files for the image that is described by `facts`.
pub fn open(paths: &[PathBuf], facts: &Facts) -> Opened {
    let mut out = Opened::default();
    let (series, files): (Vec<_>, Vec<_>) = paths.iter().partition(|p| is_series_file(p));
    if !series.is_empty() {
        out.notes.push(SERIES_REFUSED.into());
    }
    let mut other_kinds: Vec<(String, usize)> = Vec::new();
    let mut other_study = 0;
    let mut other_size = 0;
    let mut outside = 0;
    let mut on_series = 0;
    let mut unknown_curve = 0;
    for path in files {
        // The name of the file may name a patient, but only the user sees it here.
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let decoded = match read(path) {
            Ok(bytes) => decode_rois(&bytes).map_err(|e| e.to_string()),
            Err(why) => Err(why),
        };
        let archived = match decoded {
            Ok(archived) => archived,
            Err(why) => {
                out.notes
                    .push(format!("{name} is not a readable ROI file: {why}."));
                continue;
            }
        };
        if archived.is_empty() {
            out.notes.push(format!("{name} has no ROIs."));
        }
        for archived in archived {
            let archived = match archived {
                Ok(archived) => archived,
                Err(why) => {
                    out.notes
                        .push(format!("An ROI in {name} cannot be read: {why}."));
                    continue;
                }
            };
            let roi = match archived.to_roi() {
                Ok(roi) => roi,
                Err(ConvertError::UnsupportedKind(kind)) => {
                    add(&mut other_kinds, kind_name(kind));
                    continue;
                }
                Err(why) => {
                    out.notes
                        .push(format!("An ROI in {name} was left out: {why}."));
                    continue;
                }
            };
            if !is_on_image(&roi, facts) {
                outside += 1;
                continue;
            }
            let study = facts.study.as_ref().map(|s| s.study_instance_uid());
            let its = archived.study_instance_uid.as_deref();
            let its = its.map(str::trim).filter(|s| !s.is_empty());
            other_study += usize::from(its.is_some() && study.is_some() && its != study);
            other_size += usize::from(!same_size(archived.pixel_spacing, facts.source.spacing));
            on_series += usize::from(archived.aliased);
            unknown_curve += usize::from(roi.smoothing_unknown());
            out.rois.push(roi);
        }
    }
    let rois = |n| count(n, "ROI", "ROIs");
    if !out.rois.is_empty() {
        out.notes.push(format!(
            "{} from Horos {} placed on the image that was shown. The files do not say which \
             image they belong to, so make sure that it is the right one.",
            rois(out.rois.len()),
            if out.rois.len() == 1 { "was" } else { "were" }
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

fn read(path: &Path) -> Result<Vec<u8>, String> {
    let failed = |e: std::io::Error| format!("it cannot be read, {}", e.kind());
    let file = std::fs::File::open(path).map_err(failed)?;
    let mut bytes = Vec::new();
    // The size of a file can change while it is read.
    let read = file.take(LARGEST + 1).read_to_end(&mut bytes);
    if read.map_err(failed)? as u64 > LARGEST {
        return Err("it is too large".into());
    }
    Ok(bytes)
}

fn is_on_image(roi: &Roi, facts: &Facts) -> bool {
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
        shape => shape.handles(),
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
