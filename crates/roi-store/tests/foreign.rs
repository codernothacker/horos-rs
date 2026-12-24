//! A report and a segmentation written by highdicom, see `fixtures/foreign.py`.

mod common;

use dicom_core::{PrimitiveValue, VR};
use dicom_dictionary_std::tags;
use viewer_roi::{Mask, Point, Shape};
use viewer_roi_store::{Fidelity, Origin, Problem, read};

const REPORT: &[u8] = include_bytes!("fixtures/foreign_sr.dcm");
const MASKS: &[u8] = include_bytes!("fixtures/foreign_seg.dcm");

#[test]
fn report() {
    let mut asked = Vec::new();
    let report = read(REPORT.to_vec(), &mut |uid| {
        asked.push(uid.to_owned());
        Some(MASKS.to_vec())
    })
    .unwrap();
    assert_eq!(asked, ["2.25.505"]);
    assert_eq!(report.problems, []);
    assert!(!report.version.written_here);
    let [first, second] = report.images.as_slice() else {
        panic!()
    };
    let uid = |i: &viewer_roi_store::LoadedImage| i.image.sop_instance_uid.clone();
    assert_eq!(
        (uid(first), uid(second)),
        ("2.25.500.1".into(), "2.25.500.2".into())
    );
    let rois = first.rois.iter().chain(&second.rois);
    assert!(rois.clone().all(|r| r.fidelity == Fidelity::PublicOnly));

    let [square, round, leaning, whole] = first.rois.as_slice() else {
        panic!("{}", first.rois.len())
    };
    let p = Point::new;
    let corners = vec![p(0.5, 0.5), p(4.5, 0.5), p(4.5, 4.5), p(0.5, 4.5)];
    assert_eq!(square.roi.shape, Shape::ClosedPolygon(corners));
    assert_eq!(
        (square.roi.name.as_str(), square.uid.as_deref()),
        ("square", Some("2.25.511"))
    );
    let area = &square.measurements[0];
    assert_eq!((area.value, area.unit.value.as_ref()), (Some(12.5), "mm2"));
    let circle = Shape::Oval {
        center: p(7.5, 7.5),
        rx: 3.0,
        ry: 3.0,
    };
    assert_eq!(round.roi.shape, circle);
    // Half axes of 3 and 1 times the root of 2, so the area is 6 pi.
    let Shape::ClosedPolygon(ring) = &leaning.roi.shape else {
        panic!()
    };
    for q in ring {
        let (x, y) = (q.x - 6.5, q.y - 6.5);
        let (u, v) = ((x + y) / 2f64.sqrt(), (x - y) / 2f64.sqrt());
        assert!((u * u / 18.0 + v * v / 2.0 - 1.0).abs() < 1e-6);
    }
    let area = viewer_roi::area(&leaning.roi.shape, viewer_roi::Spacing::PIXELS).unwrap();
    assert!((area - 6.0 * std::f64::consts::PI).abs() < 0.05);

    // The segment as a whole is one ROI on each image; only the
    // first frame, which is of the second image, has the UID.
    let spot = Shape::Brush(Mask::new(2, 3, 3, 3, vec![1; 9]).unwrap());
    assert_eq!((&whole.roi.shape, whole.uid.as_deref()), (&spot, None));
    let [one, rest] = second.rois.as_slice() else {
        panic!()
    };
    let last = Shape::Brush(Mask::new(15, 19, 1, 1, vec![1]).unwrap());
    assert_eq!(
        (&one.roi.shape, one.uid.as_deref()),
        (&last, Some("2.25.510"))
    );
    assert_eq!(
        (&rest.roi.shape, rest.uid.as_deref()),
        (&last, Some("2.25.514"))
    );
}

#[test]
fn segmentation() {
    let report = read(MASKS.to_vec(), &mut |_| None).unwrap();
    assert_eq!(
        (report.origin, report.problems.len()),
        (Origin::Segmentation, 0)
    );
    let names: Vec<_> = report
        .images
        .iter()
        .map(|i| {
            (
                i.image.sop_instance_uid.as_str(),
                i.rois[0].roi.name.as_str(),
            )
        })
        .collect();
    assert_eq!(names, [("2.25.500.2", "spot"), ("2.25.500.1", "spot")]);
}

/// A frame for each of 226 images, as many programs write them, and only `set` of them with
/// anything in it.
fn many_frames(set: Option<usize>) -> Vec<u8> {
    const FRAMES: usize = 226;
    common::edit(MASKS, |obj| {
        let groups = tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        let items = obj.get(groups).unwrap().items().unwrap().to_vec();
        let items = items.into_iter().cycle().take(FRAMES).collect();
        common::put_items(obj, groups, items);
        common::put(obj, tags::NUMBER_OF_FRAMES, VR::IS, FRAMES.to_string());
        let side = |tag| usize::from(obj.get(tag).unwrap().to_int::<u16>().unwrap());
        let pixels = side(tags::ROWS) * side(tags::COLUMNS);
        let mut bytes = vec![0u8; (pixels * FRAMES).div_ceil(16) * 2];
        if let Some(frame) = set {
            bytes[(pixels * frame).div_ceil(8)] = 1;
        }
        common::put(obj, tags::PIXEL_DATA, VR::OB, PrimitiveValue::from(bytes));
    })
}

#[test]
fn an_empty_segmentation_is_said_once() {
    let empty = read(many_frames(None), &mut |_| None).unwrap();
    assert!(empty.images.is_empty());
    assert_eq!(empty.problems, [Problem::EmptySegmentation]);

    // Where there is nothing there is no ROI, and nothing to say.
    let one = read(many_frames(Some(100)), &mut |_| None).unwrap();
    let rois: Vec<_> = one.images.iter().flat_map(|i| &i.rois).collect();
    assert_eq!((rois.len(), one.problems.len()), (1, 0));
    let Shape::Brush(mask) = &rois[0].roi.shape else {
        panic!()
    };
    assert_eq!(mask.count(), 1);

    // Nor does a report of another program get ROIs from it.
    let report = read(REPORT.to_vec(), &mut |_| Some(many_frames(None))).unwrap();
    let rois = report.images.iter().flat_map(|i| &i.rois);
    let brushes = rois.filter(|r| matches!(r.roi.shape, Shape::Brush(_)));
    assert_eq!(brushes.count(), 0);
    let said = |p: &&Problem| **p == Problem::EmptySegmentation;
    assert_eq!(report.problems.iter().filter(said).count(), 1);
}
