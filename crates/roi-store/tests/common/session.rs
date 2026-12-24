//! ROIs that Horos 4.0.1 wrote and measured, on this computer only. Nothing of it is in the
//! repository. Set `VIEWER_HOROS_SESSION` to its folder and `VIEWER_CORPUS` to that of the
//! images.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;
use viewer_dicom_core::DicomFile;
use viewer_roi::Spacing;
use viewer_roi::horos::ArchivedRoi;
use viewer_types::{Frame, Pixels};

use crate::horos_rule;

/// Name of the notes, and the image or series.
pub const TASKS: [(&str, &str); 3] = [
    ("ct", "pydicom/CT_small.dcm"),
    ("color", "synth/color/rgb_planar1.dcm"),
    ("oblique", "synth/geometry/mr_double_oblique_24"),
];

pub struct Session {
    pub folder: PathBuf,
    pub corpus: PathBuf,
}

/// An ROI as the notes of the session have it.
pub struct Noted {
    pub id: String,
    pub uid: String,
    pub json: Value,
}

impl Session {
    pub fn from_env() -> Option<Self> {
        let folder = |name| std::env::var_os(name).map(PathBuf::from);
        Some(Session {
            folder: folder("VIEWER_HOROS_SESSION")?,
            corpus: folder("VIEWER_CORPUS")?.join("data"),
        })
    }

    pub fn notes(&self, task: &str) -> Vec<Noted> {
        let path = self.folder.join(format!("notes/A_{task}.json"));
        let notes: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let rois = notes["rois"].as_array().unwrap().iter();
        rois.map(|r| Noted {
            id: r["id"].as_str().unwrap().to_owned(),
            uid: r["sop_instance_uid"].as_str().unwrap().to_owned(),
            json: r.clone(),
        })
        .collect()
    }

    pub fn file(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.folder.join("roi").join(name)).unwrap()
    }

    /// The images of a task by SOP Instance UID.
    pub fn images(&self, path: &str) -> HashMap<String, DicomFile> {
        let path = self.corpus.join(path);
        let paths = match path.is_dir() {
            true => path
                .read_dir()
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect(),
            false => vec![path],
        };
        let open = |p: &PathBuf| {
            let file = DicomFile::open(p).ok()?;
            Some((file.metadata().sop_instance_uid.clone()?, file))
        };
        paths.iter().filter_map(open).collect()
    }
}

pub fn numbers(v: &Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

pub fn pairs(v: &Value) -> Vec<[f64; 2]> {
    let all = v.as_array().unwrap().iter();
    all.map(|p| numbers(p).try_into().unwrap()).collect()
}

/// What Horos fills: the outline as it had it.
pub fn outline(json: &Value, roi: &ArchivedRoi) -> Option<Vec<[f64; 2]>> {
    let [x, y, w, h] = roi.rect;
    Some(match json["type"].as_str()? {
        "rect" => vec![[x, y], [x, y + h], [x + w, y + h], [x + w, y]],
        "oval" => horos_rule::oval([x, y], [w, h]),
        "closed_polygon" | "open_polygon" | "pencil" => pairs(&json["smoothed_outline_pixel"]),
        _ => return None,
    })
}

/// Count, mean, deviation, minimum and maximum by the pixel rule of Horos.
pub fn horos_statistics(outline: &[[f64; 2]], frame: &Frame) -> (usize, f32, f32, f32, f32) {
    let outline = clip(outline, frame.width, frame.height);
    let runs = horos_rule::runs(&outline, frame.width, frame.height).unwrap();
    horos_rule::statistics(&runs, &values(frame), frame.width)
}

/// What `CLIP_Polygon` (`DCMPix.m`) leaves of an outline that is partly outside. It cuts at
/// the last pixel, not at the border of the image, and every new corner loses its fraction,
/// so that the slope of an edge changes a little.
fn clip(outline: &[[f64; 2]], width: u32, height: u32) -> Vec<[f64; 2]> {
    let mut points: Vec<[f64; 2]> = outline.iter().map(|p| p.map(f64::trunc)).collect();
    let (right, bottom) = (f64::from(width - 1), f64::from(height - 1));
    if points
        .iter()
        .all(|p| (0.0..=right).contains(&p[0]) && (0.0..=bottom).contains(&p[1]))
    {
        return points;
    }
    for (axis, limit, sign) in [
        (0, 0.0, 1.0),
        (0, right, -1.0),
        (1, 0.0, 1.0),
        (1, bottom, -1.0),
    ] {
        let inside = |p: [f64; 2]| (p[axis] - limit) * sign >= 0.0;
        let mut out = Vec::new();
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            if inside(a) != inside(b) {
                let part = (limit - a[axis]) / (b[axis] - a[axis]);
                let mut cut = [0, 1].map(|k| (a[k] + part * (b[k] - a[k])).trunc());
                cut[axis] = limit;
                out.push(cut);
            }
            if inside(b) {
                out.push(b);
            }
        }
        points = out;
    }
    points
}

/// The mean of the colours, as Horos uses for all but brush ROIs.
pub fn values(frame: &Frame) -> Vec<f32> {
    match &frame.pixels {
        Pixels::Gray(p) => p.to_vec(),
        Pixels::Rgba8(p) => {
            let p = p.as_chunks::<4>().0.iter();
            p.map(|p| p[..3].iter().map(|&v| f32::from(v)).sum::<f32>() / 3.0)
                .collect()
        }
    }
}

/// Spacing, and its unit in the terms of Horos: areas in cm2 and lengths in cm, or pixels.
pub fn spacing(file: &DicomFile, frame: &Frame) -> (Spacing, f64) {
    let header = file.frame_info(0).unwrap().spacing;
    let spacing = header.and_then(|s| Spacing::of_header(&s));
    let spacing = spacing.unwrap_or_else(|| Spacing::of_frame(frame));
    let mm = spacing.unit() == viewer_roi::LengthUnit::Millimetre;
    (spacing, if mm { 0.1 } else { 1.0 })
}
