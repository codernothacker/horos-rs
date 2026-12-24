//! A report and a segmentation written by highdicom, see `fixtures/foreign.py`.

use viewer_roi::{Mask, Point, Shape};
use viewer_roi_store::{Fidelity, Origin, read};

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
