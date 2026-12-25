//! The repulsor, and brushes that become one.

use crate::common::*;
use std::collections::BTreeSet;
use viewer_roi::{Layer, Mask, Picture, Point, Roi, Shape, Spacing, area};
use viewer_roi_tools::*;

fn send(editor: &mut Editor, doc: &mut Document, image: &ImageInfo, event: Event) -> Outcome {
    let scale = [4.0; 2];
    editor.handle(doc, View { image, scale }, event)
}

fn pointer(x: f64, y: f64) -> Pointer {
    Pointer {
        at: pt(x, y),
        modifiers: Modifiers::default(),
    }
}

fn repulsor() -> Editor {
    let mut editor = Editor::default();
    editor.set_tool(Tool::Repulsor);
    editor
}

/// From (100, 100) to (200, 200), straight.
fn box_of(kind: fn(Vec<Point>) -> Shape) -> Roi {
    let corners = [
        (100.0, 100.0),
        (200.0, 100.0),
        (200.0, 200.0),
        (100.0, 200.0),
    ];
    Roi {
        smooth: Some(false),
        ..Roi::new(kind(corners.map(|(x, y)| pt(x, y)).to_vec()))
    }
}

fn drag(e: &mut Editor, doc: &mut Document, image: &ImageInfo, way: &[(f64, f64)]) -> Outcome {
    let [first, rest @ ..] = way else { panic!() };
    assert_eq!(
        send(e, doc, image, Event::Down(pointer(first.0, first.1))),
        Outcome::Preview
    );
    for (x, y) in rest {
        send(e, doc, image, Event::Move(pointer(*x, *y)));
    }
    let last = way[way.len() - 1];
    send(e, doc, image, Event::Up(pointer(last.0, last.1)))
}

/// Distance of the outline from a point, in mm, by many points on it.
fn gap(roi: &Roi, at: Point, [col, row]: [f64; 2]) -> f64 {
    let along = roi.outline().segments().into_iter().flat_map(|[a, b]| {
        (0..=50).map(move |i| {
            let t = f64::from(i) / 50.0;
            ((a.x + (b.x - a.x) * t - at.x) * col).hypot((a.y + (b.y - a.y) * t - at.y) * row)
        })
    });
    along.fold(f64::INFINITY, f64::min)
}

/// Pixels of 0.5 mm by 1 mm. The circle starts 20 columns (10 mm) beside the right side, so it
/// has a radius of 16 columns, or 8 rows, or 8 mm.
#[test]
fn the_outline_goes_out_of_the_way() {
    let size = [0.5, 1.0];
    let image = image(1, 400, 400, Spacing::millimetres(0.5, 1.0).unwrap());
    let mut doc = Document::default();
    let id = doc.load(KEY, [box_of(Shape::ClosedPolygon)])[0];
    let mut e = repulsor();
    send(&mut e, &mut doc, &image, Event::Down(pointer(220.0, 150.0)));
    let (at, radii) = e.repulsor(&image).unwrap();
    assert_eq!((at, radii), (pt(220.0, 150.0), [16.0, 8.0]));
    send(&mut e, &mut doc, &image, Event::Move(pointer(180.0, 150.0)));
    // The document waits for the end, and what is drawn does not.
    assert_eq!(**doc.get(id).unwrap(), box_of(Shape::ClosedPolygon));
    let shown = e.shown(&doc, KEY).next().unwrap().roi.clone();
    assert!(shown != box_of(Shape::ClosedPolygon));
    let end = send(&mut e, &mut doc, &image, Event::Up(pointer(180.0, 150.0)));
    assert!(matches!(end, Outcome::Applied(_)));
    assert!(e.repulsor(&image).is_none());

    let roi = doc.get(id).unwrap();
    let left = gap(roi, pt(180.0, 150.0), size);
    // Straight pieces between points on the circle cut a little of it.
    assert!((7.6..=8.0).contains(&left), "{left}");
    // The dent is a channel as wide as the circle, from column 164 to 200: a rectangle up to
    // the middle of the circle, then half of an ellipse.
    let taken = area(&box_of(Shape::ClosedPolygon).shape, image.spacing).unwrap()
        - roi.area(image.spacing).unwrap();
    let dent = (20.0 * 16.0 + std::f64::consts::PI * 16.0 * 8.0 / 2.0) * 0.5;
    assert!(
        (taken / dent - 1.0).abs() < 0.05,
        "{taken} instead of {dent}"
    );
    // The rest is as it was, corners and all.
    for corner in box_of(Shape::ClosedPolygon).shape.handles() {
        assert!(roi.shape.handles().contains(&corner));
    }
    assert!(matches!(roi.shape, Shape::ClosedPolygon(_)));

    assert_eq!(doc.steps(), (1, 0));
    assert!(e.undo(&mut doc));
    assert_eq!(**doc.get(id).unwrap(), box_of(Shape::ClosedPolygon));
}

/// From the inside it blows the outline up.
#[test]
fn it_pushes_from_inside_too() {
    let image = image(1, 400, 400, Spacing::PIXELS);
    for kind in [Shape::ClosedPolygon as fn(_) -> _, Shape::Pencil] {
        let mut doc = Document::default();
        let id = doc.load(KEY, [box_of(kind)])[0];
        let way = [(150.0, 150.0), (230.0, 150.0)];
        drag(&mut repulsor(), &mut doc, &image, &way);
        let roi = doc.get(id).unwrap();
        let right = roi.shape.handles().iter().map(|p| p.x).fold(0.0, f64::max);
        // 50 pixels to the sides, so a radius of 40.
        assert!((right - 270.0).abs() < 1.0, "{right}");
        assert!(gap(roi, pt(230.0, 150.0), [1.0; 2]) > 38.0);
    }
}

/// The curve gets control points that lie on it, so it is not bent where nothing touches it.
#[test]
fn a_smooth_outline_keeps_its_other_side() {
    let image = image(1, 400, 400, Spacing::PIXELS);
    let mut doc = Document::default();
    let mut roi = box_of(Shape::ClosedPolygon);
    roi.smooth = Some(true);
    let id = doc.load(KEY, [roi.clone()])[0];
    // The curve goes out to column 212 or so on the right.
    let right = roi
        .outline()
        .handles()
        .iter()
        .map(|p| p.x)
        .fold(0.0, f64::max);
    let start = right + 10.0;
    drag(
        &mut repulsor(),
        &mut doc,
        &image,
        &[(start, 150.0), (start - 12.0, 150.0)],
    );
    let now = doc.get(id).unwrap();
    assert!(gap(now, pt(start - 12.0, 150.0), [1.0; 2]) > 7.0);
    let left = |r: &Roi| {
        r.outline()
            .handles()
            .iter()
            .map(|p| p.x)
            .fold(1e9, f64::min)
    };
    assert!((left(now) - left(&roi)).abs() < 0.5);
    let same = (now.area(Spacing::PIXELS), roi.area(Spacing::PIXELS));
    assert!(same.0 < same.1);
}

#[test]
fn a_length_becomes_an_open_polygon() {
    let image = image(1, 400, 400, Spacing::PIXELS);
    let mut doc = Document::default();
    let line = Roi::new(Shape::Length {
        a: pt(50.0, 100.0),
        b: pt(250.0, 100.0),
    });
    let id = doc.load(KEY, [line])[0];
    drag(
        &mut repulsor(),
        &mut doc,
        &image,
        &[(150.0, 80.0), (150.0, 100.0)],
    );
    let Shape::OpenPolygon(p) = &doc.get(id).unwrap().shape else {
        panic!("an open polygon")
    };
    assert_eq!((p[0], p[p.len() - 1]), (pt(50.0, 100.0), pt(250.0, 100.0)));
    let low = p.iter().map(|p| p.y).fold(0.0, f64::max);
    assert!((low - 116.0).abs() < 0.6, "{low}");
}

#[test]
fn only_what_is_meant_is_pushed() {
    let image = image(1, 400, 400, Spacing::PIXELS);
    let mut locked = box_of(Shape::ClosedPolygon);
    locked.locked = true;
    let oval = Roi::new(Shape::Oval {
        center: pt(150.0, 150.0),
        rx: 50.0,
        ry: 50.0,
    });
    let mut doc = Document::default();
    let ids = doc.load(KEY, [locked, oval]);
    let mut e = repulsor();
    let down = Event::Down(pointer(210.0, 150.0));
    let refused = send(&mut e, &mut doc, &image, down);
    assert_eq!(refused, Outcome::Refused(Refusal::NoLine));
    assert!(!e.is_active());

    // Two boxes on the same place, of which one is selected.
    let two = doc.load(KEY, [box_of(Shape::Pencil), box_of(Shape::Pencil)]);
    e.select([two[1]]);
    drag(&mut e, &mut doc, &image, &[(210.0, 150.0), (190.0, 150.0)]);
    let changed = |doc: &Document, id| **doc.get(id).unwrap() != box_of(Shape::Pencil);
    assert!(!changed(&doc, two[0]) && changed(&doc, two[1]));
    doc.undo();
    e.select([]);
    drag(&mut e, &mut doc, &image, &[(210.0, 150.0), (190.0, 150.0)]);
    assert!(changed(&doc, two[0]) && changed(&doc, two[1]));
    // Both in one step, and back.
    doc.undo();
    assert!(!changed(&doc, two[0]) && !changed(&doc, two[1]));
    assert!(doc.get(ids[0]).unwrap().locked);

    // A click beside, and one that is given up.
    let click = [(210.0, 150.0), (210.0, 150.0)];
    assert_eq!(drag(&mut e, &mut doc, &image, &click), Outcome::Cancelled);
    send(&mut e, &mut doc, &image, down);
    send(&mut e, &mut doc, &image, Event::Move(pointer(190.0, 150.0)));
    assert_eq!(
        send(&mut e, &mut doc, &image, Event::Escape),
        Outcome::Cancelled
    );
    assert!(!changed(&doc, two[0]));
}

/// Any way of the pointer leaves outlines that can be used.
#[test]
fn it_never_breaks_an_outline() {
    let image = image(1, 300, 300, Spacing::millimetres(0.7, 0.4).unwrap());
    let mut rng = Rng::new(9);
    for round in 0..40 {
        let mut doc = Document::default();
        let shapes = all_shapes(&mut rng).into_iter().map(|s| {
            let mut roi = Roi::new(s);
            roi.smooth = Some(round % 2 == 0);
            roi
        });
        doc.load(KEY, shapes);
        let before = state(&doc);
        let mut e = repulsor();
        let mut way = vec![rng.point(-20.0, 80.0)];
        way.extend((0..8).map(|_| rng.point(-20.0, 80.0)));
        let way: Vec<_> = way.iter().map(|p| (p.x, p.y)).collect();
        drag(&mut e, &mut doc, &image, &way);
        for (_, _, roi) in state(&doc) {
            let handles = roi.shape.handles();
            assert!(handles.iter().all(|p| p.is_finite()) && handles.len() <= 1 << 12);
        }
        while doc.undo() {}
        assert_eq!(state(&doc), before);
    }
}

fn brush(x: i32, y: i32) -> Roi {
    // An L of 5 pixels.
    let data = vec![255, 0, 0, 255, 0, 0, 255, 255, 255];
    Roi {
        name: format!("at {x}"),
        ..Roi::new(Shape::Brush(Mask::new(x, y, 3, 3, data).unwrap()))
    }
}

#[test]
fn brushes_become_one() {
    let mut doc = Document::default();
    let line = Roi::new(Shape::Point(pt(1.0, 1.0)));
    let ids = doc.load(KEY, [brush(10, 10), line, brush(11, 11), brush(30, 5)]);
    let one = edit::merge_brushes(&mut doc, &[ids[0], ids[1]]);
    assert_eq!(one, Err(Refusal::OneBrush));
    let before = state(&doc);
    let all: Vec<_> = ids.iter().rev().copied().collect();
    edit::merge_brushes(&mut doc, &all).unwrap();
    // The uppermost one stays, and the point is not concerned.
    let left: Vec<_> = doc.rois(KEY).map(|(id, _)| id).collect();
    assert_eq!(left, [ids[1], ids[3]]);
    let roi = doc.get(ids[3]).unwrap();
    assert_eq!(roi.name, "at 30");
    let Shape::Brush(mask) = &roi.shape else {
        panic!("a brush")
    };
    let l = |x: i64, y: i64| {
        [
            (x, y),
            (x, y + 1),
            (x, y + 2),
            (x + 1, y + 2),
            (x + 2, y + 2),
        ]
    };
    let expected: BTreeSet<_> = [l(10, 10), l(11, 11), l(30, 5)]
        .concat()
        .into_iter()
        .collect();
    // They share (11, 12).
    assert_eq!(expected.len(), 14);
    assert_eq!(pixels(mask), expected);
    assert_eq!(mask.bounds(), (10, 5, 23, 9));
    assert_eq!(doc.steps(), (1, 0));
    doc.undo();
    assert_eq!(state(&doc), before);

    // On two images, a locked one, and two that are too far apart.
    let other = doc.load(ImageKey(2), [brush(1, 1)])[0];
    let two = edit::merge_brushes(&mut doc, &[ids[0], other]);
    assert_eq!(two, Err(Refusal::OneBrush));
    let far = doc.load(KEY, [brush(i32::MAX - 9, i32::MAX - 9)])[0];
    let large = edit::merge_brushes(&mut doc, &[ids[0], far]);
    assert_eq!(large, Err(Refusal::TooLarge));
    edit::set_locked(&mut doc, &ids[..1], true).unwrap();
    let refused = edit::merge_brushes(&mut doc, &[ids[0], ids[2]]);
    assert_eq!(refused, Err(Refusal::Locked));
}

/// A layer has no handles, and still is found, moved, mirrored and taken back.
#[test]
fn layers_move_as_a_whole() {
    let image = image(1, 100, 100, Spacing::PIXELS);
    let picture = Picture::new(20, 10, vec![200; 800]).unwrap();
    let layer = Layer::on_pixels(picture.into(), 30, 40);
    let mut doc = Document::default();
    let id = doc.load(KEY, [Roi::new(Shape::Layer(layer))])[0];
    let mut e = Editor::default();
    let way = [(35.0, 45.0), (45.0, 42.0)];
    let moved = {
        send(
            &mut e,
            &mut doc,
            &image,
            Event::Down(pointer(way[0].0, way[0].1)),
        );
        send(
            &mut e,
            &mut doc,
            &image,
            Event::Up(pointer(way[1].0, way[1].1)),
        )
    };
    assert!(matches!(moved, Outcome::Applied(_)));
    let corners = |doc: &Document| match &doc.get(id).unwrap().shape {
        Shape::Layer(l) => l.corners,
        _ => panic!("a layer"),
    };
    let expected = [(39.5, 36.5), (59.5, 36.5), (59.5, 46.5), (39.5, 46.5)];
    assert_eq!(corners(&doc), expected.map(|(x, y)| pt(x, y)));
    // The picture is there once, however often it is moved.
    assert!(doc.history_bytes() < 800);
    // The selection rectangle takes it, too.
    e.select([]);
    send(&mut e, &mut doc, &image, Event::Down(pointer(5.0, 5.0)));
    send(&mut e, &mut doc, &image, Event::Up(pointer(70.0, 70.0)));
    assert!(e.selection().contains(&id));
    edit::translate(&mut doc, &[id], f64::NAN, 0.0).unwrap_err();
    doc.undo();
    assert_eq!(corners(&doc)[0], pt(29.5, 39.5));
}
