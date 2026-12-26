use crate::common::*;
use std::collections::HashMap;
use viewer_roi::{Roi, Shape, Spacing};
use viewer_roi_tools::grow::{Criterion, Field, Options, grow};
use viewer_roi_tools::morphology::Operation;
use viewer_roi_tools::*;

const TOOLS: [Tool; 17] = [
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

/// A random gesture or command. The document may change once, or not at all.
fn step(rng: &mut Rng, doc: &mut Document, editor: &mut Editor, images: &[ImageInfo]) {
    let info = &images[rng.below(images.len())];
    let scale = [1.0, 4.0][rng.below(2)];
    let view = View {
        image: info,
        scale: [scale; 2],
    };
    let here: Vec<_> = doc.rois(info.key).map(|(id, _)| id).collect();
    let some: Vec<_> = here.iter().copied().filter(|_| rng.chance(0.3)).collect();
    let modifiers = Modifiers {
        shift: rng.chance(0.2),
        alt: rng.chance(0.2),
        command: rng.chance(0.1),
    };
    // Points and outlines of existing ROIs are the interesting places to click.
    let mut at = rng.point(0.0, 63.0);
    if rng.chance(0.6)
        && let Some(roi) = here.get(rng.below(here.len().max(1)))
    {
        let handles = doc.get(*roi).unwrap().shape.handles();
        if !handles.is_empty() {
            at = handles[rng.below(handles.len())];
        }
    }
    let pointer = |at| Pointer { at, modifiers };
    match rng.below(24) {
        0 => drop(edit::translate(doc, &some, rng.range(-3.0, 3.0), 1.0)),
        1 => drop(edit::remove(doc, &some)),
        2 => {
            let map = Affine::scaling(pt(30.0, 30.0), rng.range(-1.5, 1.5), 1.25);
            drop(edit::transform(doc, info, &some, &map));
        }
        3 => drop(edit::to_brush(doc, info, &some)),
        4 => {
            let op = [
                Operation::Erode,
                Operation::Dilate,
                Operation::Open,
                Operation::Close,
            ];
            let brushes: Vec<_> = here
                .iter()
                .copied()
                .filter(|id| matches!(doc.get(*id).unwrap().shape, Shape::Brush(_)))
                .collect();
            let r = Radius::Millimetres(rng.range(0.0, 2.0));
            drop(edit::morphology(doc, info, &brushes, op[rng.below(4)], r));
        }
        5 => {
            if let Ok(copied) = Clipboard::copy(doc, info, &some) {
                copied.paste(doc, images, Placement::SamePixels);
            }
        }
        6 => {
            if let Some(&id) = here.get(rng.below(here.len().max(1))) {
                let roi = Roi {
                    locked: rng.chance(0.3),
                    name: format!("ROI {}", rng.below(5)),
                    ..Roi::clone(doc.get(id).unwrap())
                };
                doc.apply([Change::Replace { id, roi }]).unwrap();
            }
        }
        7 => {
            let values: Vec<f32> = (0..64 * 64 * 3).map(|_| rng.below(3) as f32).collect();
            let options = Options::new(Criterion::AroundSeed {
                below: 1.0,
                above: 0.0,
            });
            let field = Field::new([64, 64, 3], &values).unwrap();
            let region = grow(field, [9, 9, 1], &options, &mut |_| {
                std::ops::ControlFlow::Continue(())
            });
            let keys: Vec<_> = images.iter().map(|i| i.key).collect();
            edit::add_region(doc, &region.unwrap(), &keys, &Style::default()).unwrap();
        }
        8 => {
            let shapes = all_shapes(rng);
            let roi = Roi::new(shapes[rng.below(shapes.len())].clone());
            // Second change of the same ROI inside one step.
            let id = doc
                .apply([Change::Add {
                    image: info.key,
                    roi,
                }])
                .unwrap()
                .added[0];
            let other = Roi::new(shapes[0].clone());
            doc.apply([Change::Replace { id, roi: other }, Change::Remove { id }])
                .unwrap();
        }
        _ => {
            editor.set_tool(if rng.chance(0.4) {
                Tool::Select
            } else {
                TOOLS[rng.below(16)]
            });
            editor.handle(doc, view, Event::Down(pointer(at)));
            for _ in 0..rng.below(6) {
                editor.handle(doc, view, Event::Move(pointer(rng.point(0.0, 63.0))));
            }
            editor.handle(doc, view, Event::Up(pointer(rng.point(0.0, 63.0))));
            for _ in 0..rng.below(5) {
                let p = pointer(rng.point(0.0, 63.0));
                if editor.is_active() {
                    editor.handle(doc, view, Event::Down(p));
                    editor.handle(doc, view, Event::Up(p));
                }
            }
            if editor.is_active() {
                editor.handle(doc, view, Event::DoubleClick(pointer(at)));
            } else if rng.chance(0.2) {
                editor.handle(doc, view, Event::Delete);
            }
            editor.handle(doc, view, Event::Escape);
        }
    }
}

fn images() -> Vec<ImageInfo> {
    let spacing = Spacing::millimetres(0.5, 0.8).unwrap();
    (0..3).map(|k| image(k, 64, 64, spacing)).collect()
}

#[test]
fn random_edits_undo_and_redo_exactly() {
    let mut kinds = HashMap::<std::mem::Discriminant<Shape>, usize>::new();
    for seed in 1..=20 {
        let mut rng = Rng::new(seed);
        let images = images();
        let mut doc = Document::new(Limits {
            steps: usize::MAX,
            bytes: usize::MAX,
        });
        doc.load(ImageKey(0), all_shapes(&mut rng).into_iter().map(Roi::new));
        let mut editor = Editor::default();
        // The state after each step.
        let mut states = vec![state(&doc)];
        for _ in 0..300 {
            step(&mut rng, &mut doc, &mut editor, &images);
            let steps = doc.steps().0;
            // Case 8 makes two steps; the state between them is not known here.
            let now = state(&doc);
            while states.len() <= steps {
                states.push(now.clone());
            }
            assert_eq!(states[steps], now);
        }
        for (_, _, roi) in states.iter().flatten() {
            *kinds.entry(std::mem::discriminant(&roi.shape)).or_default() += 1;
        }
        let steps = doc.steps().0;
        assert!(steps > 100, "only {steps} steps");
        let end = state(&doc);
        while doc.undo() {
            // Bytes only move from one side to the other.
            assert_eq!(doc.steps().0 + doc.steps().1, steps);
        }
        assert_eq!(state(&doc), states[0], "undo, seed {seed}");
        while doc.redo() {}
        assert_eq!(state(&doc), end, "redo, seed {seed}");
        // A walk back and forth.
        for _ in 0..200 {
            if rng.chance(0.5) {
                doc.undo()
            } else {
                doc.redo()
            };
        }
        while doc.redo() {}
        assert_eq!(state(&doc), end);
    }
    assert_eq!(kinds.len(), 14, "every kind of ROI was used");
}

#[test]
fn memory_stays_in_the_limit_and_the_rest_still_undoes() {
    for seed in 60..70 {
        let mut rng = Rng::new(seed);
        let images = images();
        let limits = Limits {
            steps: 40,
            bytes: 40_000,
        };
        let mut doc = Document::new(limits);
        let mut editor = Editor::default();
        let mut by_revision = HashMap::new();
        by_revision.insert(doc.revision(), state(&doc));
        let mut order = vec![doc.revision()];
        for _ in 0..300 {
            let before = doc.revision();
            step(&mut rng, &mut doc, &mut editor, &images);
            // A command that makes two steps leaves a gap that is not checked.
            for r in before + 1..=doc.revision() {
                order.push(r);
            }
            by_revision.insert(doc.revision(), state(&doc));
            assert!(doc.history_bytes() <= limits.bytes && doc.steps().0 <= limits.steps);
        }
        let end = state(&doc);
        let mut at = order.len() - 1;
        while doc.undo() {
            at -= 1;
            if let Some(expected) = by_revision.get(&order[at]) {
                assert_eq!(&state(&doc), expected);
            }
        }
        assert!(at < order.len() - 1);
        while doc.redo() {}
        assert_eq!(state(&doc), end);
        assert!(doc.history_bytes() <= limits.bytes);
    }
}

#[test]
fn a_step_larger_than_the_limit_is_reported() {
    let mut doc = Document::new(Limits {
        steps: 10,
        bytes: 2_000,
    });
    let add = |shape| Change::Add {
        image: KEY,
        roi: Roi::new(shape),
    };
    assert!(
        doc.apply([add(Shape::Point(pt(1.0, 1.0)))])
            .unwrap()
            .undoable
    );
    let mask = viewer_roi::Mask::new(0, 0, 100, 100, vec![1; 10_000]).unwrap();
    assert!(!doc.apply([add(Shape::Brush(mask))]).unwrap().undoable);
    assert_eq!((doc.steps(), doc.history_bytes()), ((0, 0), 0));
    assert_eq!(state(&doc).len(), 2);
}

#[test]
fn a_failed_command_changes_nothing() {
    let mut doc = Document::default();
    let ids = doc.load(KEY, [Roi::new(Shape::Point(pt(1.0, 1.0)))]);
    let (before, revision) = (state(&doc), doc.revision());
    let new = || Roi::new(Shape::Point(pt(2.0, 2.0)));
    let error = doc.apply([
        Change::Add {
            image: ImageKey(9),
            roi: new(),
        },
        Change::Replace {
            id: ids[0],
            roi: new(),
        },
        Change::Remove { id: ids[0] },
        Change::Remove { id: ids[0] },
    ]);
    assert_eq!(error, Err(Refusal::NoSuchRoi));
    assert_eq!(
        (state(&doc), doc.revision(), doc.steps()),
        (before, revision, (0, 0))
    );
    // An edit after undo drops what could be redone.
    doc.apply([Change::Remove { id: ids[0] }]).unwrap();
    assert!(doc.undo());
    assert_eq!(doc.steps(), (0, 1));
    doc.apply([Change::Replace {
        id: ids[0],
        roi: new(),
    }])
    .unwrap();
    assert_eq!(doc.steps(), (1, 0));
    assert!(!doc.redo());
    // The same again is no step.
    doc.apply([Change::Replace {
        id: ids[0],
        roi: new(),
    }])
    .unwrap();
    assert_eq!(doc.steps(), (1, 0));
}
