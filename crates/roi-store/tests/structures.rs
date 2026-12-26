//! Contours of RT Structure Sets. The file is made by pydicom, and numpy says where its
//! contours are and how large: see `fixtures/structures.py`.

mod common;

use common::{CT, Picture, encode, put, put_items};
use dicom_core::VR;
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use serde_json::Value;
use viewer_roi::{Mask, Point, Shape, Spacing};
use viewer_roi_store::SourceImage;
use viewer_roi_store::rtstruct::{
    Contours, LeftOut, Patient, Placed, STRUCTURE_SET, Slice, StructureSet, place, read_structures,
    tolerance,
};

const FILE: &[u8] = include_bytes!("fixtures/structures.dcm");
const EXPECTED: &str = include_str!("fixtures/structures.json");

fn slice(z: u32) -> Slice {
    let picture = Picture {
        class: CT,
        uid: &format!("2.25.77.{z}"),
        columns: 64,
        rows: 80,
        frames: 1,
    };
    let file = picture.file();
    Slice::of(
        &SourceImage::of_file(&file, 0).unwrap(),
        Patient::of_file(&file),
    )
}

fn slices() -> Vec<Slice> {
    [10, 13, 16].map(slice).to_vec()
}

fn set() -> StructureSet {
    read_structures(FILE.to_vec()).unwrap()
}

fn left_out(placed: &Placed) -> Vec<(LeftOut, usize)> {
    placed.left_out.iter().map(|(w, n)| (*w, *n)).collect()
}

fn of<'a>(placed: &'a Placed, set: &StructureSet, name: &str, slice: usize) -> &'a Contours {
    let mut on = placed.on.iter();
    let on = on.find(|o| o.slice == slice && set.structures[o.structure].name == name);
    &on.unwrap().contours
}

#[test]
fn contours_are_where_numpy_says() {
    let set = set();
    assert_eq!(set.label, "Made up");
    let known: Vec<_> = set
        .structures
        .iter()
        .map(|s| (&s.name[..], s.color))
        .collect();
    let colors = [
        ("Body", Some([255, 128, 0])),
        ("Vessel", Some([255, 0, 0])),
        ("Marker", Some([0, 255, 255])),
        ("Line", Some([0, 0, 255])),
    ];
    assert_eq!(known, colors);

    let placed = place(&set, &slices());
    let expected: Value = serde_json::from_str(EXPECTED).unwrap();
    let mut found = 0;
    for contour in expected["contours"].as_array().unwrap() {
        let z = contour["z"].as_u64().unwrap();
        let name = contour["structure"].as_str().unwrap();
        let on = of(&placed, &set, name, (z as usize - 10) / 3);
        let points: Vec<[f64; 2]> = serde_json::from_value(contour["points"].clone()).unwrap();
        let same = |ours: &[Point]| {
            ours.len() == points.len()
                && (ours.iter().zip(&points))
                    .all(|(a, b)| (a.x - b[0]).abs() < 1e-9 && (a.y - b[1]).abs() < 1e-9)
        };
        assert!(match contour["kind"].as_str().unwrap() {
            "POINT" => same(&on.points),
            "OPEN_PLANAR" => on.open.iter().any(|c| same(c)),
            _ => on.closed.iter().any(|c| same(c)),
        });
        found += 1;
    }
    assert_eq!((found, placed.placed), (9, 9));
    assert_eq!(placed.on.len(), 6);
    assert_eq!(
        left_out(&placed),
        [
            (LeftOut::NoImage, 1),
            (LeftOut::OffPlane, 1),
            (LeftOut::Unsupported, 1)
        ]
    );

    let spacing = Spacing::millimetres(0.75, 0.5).unwrap();
    for (what, area) in expected["areas"].as_object().unwrap() {
        let (name, z) = what.split_once(' ').unwrap();
        let on = of(&placed, &set, name, (z.parse::<usize>().unwrap() - 10) / 3);
        let (ours, area) = (on.area(spacing).unwrap(), area.as_f64().unwrap());
        assert!((ours - area).abs() < 1e-3, "{what}: {ours} {area}");
        // Pixels are squares of 0.375 square mm, so this is only near.
        let pixels = on.mask(64, 80).unwrap().count() as f64 * 0.375;
        assert!(
            (pixels - area).abs() < 2.0 + 0.03 * area,
            "{what}: {pixels} {area}"
        );
        // As polygons that need no holes they have the same area and the same pixels.
        let outlines = on.outlines();
        assert_eq!(
            outlines.len(),
            on.holes().iter().filter(|hole| !**hole).count()
        );
        let shapes = outlines.into_iter().map(Shape::ClosedPolygon);
        let (mut sum, mut count) = (0.0, 0);
        for shape in shapes {
            sum += viewer_roi::area(&shape, spacing).unwrap();
            count += Mask::from_shape(&shape, 64, 80).map_or(0, |m| m.count());
        }
        assert!((sum - ours).abs() < 1e-9, "{what}: {sum} {ours}");
        assert_eq!(count, on.mask(64, 80).unwrap().count(), "{what}");
    }
    assert_eq!(
        of(&placed, &set, "Body", 0).holes(),
        [false, true, false, false]
    );
}

#[test]
fn images_of_others_get_nothing() {
    let set = set();
    let all: usize = set.structures.iter().map(|s| s.contours()).sum();
    assert_eq!(all, 11);

    // Another ID: not even with the UIDs that the file names.
    let mut slices = slices();
    let other = {
        let mut o = InMemDicomObject::new_empty();
        put(&mut o, tags::PATIENT_ID, VR::LO, "another");
        put(&mut o, tags::SOP_CLASS_UID, VR::UI, CT);
        let file = viewer_dicom_core::DicomFile::from_bytes(encode(o, CT, "2.25.5"));
        Patient::of_file(&file.unwrap())
    };
    for slice in &mut slices {
        slice.patient = other.clone();
    }
    let placed = place(&set, &slices);
    assert!(placed.on.is_empty());
    let expected = [(LeftOut::OtherPatient, 11), (LeftOut::Unsupported, 1)];
    assert_eq!(left_out(&placed), expected);

    // Only one image is of the other patient, as in studies that were merged.
    let mut slices = self::slices();
    slices[1].patient = other;
    let placed = place(&set, &slices);
    assert!(placed.on.iter().all(|o| o.slice != 1));
    assert_eq!(placed.left_out[&LeftOut::OtherPatient], 1);

    let mut slices = self::slices();
    for slice in &mut slices {
        slice.frame_of_reference_uid = Some("2.25.6".into());
    }
    let placed = place(&set, &slices);
    assert!(placed.on.is_empty());
    assert_eq!(placed.left_out[&LeftOut::OtherFrameOfReference], 11);
}

#[test]
fn by_position_when_the_images_have_other_uids() {
    let set = set();
    let mut slices = slices();
    for slice in &mut slices {
        slice.sop_instance_uid += ".1";
    }
    // Thinner ones of another series, which fit fewer contours, and come first.
    let mut thin = slices[0].clone();
    thin.series_instance_uid = "2.25.8".into();
    slices.insert(0, thin);
    let placed = place(&set, &slices);
    assert_eq!((placed.placed, placed.on_another), (9, 8));
    assert!(placed.on.iter().all(|o| o.slice != 0));

    // Two of them at one place, and nothing says which.
    slices.push(slices[2].clone());
    let placed = place(&set, &slices);
    assert_eq!(placed.left_out[&LeftOut::SeveralImages], 2);
    assert!(placed.on.iter().all(|o| o.slice != 2 && o.slice != 4));
}

#[test]
fn tolerances() {
    for (thickness, most) in [
        (None, 0.1),
        (Some(1.0), 0.4),
        (Some(2.5), 1.0),
        (Some(10.0), 1.0),
        (Some(0.0), 0.1),
        (Some(f64::NAN), 0.1),
    ] {
        assert_eq!(tolerance(thickness), most);
    }
}

fn ring(points: &[[f64; 2]]) -> Vec<Point> {
    points.iter().map(|p| Point::new(p[0], p[1])).collect()
}

#[test]
fn outlines_that_touch_and_cross() {
    let square = |x: f64, y: f64, s: f64| ring(&[[x, y], [x + s, y], [x + s, y + s], [x, y + s]]);
    let area = |closed: Vec<Vec<Point>>| {
        let contours = Contours {
            closed,
            ..Contours::default()
        };
        contours.area(Spacing::PIXELS)
    };
    assert_eq!(area(vec![]), None);
    assert_eq!(area(vec![square(0.0, 0.0, 4.0)]), Some(16.0));
    // Side by side with a common edge, and with a common corner.
    let first = square(0.0, 0.0, 4.0);
    assert_eq!(area(vec![first.clone(), square(4.0, 0.0, 2.0)]), Some(20.0));
    assert_eq!(area(vec![square(4.0, 4.0, 2.0), first.clone()]), Some(20.0));
    // A hole in a corner, and one whose corners are all on the outline.
    assert_eq!(area(vec![first.clone(), square(0.0, 0.0, 1.0)]), Some(15.0));
    let diamond = ring(&[[2.0, 0.0], [4.0, 2.0], [2.0, 4.0], [0.0, 2.0]]);
    assert_eq!(area(vec![diamond, first.clone()]), Some(8.0));
    // A keyhole: in along a line, around the hole the other way, and out again.
    let keyhole = ring(&[
        [0.0, 0.0],
        [4.0, 0.0],
        [4.0, 4.0],
        [0.0, 4.0],
        [0.0, 0.0],
        [1.0, 1.0],
        [1.0, 2.0],
        [2.0, 2.0],
        [2.0, 1.0],
        [1.0, 1.0],
    ]);
    assert_eq!(area(vec![keyhole]), Some(15.0));
    // They cross, with corners inside and without any.
    assert_eq!(area(vec![first.clone(), square(2.0, 2.0, 4.0)]), None);
    let wide = ring(&[[-1.0, 1.0], [5.0, 1.0], [5.0, 2.0], [-1.0, 2.0]]);
    assert_eq!(area(vec![first, wide]), None);
}

#[test]
fn outlines_without_holes() {
    let square = |x: f64, y: f64, s: f64| ring(&[[x, y], [x + s, y], [x + s, y + s], [x, y + s]]);
    let outlines = |closed: Vec<Vec<Point>>| {
        let contours = Contours {
            closed,
            ..Contours::default()
        };
        let area = |ring: Vec<Point>| {
            viewer_roi::area(&Shape::ClosedPolygon(ring), Spacing::PIXELS).unwrap()
        };
        contours
            .outlines()
            .into_iter()
            .map(area)
            .collect::<Vec<_>>()
    };
    let first = square(0.0, 0.0, 10.0);
    assert_eq!(outlines(vec![first.clone()]), [100.0]);
    // Two holes, one of them with something in it, whatever comes first.
    let all = vec![
        square(1.0, 1.0, 4.0),
        square(2.0, 2.0, 2.0),
        first.clone(),
        square(6.0, 1.0, 3.0),
    ];
    assert_eq!(outlines(all), [4.0, 100.0 - 16.0 - 9.0]);
    // A hole that touches the outline.
    assert_eq!(outlines(vec![first.clone(), square(6.0, 3.0, 4.0)]), [84.0]);
    // Those that cross stay as they are.
    assert_eq!(outlines(vec![first, square(8.0, 8.0, 4.0)]), [100.0, 16.0]);
}

/// A file with one structure and this contour.
fn made(contour: impl FnOnce(&mut InMemDicomObject)) -> Vec<u8> {
    let mut c = InMemDicomObject::new_empty();
    put(
        &mut c,
        tags::CONTOUR_GEOMETRIC_TYPE,
        VR::CS,
        "CLOSED_PLANAR",
    );
    let data = "0\\0\\0\\1\\0\\0\\1\\1\\0\\0\\0\\0";
    put(&mut c, tags::CONTOUR_DATA, VR::DS, data);
    contour(&mut c);
    let mut structure = InMemDicomObject::new_empty();
    put(&mut structure, tags::ROI_NUMBER, VR::IS, "1");
    put(&mut structure, tags::ROI_NAME, VR::LO, "a\nb");
    let mut of = InMemDicomObject::new_empty();
    put(&mut of, tags::REFERENCED_ROI_NUMBER, VR::IS, "1");
    put(&mut of, tags::ROI_DISPLAY_COLOR, VR::IS, "300\\0\\7");
    put_items(&mut of, tags::CONTOUR_SEQUENCE, vec![c]);
    let mut o = InMemDicomObject::new_empty();
    put(&mut o, tags::SOP_CLASS_UID, VR::UI, STRUCTURE_SET);
    put_items(&mut o, tags::STRUCTURE_SET_ROI_SEQUENCE, vec![structure]);
    put_items(&mut o, tags::ROI_CONTOUR_SEQUENCE, vec![of]);
    encode(o, STRUCTURE_SET, "2.25.3")
}

#[test]
fn damaged_contours_are_counted() {
    let good = read_structures(made(|_| ())).unwrap();
    assert_eq!(good.structures[0].contours(), 1);
    assert_eq!(good.structures[0].name, "a b");
    assert_eq!(good.structures[0].color, Some([255, 0, 7]));

    let why = |file: Vec<u8>| {
        let set = read_structures(file).unwrap();
        assert_eq!(set.structures[0].contours(), 0);
        left_out(&place(&set, &[]))
    };
    for data in [
        "",
        "1\\2",
        "1\\2\\x",
        "0\\0\\0\\0\\0\\0\\0\\0\\0",
        "1e9\\0\\0",
    ] {
        let file = made(|c| put(c, tags::CONTOUR_DATA, VR::DS, data));
        assert_eq!(why(file), [(LeftOut::Damaged, 1)], "{data}");
    }
    let file = made(|c| put(c, tags::CONTOUR_GEOMETRIC_TYPE, VR::CS, "SPLINE"));
    assert_eq!(why(file), [(LeftOut::Unsupported, 1)]);
    let file = made(|c| put(c, dicom_core::Tag(0x3006, 0x0045), VR::DS, "0\\0\\1"));
    assert_eq!(why(file), [(LeftOut::Unsupported, 1)]);
}

#[test]
fn no_damage_makes_it_fail() {
    let slices = slices();
    let mut random = common::Random(5);
    for i in 0..3000 {
        let mut file = FILE.to_vec();
        if i % 3 == 0 {
            file.truncate(random.below(file.len()));
        }
        for _ in 0..1 + random.below(6) {
            let at = random.below(file.len().max(1));
            if let Some(byte) = file.get_mut(at) {
                *byte = random.below(256) as u8;
            }
        }
        if let Ok(set) = read_structures(file) {
            let placed = place(&set, &slices);
            for on in &placed.on {
                let _ = (on.contours.area(Spacing::PIXELS), on.contours.mask(64, 80));
                assert_eq!(on.contours.holes().len(), on.contours.closed.len());
            }
        }
    }
    assert!(read_structures(b"no DICOM".to_vec()).is_err());
}
