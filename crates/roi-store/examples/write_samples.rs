//! Writes made-up images and ROIs as DICOM files, with what a second program should find
//! in them. `tests/second_reader.py` compares the two.
//!
//! cargo run -p viewer-roi-store --example write_samples -- FOLDER
//!
//! `FOLDER/copy` gets de-identified copies of the images, with their ROIs.

#[path = "../tests/common/mod.rs"]
mod common;

use std::collections::HashMap;
use std::path::Path;

use common::*;
use serde_json::json;
use viewer_deid::{Profile, Session};
use viewer_roi::{Channel, Mask, Point, Roi, Shape};
use viewer_roi_store::{CsvOptions, RoiCopies, RoiEntry, RoiSet, StoredObject, csv};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args().nth(1).ok_or("name a folder")?;
    let folder = Path::new(&folder);
    std::fs::create_dir_all(folder)?;
    let us = Picture {
        class: US_MULTI,
        uid: "2.25.88.1",
        columns: 60,
        rows: 45,
        frames: 4,
    };
    let film = Picture {
        class: DX,
        uid: "2.25.99.1",
        columns: 64,
        rows: 50,
        frames: 1,
    };
    let slice = |uid| Picture {
        class: CT,
        uid,
        columns: 40,
        rows: 30,
        frames: 1,
    };
    let pictures = [slice("2.25.77.3"), slice("2.25.77.5"), us, film];
    let mut random = Random(0xD1C0);
    let mut images = Vec::new();
    let files: Vec<_> = pictures.iter().map(Picture::file).collect();
    for (i, (picture, file)) in pictures.iter().zip(&files).enumerate() {
        std::fs::write(folder.join(format!("image{i}.dcm")), picture.bytes())?;
        for frame in [0, 2] {
            if frame >= file.frame_count() {
                continue;
            }
            let pixels = file.decode_frame(frame)?;
            let size = (picture.columns, picture.rows);
            let mut rois: Vec<RoiEntry> = (0..24)
                .map(|kind| {
                    let mut entry = RoiEntry::from(random.roi(kind, size, 0.0));
                    entry.stats = entry.roi.statistics(&pixels, Channel::Value).ok();
                    entry
                })
                .collect();
            rois.push(Roi::new(corner(size)).into());
            images.push((file, frame, rois));
        }
    }
    let set = set(images);
    let saved = save(&set);
    // A second version, as after a change.
    let first = load(&saved).version;
    let second = viewer_roi_store::save(&set, &[first], &software(), now(30))?;
    for (name, saved) in [("v1", &saved), ("v2", &second)] {
        std::fs::write(folder.join(format!("{name}_sr.dcm")), &saved.report.bytes)?;
        for (i, file) in saved.segmentations.iter().enumerate() {
            std::fs::write(folder.join(format!("{name}_seg{i}.dcm")), &file.bytes)?;
        }
    }
    let expected = serde_json::to_vec_pretty(&expected(&set))?;
    std::fs::write(folder.join("expected.json"), expected)?;
    let table = csv(&set, CsvOptions { patient: true });
    std::fs::write(folder.join("rois.csv"), table)?;

    let stored = |path: std::path::PathBuf, class: &str, uid: &str| StoredObject {
        path,
        sop_class_uid: class.into(),
        sop_instance_uid: uid.into(),
    };
    let mut objects = vec![stored(
        folder.join("v2_sr.dcm"),
        &second.report.sop_class_uid,
        &second.report.sop_instance_uid,
    )];
    for (i, file) in second.segmentations.iter().enumerate() {
        let path = folder.join(format!("v2_seg{i}.dcm"));
        objects.push(stored(path, &file.sop_class_uid, &file.sop_instance_uid));
    }
    copy(folder, &pictures, &objects, set)
}

/// As an export does it.
fn copy(
    folder: &Path,
    pictures: &[Picture],
    objects: &[StoredObject],
    mut set: RoiSet,
) -> Result<(), Box<dyn std::error::Error>> {
    let to = folder.join("copy");
    std::fs::create_dir_all(&to)?;
    let mut session = Session::new(Profile::default());
    let mut sources = HashMap::new();
    for (i, picture) in pictures.iter().enumerate() {
        let source = folder.join(format!("image{i}.dcm"));
        let (copy, _) = session.deidentify_bytes(&std::fs::read(&source)?)?;
        std::fs::write(to.join(format!("image{i}.dcm")), copy)?;
        sources.insert(picture.uid.to_owned(), source);
    }
    let rois = RoiCopies::find(objects.iter().cloned());
    let (files, _) = rois.make(&mut session, &sources, &std::collections::HashSet::new());
    let (masks, reports): (Vec<_>, Vec<_>) =
        (files.iter()).partition(|f| f.sop_class_uid != objects[0].sop_class_uid);
    std::fs::write(to.join("copy_sr.dcm"), &reports[0].bytes)?;
    for (i, file) in masks.iter().enumerate() {
        std::fs::write(to.join(format!("copy_seg{i}.dcm")), &file.bytes)?;
    }
    // The same outlines on the copied images, without any text.
    for image in &mut set.images {
        let uid = &mut image.image.image.sop_instance_uid;
        *uid = session.uid(uid)?;
        image
            .rois
            .retain(|r| !matches!(r.roi.shape, Shape::Text { .. }));
        for entry in &mut image.rois {
            entry.roi.name.clear();
            entry.roi.comments.clear();
        }
    }
    let expected = serde_json::to_vec_pretty(&expected(&set))?;
    std::fs::write(to.join("expected.json"), expected)?;
    Ok(())
}

/// The first and last pixel, to see that nothing is turned or shifted.
fn corner((columns, rows): (u16, u16)) -> Shape {
    let (width, height) = (u32::from(columns), u32::from(rows));
    let mut data = vec![0; (width * height) as usize];
    data[0] = 1;
    data[1] = 1;
    data[(width * height) as usize - 1] = 1;
    Shape::Brush(Mask::new(0, 0, width, height, data).unwrap())
}

/// In the pixel coordinates of this program: the check adds the half pixel itself.
fn expected(set: &RoiSet) -> serde_json::Value {
    let mut out = Vec::new();
    for image in &set.images {
        for entry in &image.rois {
            let roi = &entry.roi;
            let pairs = |p: &[Point]| p.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>();
            let source = &image.image;
            let mut pixels = Vec::new();
            let outline = roi.outline();
            let (kind, points) = match outline.as_ref() {
                Shape::Length { .. } => ("length", outline.handles()),
                Shape::Angle { .. } => ("angle", outline.handles()),
                Shape::Cobb { .. } => ("cobb", outline.handles()),
                Shape::Axis(_) => ("axis", outline.handles()),
                Shape::Perpendicular { .. } => ("perpendicular", outline.handles()),
                Shape::Rect { .. } => ("closed", outline.handles()),
                Shape::Oval { center, rx, ry } => ("oval", vec![*center, Point::new(*rx, *ry)]),
                Shape::ClosedPolygon(p) | Shape::Pencil(p) => ("closed", p.clone()),
                Shape::OpenPolygon(p) => ("open", p.clone()),
                Shape::Point(p) => ("point", vec![*p]),
                Shape::Text { at, .. } => ("text", vec![*at]),
                Shape::Arrow { head, tail } => ("arrow", vec![*head, *tail]),
                Shape::Layer(layer) => ("closed", layer.corners.to_vec()),
                Shape::Brush(m) => {
                    for r in 0..i64::from(source.rows) {
                        let columns = 0..i64::from(source.columns);
                        pixels.extend(columns.filter(|&c| m.contains(c, r)).map(|c| [c, r]));
                    }
                    ("brush", Vec::new())
                }
            };
            out.push(json!({
                "image": source.image.sop_instance_uid,
                "frame": source.multi_frame.then_some(source.image.frame + 1),
                "kind": kind,
                "points": pairs(&points),
                "pixels": pixels,
                "name": roi.name,
                "comments": roi.comments,
            }));
        }
    }
    json!(out)
}
