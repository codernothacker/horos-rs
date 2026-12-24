//! Draws on every readable image of the test corpus, and reads its segmentations.
//!
//! Set `VIEWER_CORPUS` to the folder that holds `manifest.json`. Without it the test says so
//! and does nothing.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use viewer_dicom_core::DicomFile;
use viewer_roi::Shape;
use viewer_roi_store::{
    Header, ImageRois, Origin, RoiEntry, RoiSet, SaveError, SourceImage, is_roi_file, read,
};

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn every_image() {
    let Some(root) = std::env::var_os("VIEWER_CORPUS") else {
        eprintln!("SKIPPED: VIEWER_CORPUS is not set");
        return;
    };
    let mut paths = Vec::new();
    files(&Path::new(&root).join("data"), &mut paths);
    paths.sort();
    let mut random = Random(0xC0);
    let (mut drawn, mut refused, mut no_image, mut masks) = (0, 0, 0, 0);
    for path in &paths {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let Ok(file) = DicomFile::from_bytes(bytes.clone()) else {
            continue;
        };
        let class = file.metadata().sop_class_uid.clone();
        if class.is_some_and(|c| is_roi_file(&c)) {
            let name = path.file_name().unwrap().to_string_lossy();
            match read(bytes, &mut |_| None) {
                Ok(r) => {
                    let of = r.images.iter().flat_map(|i| &i.rois);
                    let all = of.clone().count();
                    let pixels: u64 = of
                        .map(|r| match &r.roi.shape {
                            Shape::Brush(m) => m.count() as u64,
                            _ => 0,
                        })
                        .sum();
                    assert_eq!(r.origin, Origin::Segmentation);
                    eprintln!("{name}: {all} ROIs, {pixels} pixels, {:?}", r.problems);
                }
                Err(e) => eprintln!("{name}: {e}"),
            }
            masks += 1;
            continue;
        }
        let last = file.frame_count().saturating_sub(1);
        let (Some(header), Ok(image)) = (Header::of_file(&file), SourceImage::of_file(&file, last))
        else {
            no_image += 1;
            continue;
        };
        let size = |n: u32| u16::try_from(n.min(4000)).unwrap();
        let size = (size(image.columns), size(image.rows));
        if size.0 < 25 || size.1 < 25 {
            no_image += 1;
            continue;
        }
        let rois = (0..24).map(|i| RoiEntry::from(random.roi(i, size, 2.0)));
        let rois = rois.collect();
        let set = RoiSet {
            header,
            images: vec![ImageRois { image, rois }],
        };
        let saved = match viewer_roi_store::save(&set, &[], &software(), now(0)) {
            Ok(saved) => saved,
            Err(e) => {
                assert!(
                    matches!(e, SaveError::ImageIncomplete { .. }),
                    "{path:?}: {e}"
                );
                refused += 1;
                continue;
            }
        };
        let report = load(&saved);
        assert!(
            report.problems.is_empty(),
            "{path:?}: {:?}",
            report.problems
        );
        assert_eq!(
            report.images[0].image, set.images[0].image.image,
            "{path:?}"
        );
        let pairs = set.images[0].rois.iter().zip(&report.images[0].rois);
        assert!(pairs.clone().all(|(a, b)| a.roi == b.roi), "{path:?}");
        assert_eq!(pairs.count(), 24);
        drawn += 1;
    }
    eprintln!("{drawn} images drawn on, {refused} without the UIDs a report needs");
    eprintln!("{no_image} not an image, or too small; {masks} segmentations or reports");
    assert!(drawn > 50);
}
