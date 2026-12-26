use crate::common::*;
use viewer_roi::{Flip, Mask, Roi, Shape, Spacing};
use viewer_roi_tools::morphology::Operation;
use viewer_roi_tools::*;
use viewer_types::PlaneGeometry;

const ODD: [f64; 14] = [
    0.0,
    -0.0,
    0.5,
    -0.5,
    1e-300,
    1e7,
    -1e7,
    1e10,
    -1e10,
    1e300,
    f64::MAX,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
];

fn odd(rng: &mut Rng) -> f64 {
    if rng.chance(0.5) {
        ODD[rng.below(ODD.len())]
    } else {
        rng.range(-5.0, 70.0)
    }
}

fn odd_shapes(rng: &mut Rng) -> Vec<Shape> {
    let mut p = |_: usize| pt(odd(rng), odd(rng));
    let mut shapes = vec![
        Shape::Length { a: p(0), b: p(0) },
        Shape::Arrow {
            head: p(0),
            tail: p(0),
        },
        Shape::Angle {
            a: p(0),
            vertex: p(0),
            b: p(0),
        },
        Shape::Cobb {
            first: [p(0), p(0)],
            second: [p(0), p(0)],
        },
        Shape::Axis([p(0), p(0), p(0), p(0)]),
        Shape::Perpendicular {
            line: [p(0), p(0)],
            ends: [p(0), p(0)],
            aspect: p(0).x,
        },
        Shape::Rect { a: p(0), b: p(0) },
        Shape::Oval {
            center: p(0),
            rx: p(0).x,
            ry: p(0).y,
        },
        Shape::Point(p(0)),
        Shape::Text {
            at: p(0),
            text: String::new(),
        },
        Shape::Brush(Mask::empty()),
    ];
    for (x, y) in [(i32::MAX, i32::MIN), (i32::MIN, i32::MAX), (-1, 62)] {
        shapes.push(Shape::Brush(Mask::new(x, y, 3, 3, vec![1; 9]).unwrap()));
        shapes.push(Shape::Brush(Mask::new(x, y, 0, 3, vec![]).unwrap()));
        shapes.push(Shape::Brush(Mask::new(x, y, 3, 1, vec![0; 3]).unwrap()));
    }
    for n in 0..5 {
        shapes.push(Shape::ClosedPolygon((0..n).map(&mut p).collect()));
        shapes.push(Shape::OpenPolygon((0..n).map(&mut p).collect()));
        shapes.push(Shape::Pencil(vec![p(0); n]));
    }
    shapes
}

fn images(rng: &mut Rng) -> Vec<ImageInfo> {
    let plane = PlaneGeometry {
        origin: [0.0; 3],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 0.5,
        row_spacing: 1.5,
    };
    let broken = PlaneGeometry {
        origin: [odd(rng); 3],
        col_spacing: odd(rng),
        ..plane
    };
    let raised = PlaneGeometry {
        origin: [3.0, 1.0, 9.0],
        ..plane
    };
    let mut out = vec![
        on_plane(0, 64, 64, plane),
        on_plane(1, 64, 64, raised),
        image(2, 64, 64, Spacing::PIXELS),
        image(3, 0, 0, Spacing::PIXELS),
    ];
    out[2].plane = Some(broken);
    out
}

#[test]
fn commands_on_odd_shapes_do_not_panic() {
    for seed in 0..60 {
        let mut rng = Rng::new(seed + 500);
        let images = images(&mut rng);
        let mut doc = Document::default();
        let ids = doc.load(ImageKey(0), odd_shapes(&mut rng).into_iter().map(Roi::new));
        let info = &images[0];
        propagate(&mut doc, info, &ids, &images).unwrap();
        let copied = Clipboard::copy(&doc, info, &ids).unwrap();
        copied.paste(&mut doc, &images, Placement::SamePixels);
        for &id in &ids {
            let one = &[id];
            let (a, b) = (odd(&mut rng), odd(&mut rng));
            let at = pt(a, b);
            // One by one, so that a refusal does not hide the others.
            let _ = edit::translate(&mut doc, one, a, b);
            let _ = edit::transform(&mut doc, info, one, &Affine::scaling(at, b, a));
            let turned = Affine {
                m: [[0.6, -0.8], [0.8, 0.6]],
                t: [a, 1.0],
            };
            let _ = edit::transform(&mut doc, info, one, &turned);
            let _ = edit::insert_point(&mut doc, id, rng.below(6), at);
            let _ = edit::move_handle(&mut doc, id, rng.below(6), at);
            let _ = edit::remove_point(&mut doc, id, rng.below(6));
            let _ = edit::fill_holes(&mut doc, one);
            for op in [
                Operation::Erode,
                Operation::Dilate,
                Operation::Open,
                Operation::Close,
            ] {
                let _ = edit::morphology(&mut doc, info, one, op, Radius::Millimetres(a));
                let _ = edit::morphology(&mut doc, info, one, op, Radius::Pixels(b));
            }
            let _ = edit::flip(&mut doc, one, Flip::Horizontal);
            let _ = edit::flip(&mut doc, one, Flip::Vertical);
            let _ = edit::to_brush(&mut doc, info, one);
            let _ = edit::to_polygon(&mut doc, one);
        }
        while doc.undo() {}
        while doc.redo() {}
    }
}

#[test]
fn random_events_never_panic_or_store_bad_values() {
    let tools = [
        Tool::Select,
        Tool::Length,
        Tool::Arrow,
        Tool::Angle,
        Tool::Cobb,
        Tool::Axis,
        Tool::Perpendicular,
        Tool::Rect,
        Tool::Oval,
        Tool::ClosedPolygon,
        Tool::OpenPolygon,
        Tool::Pencil,
        Tool::Point,
        Tool::Text,
        Tool::Brush,
        Tool::Eraser,
        Tool::Repulsor,
    ];
    for seed in 0..40 {
        let mut rng = Rng::new(seed + 9000);
        let images = images(&mut rng);
        let mut doc = Document::default();
        let mut editor = Editor::default();
        // Every second run starts with odd ROIs.
        if seed % 2 == 0 {
            // The smooth outline of a very large polygon has a million points, which is only
            // slow here. The commands above cover it.
            let large = |v: f64| v.is_finite() && v.abs() > 1e6;
            let quick = |shape: &Shape| !shape.handles().iter().any(|p| large(p.x) || large(p.y));
            let shapes = odd_shapes(&mut rng).into_iter().filter(quick);
            doc.load(ImageKey(0), shapes.map(Roi::new));
        }
        for _ in 0..600 {
            if rng.chance(0.05) {
                editor.set_tool(tools[rng.below(tools.len())]);
                editor.settings.brush = Radius::Pixels(odd(&mut rng));
                editor.settings.hit_radius = odd(&mut rng);
            }
            let info = &images[if rng.chance(0.9) {
                0
            } else {
                rng.below(images.len())
            }];
            let mut scale = [2.0; 2];
            if rng.chance(0.03) {
                scale = [odd(&mut rng), odd(&mut rng)];
            }
            let p = Pointer {
                at: match rng.chance(0.1) {
                    true => pt(odd(&mut rng), odd(&mut rng)),
                    false => rng.point(-5.0, 70.0),
                },
                modifiers: Modifiers {
                    shift: rng.chance(0.3),
                    alt: rng.chance(0.3),
                    command: rng.chance(0.3),
                },
            };
            let event = match rng.below(20) {
                0..=5 => Event::Down(p),
                6..=11 => Event::Move(p),
                12..=15 => Event::Up(p),
                16 => Event::DoubleClick(p),
                17 => Event::Delete,
                18 => Event::Finish,
                _ => Event::Escape,
            };
            let revision = doc.revision();
            let result = editor.handle(&mut doc, View { image: info, scale }, event);
            let changed = matches!(result, Outcome::Applied(_));
            assert_eq!(doc.revision() != revision, changed, "{event:?} {result:?}");
            if rng.chance(0.1) {
                editor
                    .shown(&doc, info.key)
                    .for_each(|s| drop(s.roi.outline()));
            }
            if rng.chance(0.03) {
                editor.undo(&mut doc);
            }
            if seed % 2 == 1 {
                let good = |roi: &Roi| roi.shape.handles().iter().all(|p| p.is_finite());
                assert!(state(&doc).iter().all(|(_, _, roi)| good(roi)));
            }
        }
    }
}
