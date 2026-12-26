mod common;

use common::*;
use dicom_core::{PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use viewer_dicom_core::DicomFile;
use viewer_roi::{Channel, Mask, Point, Roi, Shape};
use viewer_roi_store::{
    CsvOptions, Fidelity, ImageRois, Origin, Problem, RoiEntry, RoiSet, SaveError, Saved,
    SourceImage, Version, csv, lineages,
};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

/// The SCOORD items of a report: type and coordinates.
fn graphics(bytes: &[u8]) -> Vec<(String, Vec<f32>)> {
    let mut out = Vec::new();
    edit(bytes, |obj| {
        each_item(obj, &mut |item| {
            if text_of(item, tags::VALUE_TYPE) == "SCOORD" {
                let data = item.get(tags::GRAPHIC_DATA).unwrap();
                let data = data.to_multi_float32().unwrap();
                out.push((text_of(item, tags::GRAPHIC_TYPE), data));
            }
        });
    });
    out
}

fn mixed_set(random: &mut Random, beyond: f64) -> RoiSet {
    let size = (40, 30);
    let cine = Picture {
        class: US_MULTI,
        uid: "2.25.88.1",
        columns: 40,
        rows: 30,
        frames: 5,
    }
    .file();
    let film = Picture {
        class: DX,
        uid: "2.25.99.1",
        columns: 64,
        rows: 50,
        frames: 1,
    }
    .file();
    let slices = [ct(3, 40, 30), ct(5, 40, 30)];
    let rois = |random: &mut Random, size, n: usize| {
        let entries = (0..n).map(|i| RoiEntry::from(random.roi(i, size, beyond)));
        entries.collect::<Vec<_>>()
    };
    set(vec![
        (&slices[0], 0, rois(random, size, 36)),
        (&slices[1], 0, rois(random, size, 24)),
        (&cine, 0, rois(random, size, 12)),
        (&cine, 4, rois(random, size, 12)),
        (&film, 0, rois(random, (64, 50), 24)),
    ])
}

/// Whether a point is in the image, with room for the border itself.
fn inside(image: &SourceImage, q: Point, room: f64) -> bool {
    let within = |v: f64, size: u32| v >= room - 0.5 && v <= f64::from(size) - 0.5 - room;
    within(q.x, image.columns) && within(q.y, image.rows)
}

/// A smooth curve can leave the image even when its handles are inside.
fn outside(set: &RoiSet) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (i, image) in set.images.iter().enumerate() {
        for (j, entry) in image.rois.iter().enumerate() {
            let outline = entry.roi.outline();
            let corners: Vec<Point> = match outline.as_ref() {
                Shape::Brush(m) => {
                    let (x, y, width, _) = m.bounds();
                    let set = (0i32..).zip(m.data()).filter(|(_, v)| **v != 0);
                    let place = |i: i32| (x + i % width as i32, y + i / width as i32);
                    let set = set.map(|(i, _)| place(i));
                    set.map(|(c, r)| p(f64::from(c), f64::from(r))).collect()
                }
                Shape::Axis(points) => viewer_roi::axes(points).concat(),
                shape @ Shape::Perpendicular { .. } => shape.segments().concat(),
                other => other.handles(),
            };
            if !corners.iter().all(|&q| inside(&image.image, q, 0.0)) {
                out.push((i, j));
            }
        }
    }
    out
}

#[test]
fn random_rois_come_back_identical() {
    let mut random = Random(0x1234_5678_9ABC);
    for round in 0..12 {
        // Inside, across the border, and mostly outside.
        let beyond = [0.0, 3.0, 500.0][round % 3];
        let set = mixed_set(&mut random, beyond);
        let saved = save(&set);
        assert_eq!(saved.clipped, outside(&set));
        // Two CT slices, two frames of the cine, one film.
        assert_eq!(saved.segmentations.len(), 3);
        let report = load(&saved);
        assert_eq!(
            (report.origin, report.problems.as_slice()),
            (Origin::Report, &[][..])
        );
        assert_eq!(report.images.len(), set.images.len());
        for (before, after) in set.images.iter().zip(&report.images) {
            assert_eq!(before.image.image, after.image);
            assert_eq!(before.rois.len(), after.rois.len());
            for (a, b) in before.rois.iter().zip(&after.rois) {
                assert_eq!(a.roi, b.roi);
                assert_eq!((b.fidelity, b.text_changed), (Fidelity::Exact, false));
                assert!(b.uid.is_some());
            }
        }
    }
}

#[test]
fn every_bit_of_a_number_survives() {
    let mut random = Random(99);
    let file = ct(1, 40, 30);
    let rois = (0..2000).map(|_| {
        let point = p(random.unit() * 39.0, random.unit() / 3e7);
        RoiEntry::from(Roi::new(Shape::Point(point)))
    });
    let set = set(vec![(&file, 0, rois.collect())]);
    let report = load(&save(&set));
    for (a, b) in set.images[0].rois.iter().zip(&report.images[0].rois) {
        let bits = |r: &Roi| r.shape.handles()[0].y.to_bits();
        assert_eq!(bits(&a.roi), bits(&b.roi));
    }
}

/// Written by hand: 0 is the centre of the first pixel here and 0.5 in DICOM.
#[test]
fn coordinates_move_by_half_a_pixel() {
    let file = ct(1, 40, 30);
    let straight = |shape| {
        let mut roi = Roi::new(shape);
        roi.smooth = Some(false);
        RoiEntry::from(roi)
    };
    let rois = vec![
        straight(Shape::Length {
            a: p(0.0, 0.0),
            b: p(39.0, 29.0),
        }),
        // The whole image.
        straight(Shape::Rect {
            a: p(-0.5, -0.5),
            b: p(39.5, 29.5),
        }),
        // Wider than high, then higher than wide: the major axis comes first.
        straight(Shape::Oval {
            center: p(10.0, 10.0),
            rx: 4.0,
            ry: 2.0,
        }),
        straight(Shape::Oval {
            center: p(10.0, 10.0),
            rx: 2.0,
            ry: 4.0,
        }),
        straight(Shape::Point(p(12.0, 7.25))),
        straight(Shape::Arrow {
            head: p(1.0, 2.0),
            tail: p(3.0, 4.0),
        }),
        straight(Shape::OpenPolygon(vec![
            p(1.0, 1.0),
            p(2.0, 1.0),
            p(2.0, 3.0),
        ])),
        straight(Shape::ClosedPolygon(vec![
            p(1.0, 1.0),
            p(2.0, 1.0),
            p(2.0, 3.0),
        ])),
        straight(Shape::Cobb {
            first: [p(0.0, 0.0), p(1.0, 0.0)],
            second: [p(0.0, 5.0), p(1.0, 6.0)],
        }),
    ];
    let saved = save(&set(vec![(&file, 0, rois)]));
    let expected: [(&str, &[f32]); 10] = [
        ("POLYLINE", &[0.5, 0.5, 39.5, 29.5]),
        (
            "POLYLINE",
            &[0.0, 0.0, 0.0, 30.0, 40.0, 30.0, 40.0, 0.0, 0.0, 0.0],
        ),
        ("ELLIPSE", &[14.5, 10.5, 6.5, 10.5, 10.5, 12.5, 10.5, 8.5]),
        ("ELLIPSE", &[10.5, 14.5, 10.5, 6.5, 12.5, 10.5, 8.5, 10.5]),
        ("POINT", &[12.5, 7.75]),
        ("POLYLINE", &[3.5, 4.5, 1.5, 2.5]),
        ("POLYLINE", &[1.5, 1.5, 2.5, 1.5, 2.5, 3.5]),
        ("POLYLINE", &[1.5, 1.5, 2.5, 1.5, 2.5, 3.5, 1.5, 1.5]),
        ("POLYLINE", &[0.5, 0.5, 1.5, 0.5]),
        ("POLYLINE", &[0.5, 5.5, 1.5, 6.5]),
    ];
    let written = graphics(&saved.report.bytes);
    assert_eq!(written.len(), expected.len());
    for ((kind, data), (want_kind, want)) in written.iter().zip(expected) {
        assert_eq!((kind.as_str(), data.as_slice()), (want_kind, want));
    }
}

/// Values from hand: the pixels are 0.75 mm wide and 0.5 mm high.
#[test]
fn measured_values_are_in_the_file() {
    let file = ct(1, 40, 30);
    let frame = file.decode_frame(0).unwrap();
    let mut roi = Roi::new(Shape::Rect {
        a: p(0.5, 0.5),
        b: p(4.5, 2.5),
    });
    roi.name = "r".into();
    let stats = roi.statistics(&frame, Channel::Value).unwrap();
    let line = Roi::new(Shape::Length {
        a: p(0.0, 0.0),
        b: p(4.0, 8.0),
    });
    let nothing = Roi::new(Shape::Angle {
        a: p(1.0, 1.0),
        vertex: p(1.0, 1.0),
        b: p(2.0, 2.0),
    });
    let entry = RoiEntry {
        stats: Some(stats),
        ..roi.into()
    };
    let set = set(vec![(&file, 0, vec![entry, line.into(), nothing.into()])]);
    let report = load(&save(&set));
    let values = |i: usize| {
        let rois = &report.images[0].rois;
        let of = rois[i].measurements.iter();
        of.map(|m| {
            (
                m.quantity.meaning.to_string(),
                m.value,
                m.unit.value.to_string(),
            )
        })
        .collect::<Vec<_>>()
    };
    // Pixels 1 to 4 of rows 1 and 2, whose values are column + 40 * row.
    let sd = (0..8)
        .map(|i| f64::from(i % 4 + 40 * (i / 4)) - 21.5)
        .map(|d| d * d)
        .sum::<f64>();
    let hu = "[hnsf'U]";
    let coefficient = "Attenuation Coefficient";
    let expected = [
        ("Area", 4.0 * 2.0 * 0.75 * 0.5, "mm2"),
        ("Perimeter", 2.0 * (4.0 * 0.75 + 2.0 * 0.5), "mm"),
        ("Number of pixels", 8.0, "{pixels}"),
        (coefficient, 62.5, hu),
        (coefficient, (sd / 7.0).sqrt(), hu),
        (coefficient, 41.0, hu),
        (coefficient, 84.0, hu),
        (coefficient, 62.5, hu),
        (coefficient, 500.0, hu),
    ];
    let got = values(0);
    assert_eq!(got.len(), expected.len());
    for (got, want) in got.iter().zip(expected) {
        assert_eq!((got.0.as_str(), got.2.as_str()), (want.0, want.2));
        let v = got.1.unwrap();
        assert!((v - want.1).abs() < 1e-9, "{got:?} {want:?}");
    }
    assert_eq!(values(1), [("Length".into(), Some(5.0), "mm".into())]);
    assert_eq!(values(2), [("Angle".into(), None, "1".into())]);
}

/// Largest distance from a corner of one outline that is inside the image to the other.
fn distance(image: &SourceImage, from: &Shape, to: &Shape) -> f64 {
    let near = |q: Point| {
        let of = to.segments().into_iter().map(|[a, b]| {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len = dx * dx + dy * dy;
            let t = ((q.x - a.x) * dx + (q.y - a.y) * dy) / len;
            let t = if len > 0.0 { t.clamp(0.0, 1.0) } else { 0.0 };
            (q.x - a.x - t * dx).hypot(q.y - a.y - t * dy)
        });
        of.fold(f64::INFINITY, f64::min)
    };
    let corners = from.segments().into_iter().flatten();
    // Where an outline leaves the image, the public one runs along the border.
    let leaves = |s: &Shape| !s.handles().iter().all(|&q| inside(image, q, 0.0));
    let room = if leaves(from) || leaves(to) {
        1e-4
    } else {
        -1.0
    };
    let corners = corners.filter(|&q| inside(image, q, room));
    corners.map(near).fold(0.0, f64::max)
}

#[test]
fn without_the_private_element_the_outline_is_the_same() {
    let mut random = Random(7);
    let set = mixed_set(&mut random, 0.0);
    let saved = save(&set);
    let stripped = edit(&saved.report.bytes, |obj| {
        obj.retain(|e| e.header().tag.0 % 2 == 0)
    });
    let report = load_with(stripped, &saved);
    assert!(report.problems.is_empty() && !report.version.written_here);
    for (before, after) in set.images.iter().zip(&report.images) {
        let image = &before.image;
        // The lines of an axis and of perpendiculars are lines for others.
        let before = before.rois.iter().flat_map(|entry| {
            let lines = match &entry.roi.shape {
                Shape::Axis(points) => viewer_roi::axes(points).to_vec(),
                shape @ Shape::Perpendicular { .. } => shape.segments(),
                _ => return vec![entry.clone()],
            };
            let line = |[a, b]: [Point; 2]| Roi::new(Shape::Length { a, b }).into();
            lines.into_iter().map(line).collect()
        });
        let before: Vec<RoiEntry> = before.collect();
        assert_eq!(before.len(), after.rois.len());
        for (a, b) in before.iter().zip(&after.rois) {
            assert_eq!(b.fidelity, Fidelity::PublicOnly);
            let (a, b) = (a.roi.outline().into_owned(), &b.roi.shape);
            match (&a, b) {
                (Shape::Brush(m), Shape::Brush(n)) => {
                    let all = |m: &Mask| {
                        let inside = move |c, r| m.contains(c, r);
                        let grid = (0..64).flat_map(|r| (0..64).map(move |c| (c, r)));
                        grid.map(|(c, r)| inside(c, r)).collect::<Vec<_>>()
                    };
                    assert_eq!(all(m), all(n));
                }
                (Shape::Text { at, .. }, Shape::Text { at: q, .. } | Shape::Point(q))
                | (Shape::Point(at), Shape::Point(q)) => {
                    assert!((at.x - q.x).hypot(at.y - q.y) < 0.01);
                }
                (Shape::Arrow { head, .. }, Shape::Arrow { head: q, .. }) => {
                    assert!((head.x - q.x).hypot(head.y - q.y) < 0.01);
                    assert!(distance(image, &a, b) < 0.01);
                }
                _ if a.segments().is_empty() => {
                    // A polygon of one point.
                    let (at, q) = (a.handles()[0], b.handles()[0]);
                    assert!((at.x - q.x).hypot(at.y - q.y) < 0.01);
                }
                _ => {
                    let d = distance(image, &a, b).max(distance(image, b, &a));
                    assert!(d < 0.01, "{a:?} {b:?} {d}");
                }
            }
        }
    }
}

#[test]
fn changes_of_another_program_win() {
    let file = ct(1, 40, 30);
    let mut roi = Roi::new(Shape::Pencil(vec![p(1.0, 1.0), p(9.0, 2.0), p(5.0, 8.0)]));
    roi.name = "old name".into();
    roi.color = [0.25, 0.5, 0.75];
    roi.locked = true;
    let mut words = Roi::new(Shape::Text {
        at: p(3.0, 3.0),
        text: "old text".into(),
    });
    words.comments = "old comment".into();
    let set = set(vec![(&file, 0, vec![roi.clone().into(), words.into()])]);
    let saved = save(&set);
    let edited = edit(&saved.report.bytes, |obj| {
        each_item(obj, &mut |item| {
            if text_of(item, tags::GRAPHIC_TYPE) == "POLYLINE" {
                let line = vec![2.5f32, 2.5, 6.5, 2.5, 6.5, 6.5, 2.5, 2.5];
                let line = PrimitiveValue::F32(line.into());
                put(item, tags::GRAPHIC_DATA, VR::FL, line);
            }
            if text_of(item, tags::TEXT_VALUE).starts_with("old") {
                let new = text_of(item, tags::TEXT_VALUE).replace("old", "new");
                put(item, tags::TEXT_VALUE, VR::UT, new);
            }
        });
    });
    let report = load_with(edited, &saved);
    let [a, b] = report.images[0].rois.as_slice() else {
        panic!()
    };
    assert_eq!((a.fidelity, a.text_changed), (Fidelity::Changed, true));
    let expected = Roi {
        shape: Shape::ClosedPolygon(vec![p(2.0, 2.0), p(6.0, 2.0), p(6.0, 6.0)]),
        smooth: Some(false),
        name: "new name".into(),
        ..roi
    };
    assert_eq!(a.roi, expected);
    assert_eq!((b.fidelity, b.text_changed), (Fidelity::Exact, true));
    assert_eq!(b.roi.comments, "new comment");
    let Shape::Text { text, .. } = &b.roi.shape else {
        panic!()
    };
    assert_eq!(text, "new text");
}

#[test]
fn newer_or_damaged_private_elements() {
    let mut random = Random(3);
    let set = mixed_set(&mut random, 0.0);
    let saved = save(&set);
    let with = |tag, value: &str| {
        let value = PrimitiveValue::U8(value.as_bytes().to_vec().into());
        let bytes = edit(&saved.report.bytes, |obj| put(obj, tag, VR::OB, value));
        load_with(bytes, &saved)
    };
    let all = |r: &viewer_roi_store::Report, f| {
        assert_eq!(r.images.iter().map(|i| i.rois.len()).sum::<usize>(), 120);
        r.images
            .iter()
            .flat_map(|i| &i.rois)
            .all(|r| r.fidelity == f)
    };
    let newer = with(Tag(0x0079, 0x1000), "4 ");
    assert!(all(&newer, Fidelity::NewerFormat) && newer.problems.is_empty());
    assert!(newer.version.written_here);
    for json in ["{\"rois\":[", "{\"rois\":[{}]}", "", "\0\0"] {
        let damaged = with(Tag(0x0079, 0x1001), json);
        assert!(all(&damaged, Fidelity::PublicOnly));
        assert_eq!(damaged.problems, [Problem::PrivateDamaged]);
    }
}

/// The picture is in the private element, and its place is there for every program.
#[test]
fn a_layer_keeps_its_picture() {
    let file = ct(1, 40, 30);
    let rgba: Vec<u8> = (0..5 * 4 * 4).map(|i| (i * 11 % 256) as u8).collect();
    let picture = viewer_roi::Picture::new(5, 4, rgba).unwrap();
    let layer = viewer_roi::Layer::on_pixels(picture.into(), 38, 10);
    let mut roi = Roi::new(Shape::Layer(layer));
    roi.name = "Cyst Layer".into();
    let with = set(vec![(&file, 0, vec![roi.clone().into()])]);
    let saved = save(&with);
    // A part of it is beside the image.
    assert_eq!(saved.clipped, [(0, 0)]);
    let report = load(&saved);
    assert!(report.problems.is_empty());
    let back = &report.images[0].rois[0];
    assert_eq!((&back.roi, back.fidelity), (&roi, Fidelity::Exact));
    let lines = graphics(&saved.report.bytes);
    // Columns 38 and 39, rows 10 to 13: here an integer is the corner of a pixel.
    let place = [38.0, 10.0, 40.0, 10.0, 40.0, 14.0, 38.0, 14.0, 38.0, 10.0];
    assert_eq!(lines, [("POLYLINE".to_owned(), place.to_vec())]);

    // Earlier programs know only the block without layers.
    let version = |bytes: &[u8]| {
        let mut out = String::new();
        edit(bytes, |obj| out = text_of(obj, Tag(0x0079, 0x1000)));
        out
    };
    assert_eq!(version(&saved.report.bytes), "2");
    let shape = Shape::Point(p(1.0, 1.0));
    let without = save(&set(vec![(&file, 0, vec![Roi::new(shape).into()])]));
    assert_eq!(version(&without.report.bytes), "1");

    let tag = Tag(0x0079, 0x1001);
    let bad = edit_json(&saved.report.bytes, tag, |j| {
        j.replace("\"png\":\"iVBOR", "\"png\":\"AAAAA")
    });
    let value = PrimitiveValue::U8(bad.into_bytes().into());
    let bytes = edit(&saved.report.bytes, |obj| put(obj, tag, VR::OB, value));
    let report = load_with(bytes, &saved);
    assert!(matches!(
        report.images[0].rois[0].roi.shape,
        Shape::ClosedPolygon(_)
    ));
    assert_eq!(report.problems, [Problem::PrivateDamaged]);
}

#[test]
fn a_mask_that_lies_about_its_size() {
    let file = ct(1, 40, 30);
    let mask = Mask::new(3, 4, 2, 2, vec![1, 0, 1, 1]).unwrap();
    let set = set(vec![(&file, 0, vec![Roi::new(Shape::Brush(mask)).into()])]);
    let saved = save(&set);
    let tag = Tag(0x0079, 0x1001);
    let json = edit_json(&saved.report.bytes, tag, |j| j);
    assert!(json.contains("\"width\":2,\"height\":2"), "{json}");
    for (width, runs) in [
        (3u32, "[[1,1],[1,0],[2,1]]"),
        (4_000_000_000, "[[4000000000,1],[4000000000,1]]"),
        (65536, "[[131072,1]]"),
        (2, "[[4294967295,1],[4294967295,1]]"),
    ] {
        let lie = json
            .replace("\"width\":2", &format!("\"width\":{width}"))
            .replace("[[1,1],[1,0],[2,1]]", runs);
        let value = PrimitiveValue::U8(lie.into_bytes().into());
        let bytes = edit(&saved.report.bytes, |obj| put(obj, tag, VR::OB, value));
        let report = load_with(bytes, &saved);
        let roi = &report.images[0].rois[0];
        if width == 65536 {
            // Consistent and small enough, so it is taken.
            assert_eq!(roi.fidelity, Fidelity::Exact);
            continue;
        }
        assert_eq!(roi.fidelity, Fidelity::PublicOnly);
        let expected = Mask::new(3, 4, 2, 2, vec![1, 0, 1, 1]).unwrap();
        assert_eq!(roi.roi.shape, Shape::Brush(expected));
    }
}

fn edit_json(bytes: &[u8], tag: Tag, f: impl Fn(String) -> String) -> String {
    let mut out = String::new();
    edit(bytes, |obj| {
        let json = obj.get(tag).unwrap().to_bytes().unwrap();
        out = f(String::from_utf8(json.into_owned()).unwrap());
    });
    out
}

#[test]
fn segmentations() {
    let mut random = Random(11);
    let set = mixed_set(&mut random, 2.0);
    let saved = save(&set);
    let brushes: Vec<&Roi> = set
        .images
        .iter()
        .flat_map(|i| &i.rois)
        .map(|r| &r.roi)
        .filter(|r| matches!(r.shape, Shape::Brush(_)))
        .collect();

    // The report alone still knows the pixels.
    let alone = viewer_roi_store::read(saved.report.bytes.clone(), &mut |_| None).unwrap();
    assert_eq!(alone.problems.len(), 3);
    let missing: Vec<&Roi> = alone
        .images
        .iter()
        .flat_map(|i| &i.rois)
        .filter(|r| r.fidelity == Fidelity::SegmentationMissing)
        .map(|r| &r.roi)
        .collect();
    assert_eq!(missing, brushes);

    // The segmentation alone has the pixels inside the image, name and colour.
    let mut from_masks = Vec::new();
    for file in &saved.segmentations {
        let report = viewer_roi_store::read(file.bytes.clone(), &mut |_| None).unwrap();
        assert_eq!(
            (report.origin, report.problems.len()),
            (Origin::Segmentation, 0)
        );
        from_masks.extend(report.images.into_iter().flat_map(|i| i.rois));
    }
    assert_eq!(from_masks.len(), brushes.len());
    let set_images = set.images.iter().flat_map(|i| {
        let brush = i
            .rois
            .iter()
            .filter(|r| matches!(r.roi.shape, Shape::Brush(_)));
        brush.map(|r| (&i.image, &r.roi))
    });
    for ((image, before), after) in set_images.zip(&from_masks) {
        let size = (image.columns, image.rows);
        let count = before.mask(size.0, size.1).unwrap().count();
        assert_eq!(after.roi.mask(size.0, size.1).unwrap().count(), count);
        for (a, b) in before.color.iter().zip(after.roi.color) {
            assert!((a - b).abs() < 0.01);
        }
    }

    // Another program painted one more pixel.
    let mut changed = saved.clone();
    let bytes = &mut changed.segmentations[0].bytes;
    let last = bytes.len() - 2;
    bytes[last] ^= 0x01;
    let report = load(&changed);
    let count = |f| {
        let rois = report.images.iter().flat_map(|i| &i.rois);
        rois.filter(|r| r.fidelity == f).count()
    };
    assert_eq!((count(Fidelity::Changed), report.problems.len()), (1, 0));
}

#[test]
fn empty_brush_and_empty_set() {
    let file = ct(1, 40, 30);
    let empty = Roi::new(Shape::Brush(Mask::empty()));
    let one = set(vec![(&file, 0, vec![empty.clone().into()])]);
    let report = load(&save(&one));
    assert_eq!(report.images[0].rois[0].roi, empty);
    // All ROIs deleted: that is a version too.
    let none = set(vec![(&file, 0, vec![])]);
    let saved = save(&none);
    assert!(saved.segmentations.is_empty());
    let report = load(&saved);
    assert!(report.images.is_empty() && report.problems.is_empty());
}

#[test]
fn a_long_curve_does_not_fit_explicit_vr() {
    let file = ct(1, 40, 30);
    let points: Vec<Point> = (0..20_000)
        .map(|i| f64::from(i) / 20_000.0 * std::f64::consts::TAU)
        .map(|t| p(20.0 + 9.0 * t.cos(), 15.0 + 9.0 * t.sin()))
        .collect();
    let roi = Roi::new(Shape::Pencil(points));
    let saved = save(&set(vec![(&file, 0, vec![roi.clone().into()])]));
    let file = viewer_dicom_core::DicomFile::from_bytes(saved.report.bytes.clone()).unwrap();
    assert_eq!(file.metadata().transfer_syntax_uid, "1.2.840.10008.1.2");
    let report = load(&saved);
    assert_eq!(report.images[0].rois[0].roi, roi);
    assert_eq!(report.images[0].rois[0].fidelity, Fidelity::Exact);
}

#[test]
fn versions_follow_each_other() {
    let file = ct(1, 40, 30);
    let brush = Mask::new(3, 4, 2, 2, vec![1, 0, 1, 1]).unwrap();
    let mut set = set(vec![(&file, 0, vec![Roi::new(Shape::Brush(brush)).into()])]);
    let write = |set: &RoiSet, before: &[_], second| {
        let saved = viewer_roi_store::save(set, before, &software(), now(second)).unwrap();
        load(&saved)
    };
    let first = write(&set, &[], 1);
    let (a, uid) = (first.version, first.images[0].rois[0].uid.clone());
    assert!(a.predecessors.is_empty() && a.written_here && uid.is_some());
    assert_eq!(
        (a.instance_number, a.created.as_str()),
        (Some(1), "20261224101101")
    );

    // The ROI keeps its identity and the files their series.
    set.images[0].rois[0].uid.clone_from(&uid);
    let second = write(&set, std::slice::from_ref(&a), 2);
    assert_eq!(second.images[0].rois[0].uid, uid);
    let b = second.version;
    assert_eq!(b.predecessors, std::slice::from_ref(&a.sop_instance_uid));
    assert_eq!(b.series_instance_uid, a.series_instance_uid);
    assert!(a.segmentation_series_uid.is_some());
    assert_eq!(b.segmentation_series_uid, a.segmentation_series_uid);
    assert_ne!(
        b.segmentation_series_uid.as_ref(),
        Some(&b.series_instance_uid)
    );
    assert_eq!(b.instance_number, Some(2));

    // Somebody else also starts from the first.
    let c = write(&set, std::slice::from_ref(&a), 3).version;
    let other = write(&set, &[], 9).version;
    let all = [c.clone(), a.clone(), other, b.clone(), a.clone()];
    let sets = lineages(&all);
    assert_eq!(sets.len(), 2);
    assert_eq!(
        (sets[0].heads.as_slice(), sets[0].is_conflict()),
        (&[2][..], false)
    );
    assert_eq!(sets[1].heads, [0, 3]);
    assert_eq!(sets[1].superseded, [1]);
    assert!(sets[1].is_conflict() && sets[1].newest() == 0);
    // Also seen when the first one is gone.
    let sets = lineages(&[b.clone(), c.clone()]);
    assert_eq!((sets.len(), sets[0].heads.as_slice()), (1, &[1, 0][..]));

    // Settled by a version that follows both.
    let d = write(&set, &[b.clone(), c.clone()], 4).version;
    assert_eq!(d.predecessors.len(), 2);
    let sets = lineages(&[a.clone(), b.clone(), c, d]);
    assert_eq!((sets.len(), sets[0].heads.as_slice()), (1, &[3][..]));
    assert_eq!(sets[0].superseded, [2, 1, 0]);

    // A circle, which only a damaged file can make.
    let (mut x, mut y) = (a, b);
    x.predecessors = vec![y.sop_instance_uid.clone(), x.sop_instance_uid.clone()];
    y.predecessors = vec![x.sop_instance_uid.clone()];
    let sets = lineages(&[x, y]);
    assert_eq!((sets.len(), sets[0].heads.as_slice()), (1, &[1][..]));
    assert!(lineages(&[]).is_empty());
}

#[test]
fn what_cannot_be_saved() {
    let file = ct(1, 40, 30);
    let try_save = |rois: Vec<RoiEntry>, change: &dyn Fn(&mut SourceImage)| {
        let mut set = set(vec![(&file, 0, rois)]);
        change(&mut set.images[0].image);
        viewer_roi_store::save(&set, &[], &software(), now(0)).err()
    };
    let point = || Roi::new(Shape::Point(p(1.0, 1.0)));
    let (image, roi) = (0, 0);
    let nan = Roi::new(Shape::Point(p(f64::NAN, 1.0)));
    let error = try_save(vec![nan.into()], &|_| {});
    assert_eq!(error, Some(SaveError::NotFinite { image, roi }));
    let wide = Roi::new(Shape::Oval {
        center: p(1.0, 1.0),
        rx: f64::INFINITY,
        ry: 1.0,
    });
    let error = try_save(vec![wide.into()], &|_| {});
    assert_eq!(error, Some(SaveError::NotFinite { image, roi }));
    let none = Roi::new(Shape::OpenPolygon(vec![]));
    let error = try_save(vec![none.into()], &|_| {});
    assert_eq!(error, Some(SaveError::NoPoints { image, roi }));
    let twice = RoiEntry {
        uid: Some("1.2".into()),
        ..point().into()
    };
    let error = try_save(vec![twice.clone(), twice], &|_| {});
    assert_eq!(error, Some(SaveError::TrackingUid { image, roi: 1 }));
    let error = try_save(vec![], &|i| i.study_instance_uid = "1.9".into());
    assert_eq!(error, Some(SaveError::OtherStudy { image }));
    // `read` would not take more.
    let error = try_save(vec![point().into(); 100_001], &|_| {});
    assert_eq!(error, Some(SaveError::TooLarge));
    let error = try_save(vec![], &|i| i.image.sop_instance_uid.clear());
    assert!(matches!(error, Some(SaveError::ImageIncomplete { .. })));
}

/// Coordinates far outside are written on the border; nothing overflows.
#[test]
fn far_outside() {
    let file = ct(1, 40, 30);
    let far = [1e300, -1e300, f64::MAX, -4e9];
    let rois = far.map(|v| {
        let roi = Roi::new(Shape::ClosedPolygon(vec![
            p(v, 1.0),
            p(3.0, -v),
            p(4.0, 5.0),
        ]));
        RoiEntry::from(roi)
    });
    let set = set(vec![(&file, 0, rois.to_vec())]);
    let saved = save(&set);
    assert_eq!(saved.clipped.len(), 4);
    for (_, data) in graphics(&saved.report.bytes) {
        for pair in data.chunks(2) {
            assert!((0.0..=40.0).contains(&pair[0]) && (0.0..=30.0).contains(&pair[1]));
        }
    }
    let report = load(&saved);
    for (a, b) in set.images[0].rois.iter().zip(&report.images[0].rois) {
        assert_eq!(a.roi, b.roi);
    }
}

#[test]
fn nothing_of_the_patient_in_debug_output() {
    let file = ct(1, 40, 30);
    let images = set(vec![(&file, 0, vec![])]);
    let ImageRois { image, .. } = &images.images[0];
    let shown = format!("{:?} {image:?} {:?}", images.header, save(&images));
    // UIDs that are made of random numbers can have any digits.
    let mut parts = shown.split("2.25.");
    let mut searched = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        searched += " ";
        searched += part.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    assert!(!searched.contains("ller") && !searched.contains("1970"));
}

/// By hand: pixels of 0.75 x 0.5 mm, so a row is as high as 2/3 of a column.
#[test]
fn axes_and_perpendiculars_have_their_lengths() {
    let file = ct(1, 40, 30);
    let axis = Shape::Axis([p(2.0, 2.0), p(10.0, 2.0), p(10.0, 26.0), p(2.0, 26.0)]);
    let distance = Shape::Perpendicular {
        line: [p(2.0, 5.0), p(34.0, 5.0)],
        ends: [p(6.0, 25.0), p(14.0, 1.0)],
        aspect: 2.0 / 3.0,
    };
    let rois = [axis, distance]
        .map(|s| RoiEntry::from(Roi::new(s)))
        .to_vec();
    let set = set(vec![(&file, 0, rois)]);
    let saved = save(&set);
    // Programs that do not know them read the lines.
    let version = DicomFile::from_bytes(saved.report.bytes.clone()).unwrap();
    assert_eq!(text_of(version.data_set(), Tag(0x0079, 0x1000)), "1");
    let written = graphics(&saved.report.bytes);
    let written: Vec<Vec<f32>> = written.into_iter().map(|g| g.1).collect();
    let expected: [&[f32]; 5] = [
        &[6.5, 2.5, 6.5, 26.5],
        &[10.5, 14.5, 2.5, 14.5],
        &[2.5, 5.5, 34.5, 5.5],
        &[6.5, 5.5, 6.5, 25.5],
        &[14.5, 5.5, 14.5, 1.5],
    ];
    assert_eq!(written, expected);

    let report = load(&saved);
    let values = |i: usize| -> Vec<(String, f64)> {
        let of = report.images[0].rois[i].measurements.iter();
        of.map(|m| (m.quantity.meaning.to_string(), m.value.unwrap()))
            .collect()
    };
    let expected = [
        vec![
            ("Length of axis 1", 12.0),
            ("Length of axis 2", 6.0),
            ("Angle", 90.0),
        ],
        vec![
            ("Length of line A", 24.0),
            ("Length of line B, perpendicular to A", 10.0),
            ("Length of line C, perpendicular to A", 2.0),
            ("Distance", 6.0),
        ],
    ];
    for (i, expected) in expected.into_iter().enumerate() {
        let expected = expected.into_iter().map(|(n, v)| (n.to_owned(), v));
        assert_eq!(values(i), expected.collect::<Vec<_>>());
    }
    let table = String::from_utf8(csv(&set, CsvOptions::default())).unwrap();
    let lines: Vec<&str> = table.lines().collect();
    assert!(lines[1].contains("\"Bone axis\",12,,90,"), "{}", lines[1]);
    assert!(
        lines[2].contains("\"Perpendicular distance\",6,,,"),
        "{}",
        lines[2]
    );
}

/// A version that follows others.
fn next(set: &RoiSet, before: &[Version], second: u8) -> Saved {
    viewer_roi_store::save(set, before, &software(), now(second)).unwrap()
}

/// What a program reads and writes that does not know bone axes and perpendiculars.
fn as_earlier(bytes: &[u8]) -> Vec<u8> {
    edit(bytes, |obj| {
        obj.remove_element(Tag(0x0079, 0x1002));
        obj.remove_element(Tag(0x0079, 0x1003));
    })
}

#[test]
fn an_earlier_program_in_between_loses_nothing() {
    use viewer_roi_store::restore_later_kinds;
    let file = ct(1, 40, 30);
    let mut rois: Vec<Roi> = [
        Shape::Oval {
            center: p(20.0, 12.0),
            rx: 6.0,
            ry: 3.0,
        },
        // Its second axis leaves the image.
        Shape::Axis([p(2.0, 2.0), p(10.0, 2.0), p(10.0, 26.0), p(2.0, 26.0)]),
        Shape::Perpendicular {
            line: [p(2.0, 5.0), p(34.0, 5.0)],
            ends: [p(6.0, 25.0), p(14.0, 1.0)],
            aspect: 2.0 / 3.0,
        },
    ]
    .map(Roi::new)
    .to_vec();
    for (i, roi) in rois.iter_mut().enumerate() {
        roi.name = format!("ROI {i}");
        roi.color = [0.25, 0.5, i as f32 / 4.0];
        roi.thickness = 3.0;
    }
    let entries = rois.iter().cloned().map(RoiEntry::from).collect();
    let first = save(&set(vec![(&file, 0, entries)]));

    // It shows the oval as it was drawn, and lines.
    let seen = load_with(as_earlier(&first.report.bytes), &first);
    let there: Vec<_> = seen.images[0].rois.iter().map(|r| r.fidelity).collect();
    let lines = [Fidelity::PublicOnly; 5];
    assert_eq!(there, [&[Fidelity::Exact][..], &lines].concat());
    assert_eq!(seen.images[0].rois[0].roi, rois[0]);

    // It saves all of it, after something was done there.
    type Done = fn(&mut Vec<RoiEntry>);
    let in_between = |done: Done| {
        let entry = |r: &viewer_roi_store::LoadedRoi| RoiEntry {
            uid: r.uid.clone(),
            ..RoiEntry::from(r.roi.clone())
        };
        let mut entries = seen.images[0].rois.iter().map(entry).collect();
        done(&mut entries);
        let saved = next(
            &set(vec![(&file, 0, entries)]),
            std::slice::from_ref(&seen.version),
            2,
        );
        let new = load_with(as_earlier(&saved.report.bytes), &saved);
        let mut reports = vec![load(&first), new];
        let sets = lineages(
            &reports
                .iter()
                .map(|r| r.version.clone())
                .collect::<Vec<_>>(),
        );
        assert_eq!((sets.len(), sets[0].heads.as_slice()), (1, &[1][..]));
        let restored = restore_later_kinds(&mut reports, &sets[0]);
        let rois = &reports[1].images[0].rois;
        let rois: Vec<Roi> = rois.iter().map(|r| r.roi.clone()).collect();
        (restored, rois)
    };
    assert_eq!(in_between(|_| ()), (2, rois.clone()));
    // Something else is new, and a name and a colour are others.
    let (restored, now) = in_between(|all| {
        all.push(Roi::new(Shape::Point(p(3.0, 3.0))).into());
        all[1].roi.name = "Femur".into();
        all[1].roi.color = [1.0, 0.0, 0.0];
    });
    assert_eq!((restored, now.len()), (2, 4));
    let mut axis = rois[1].clone();
    axis.name = "Femur".into();
    axis.color = [1.0, 0.0, 0.0];
    assert_eq!(now[..3], [rois[0].clone(), axis, rois[2].clone()]);
    // A line that was moved or deleted there stays so.
    let (restored, now) = in_between(|all| {
        all[2].roi.shape = all[2].roi.shape.translated(1.0, 0.0);
        all.remove(5);
    });
    assert_eq!((restored, now.len()), (0, 5));
    let (restored, now) = in_between(|all| {
        all.drain(1..3);
    });
    assert_eq!((restored, now), (1, vec![rois[0].clone(), rois[2].clone()]));

    // This program knows them, so what it has deleted is gone.
    let mut oval = load(&first).images[0].rois[0].clone();
    let entry = RoiEntry {
        uid: oval.uid.take(),
        ..RoiEntry::from(oval.roi)
    };
    let version = load(&first).version;
    let second = next(&set(vec![(&file, 0, vec![entry])]), &[version], 2);
    let mut reports = vec![load(&first), load(&second)];
    let sets = lineages(
        &reports
            .iter()
            .map(|r| r.version.clone())
            .collect::<Vec<_>>(),
    );
    assert_eq!(restore_later_kinds(&mut reports, &sets[0]), 0);
    assert_eq!(reports[1].images[0].rois.len(), 1);
}

/// Kinds of a program that is newer than this one.
#[test]
fn later_kinds_that_are_not_known_are_lines() {
    let file = ct(1, 40, 30);
    let axis = Shape::Axis([p(2.0, 2.0), p(10.0, 2.0), p(10.0, 26.0), p(2.0, 26.0)]);
    let rois = [axis, Shape::Point(p(4.0, 5.0))].map(|s| Roi::new(s).into());
    let saved = save(&set(vec![(&file, 0, rois.to_vec())]));
    let with = |element, value: &str| {
        let value = PrimitiveValue::U8(value.as_bytes().to_vec().into());
        let tag = Tag(0x0079, element);
        load_with(
            edit(&saved.report.bytes, |o| put(o, tag, VR::OB, value)),
            &saved,
        )
    };
    let all = |r: &viewer_roi_store::Report| {
        let rois = r.images[0].rois.iter();
        rois.map(|r| r.fidelity).collect::<Vec<_>>()
    };
    use Fidelity::{Exact, NewerFormat, PublicOnly};
    let newer = with(0x1002, "2 ");
    assert_eq!(all(&newer), [NewerFormat, NewerFormat, Exact]);
    assert!(newer.problems.is_empty());
    let damaged = with(0x1003, "{}");
    assert_eq!(all(&damaged), [PublicOnly, PublicOnly, Exact]);
    assert_eq!(damaged.problems, [Problem::PrivateDamaged]);
}
