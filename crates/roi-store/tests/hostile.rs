mod common;

use common::*;
use dicom_core::{PrimitiveValue, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_store::{Problem, ReadError, RoiEntry, Saved, read};

fn sample() -> Saved {
    let mut random = Random(21);
    let file = ct(1, 40, 30);
    let rois = (0..14).map(|i| RoiEntry::from(random.roi(i, (40, 30), 1.0)));
    save(&set(vec![(&file, 0, rois.collect())]))
}

#[test]
fn damage_gives_no_panic() {
    let saved = sample();
    let report = &saved.report.bytes;
    let mask = &saved.segmentations[0].bytes;
    for n in (0..report.len()).step_by(37) {
        let _ = read(report[..n].to_vec(), &mut |_| Some(mask.clone()));
    }
    for n in (0..mask.len()).step_by(7) {
        let cut = mask[..n].to_vec();
        let _ = read(cut.clone(), &mut |_| None);
        load_or_not(report, cut);
    }
    let mut random = Random(77);
    let mut damage = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        for _ in 0..1 + random.below(3) {
            let at = random.below(bytes.len());
            bytes[at] = random.pick(&[0, 1, 0x7F, 0x80, 0xFF, b'9', b'\\', random.0 as u8]);
        }
        bytes
    };
    for _ in 0..3000 {
        load_or_not(&damage(report), mask.clone());
        let bad = damage(mask);
        load_or_not(report, bad.clone());
        let _ = read(bad, &mut |_| None);
    }
}

fn load_or_not(report: &[u8], mask: Vec<u8>) {
    let _ = read(report.to_vec(), &mut |_| Some(mask.clone()));
}

/// A small file that names one mask again and again must not fill the memory.
#[test]
fn the_same_mask_many_times() {
    let file = ct(1, 4096, 4096);
    let mask = Mask::new(0, 0, 1, 1, vec![1]).unwrap();
    let one = RoiEntry::from(Roi::new(Shape::Brush(mask)));
    let saved = save(&set(vec![(&file, 0, vec![one])]));
    let many = edit(&saved.report.bytes, |obj| {
        each_item(obj, &mut |item| {
            let children = item.get(tags::CONTENT_SEQUENCE).and_then(|e| e.items());
            let is_group =
                children.is_some_and(|c| c.iter().any(|c| text_of(c, tags::VALUE_TYPE) == "IMAGE"));
            if is_group {
                let children = vec![children.unwrap().to_vec(); 200].concat();
                put_items(item, tags::CONTENT_SEQUENCE, children);
            }
        });
        obj.retain(|e| e.header().tag.0 % 2 == 0);
    });
    let report = load_with(many, &saved);
    // 2^28 pixels of 2^24 each.
    assert_eq!(report.images[0].rois.len(), 16);
    assert_eq!(report.problems, [Problem::TooLarge]);
}

#[test]
fn frames_that_are_not_there() {
    let saved = sample();
    let mask = &saved.segmentations[0].bytes;
    for frames in ["4294967295", "2147483647", "0", "-1", "x"] {
        let lie = edit_pixels(mask, |obj| put(obj, tags::NUMBER_OF_FRAMES, VR::IS, frames));
        let _ = read(lie, &mut |_| None);
    }
}

/// `edit` drops the pixel data, so put some back.
fn edit_pixels(bytes: &[u8], change: impl FnOnce(&mut InMemDicomObject)) -> Vec<u8> {
    edit(bytes, |obj| {
        change(obj);
        let pixels = PrimitiveValue::U8(vec![0xFF; 1000].into());
        put(obj, tags::PIXEL_DATA, VR::OB, pixels);
    })
}

#[test]
fn coordinates_that_make_no_sense() {
    let file = ct(1, 40, 30);
    let line = Shape::Length {
        a: Point::new(1.0, 1.0),
        b: Point::new(5.0, 5.0),
    };
    let saved = save(&set(vec![(&file, 0, vec![Roi::new(line).into()])]));
    let with = |kind: &str, data: Vec<f32>| {
        let bytes = edit(&saved.report.bytes, |obj| {
            each_item(obj, &mut |item| {
                if text_of(item, tags::VALUE_TYPE) == "SCOORD" {
                    let data = PrimitiveValue::F32(data.clone().into());
                    put(item, tags::GRAPHIC_DATA, VR::FL, data);
                    put(item, tags::GRAPHIC_TYPE, VR::CS, kind);
                }
            });
        });
        load_with(bytes, &saved)
    };
    for (kind, data) in [
        ("POLYLINE", vec![1.0, 2.0, 3.0]),
        ("POLYLINE", vec![1.0, 2.0]),
        ("POLYLINE", vec![]),
        ("POLYLINE", vec![1.0, f32::NAN, 2.0, 2.0]),
        ("ELLIPSE", vec![1.0, 2.0, 3.0, 4.0]),
        ("CIRCLE", vec![f32::INFINITY, 2.0, 3.0, 4.0]),
        ("SPLINE", vec![1.0, 2.0, 3.0, 4.0]),
    ] {
        let report = with(kind, data);
        assert_eq!(
            report.problems,
            [Problem::Unsupported { group: 0 }],
            "{kind}"
        );
        assert!(report.images.is_empty());
    }
    // Large but valid. A leaning ellipse becomes a polygon with a limited number of points.
    let far = f32::MAX;
    for data in [
        vec![-far, -far, far, far, far, -far, -far, far],
        vec![0.0; 8],
    ] {
        let report = with("ELLIPSE", data);
        assert_eq!(report.images[0].rois.len(), 1);
    }
}

#[test]
fn other_objects() {
    let picture = Picture {
        class: CT,
        uid: "2.25.77.1",
        columns: 8,
        rows: 8,
        frames: 1,
    };
    let error = read(picture.bytes(), &mut |_| None).unwrap_err();
    assert!(matches!(error, ReadError::OtherObject));
    let error = read(b"hello".to_vec(), &mut |_| None).unwrap_err();
    assert!(matches!(error, ReadError::Dicom(_)));
}
