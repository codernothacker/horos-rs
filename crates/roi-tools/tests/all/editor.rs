use crate::common::*;
use viewer_roi::{Flip, Hit, Mask, Point, Roi, Shape, Spacing};
use viewer_roi_tools::*;

struct Bench {
    doc: Document,
    editor: Editor,
    image: ImageInfo,
    scale: f64,
    modifiers: Modifiers,
}

const SHIFT: Modifiers = Modifiers {
    shift: true,
    alt: false,
    command: false,
};
const ALT: Modifiers = Modifiers {
    shift: false,
    alt: true,
    command: false,
};
const COMMAND: Modifiers = Modifiers {
    shift: false,
    alt: false,
    command: true,
};

impl Bench {
    fn new(tool: Tool) -> Self {
        let mut editor = Editor::default();
        editor.set_tool(tool);
        Bench {
            doc: Document::default(),
            editor,
            image: image(1, 100, 100, Spacing::PIXELS),
            scale: 4.0,
            modifiers: Modifiers::default(),
        }
    }

    /// With ROIs, and the select tool.
    fn with(shapes: impl IntoIterator<Item = Shape>) -> (Self, Vec<RoiId>) {
        let mut b = Bench::new(Tool::Select);
        let rois = shapes.into_iter().map(|s| Roi {
            smooth: Some(false),
            ..Roi::new(s)
        });
        let ids = b.doc.load(KEY, rois);
        (b, ids)
    }

    fn send(&mut self, event: Event) -> Outcome {
        let view = View {
            image: &self.image,
            scale: [self.scale; 2],
        };
        self.editor.handle(&mut self.doc, view, event)
    }

    fn at(&self, x: f64, y: f64) -> Pointer {
        Pointer {
            at: pt(x, y),
            modifiers: self.modifiers,
        }
    }

    fn down(&mut self, x: f64, y: f64) -> Outcome {
        self.send(Event::Down(self.at(x, y)))
    }

    fn move_to(&mut self, x: f64, y: f64) -> Outcome {
        self.send(Event::Move(self.at(x, y)))
    }

    fn up(&mut self, x: f64, y: f64) -> Outcome {
        self.send(Event::Up(self.at(x, y)))
    }

    fn click(&mut self, x: f64, y: f64) -> Outcome {
        self.down(x, y);
        self.up(x, y)
    }

    fn drag(&mut self, from: (f64, f64), to: (f64, f64)) -> Outcome {
        self.down(from.0, from.1);
        self.move_to((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        self.up(to.0, to.1)
    }

    fn shapes(&self) -> Vec<Shape> {
        self.doc.rois(KEY).map(|(_, r)| r.shape.clone()).collect()
    }

    fn only(&self) -> Shape {
        let shapes = self.shapes();
        assert_eq!(shapes.len(), 1);
        shapes[0].clone()
    }
}

fn applied(outcome: Outcome) -> Vec<RoiId> {
    match outcome {
        Outcome::Applied(a) => a.added,
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_dragged_kind() {
    let (a, b) = (pt(10.0, 20.0), pt(30.0, 26.0));
    let cases = [
        (Tool::Length, Shape::Length { a, b }),
        (Tool::Arrow, Shape::Arrow { head: a, tail: b }),
        (Tool::Rect, Shape::Rect { a, b }),
        (
            Tool::Oval,
            Shape::Oval {
                center: a,
                rx: 20.0,
                ry: 6.0,
            },
        ),
        (Tool::Point, Shape::Point(b)),
        (
            Tool::Text,
            Shape::Text {
                at: b,
                text: "T".into(),
            },
        ),
        (Tool::Pencil, Shape::Pencil(vec![a, pt(20.0, 23.0), b])),
        // 20 to the right and 6 down: across it is 20 down and 6 to the left.
        (
            Tool::Perpendicular,
            Shape::Perpendicular {
                line: [a, b],
                ends: [
                    pt(10.0 + 4.0 - 2.4, 20.0 + 1.2 + 8.0),
                    pt(10.0 + 8.0 - 2.4, 20.0 + 2.4 + 8.0),
                ],
                aspect: 1.0,
            },
        ),
    ];
    for (tool, expected) in cases {
        let mut t = Bench::new(tool);
        t.editor.settings.text = "T".into();
        t.editor.settings.style.name = "new".into();
        assert_eq!(t.down(a.x, a.y), Outcome::Preview);
        assert_eq!(t.move_to(20.0, 23.0), Outcome::Preview);
        // Nothing is stored yet, but the new ROI is shown.
        assert_eq!(
            (t.doc.revision(), t.editor.shown(&t.doc, KEY).count()),
            (0, 1)
        );
        assert_eq!(t.editor.shown(&t.doc, ImageKey(2)).count(), 0);
        let ids = applied(t.up(b.x, b.y));
        assert_eq!(t.only(), expected);
        assert_eq!(t.doc.get(ids[0]).unwrap().name, "new");
        assert_eq!(
            t.editor.selection().iter().copied().collect::<Vec<_>>(),
            ids
        );
        assert_eq!((t.doc.steps().0, t.editor.is_active()), (1, false));
        // Escape during the drag, beside what is there.
        t.down(a.x, a.y + 40.0);
        t.move_to(b.x, b.y + 40.0);
        assert_eq!(t.send(Event::Escape), Outcome::Cancelled);
        assert_eq!(t.up(b.x, b.y + 40.0), Outcome::Ignored);
        assert_eq!(
            (t.shapes().len(), t.editor.shown(&t.doc, KEY).count()),
            (1, 1)
        );
        // A click without a drag makes nothing, except for a point, text and perpendiculars.
        let made = matches!(t.click(a.x, a.y + 40.0), Outcome::Applied(_));
        let by_click = [Tool::Point, Tool::Text, Tool::Perpendicular];
        assert_eq!(made, by_click.contains(&tool), "{tool:?}");
    }
}

#[test]
fn every_clicked_kind() {
    let p = [
        pt(10.0, 10.0),
        pt(30.0, 10.0),
        pt(30.0, 40.0),
        pt(5.0, 45.0),
    ];
    let angle = Shape::Angle {
        a: p[0],
        vertex: p[1],
        b: p[2],
    };
    let cobb = Shape::Cobb {
        first: [p[0], p[1]],
        second: [p[2], p[3]],
    };
    for (tool, n, expected) in [
        (Tool::Angle, 3, angle),
        (Tool::Cobb, 4, cobb),
        (Tool::Axis, 4, Shape::Axis(p)),
    ] {
        let mut t = Bench::new(tool);
        for q in &p[..n - 1] {
            assert_eq!(t.click(q.x, q.y), Outcome::Preview);
            assert_eq!(t.move_to(q.x + 1.0, q.y + 9.0), Outcome::Preview);
        }
        // The last point can still be dragged.
        t.down(50.0, 50.0);
        applied(t.up(p[n - 1].x, p[n - 1].y));
        assert_eq!(t.only(), expected);
    }

    // The ways to end a polygon.
    type End = fn(&mut Bench) -> Outcome;
    let ends: [(End, bool); 5] = [
        (|t| t.down(5.0, 45.0), false),
        (|t| t.send(Event::Finish), false),
        // Down and up of both clicks come first, a little apart.
        (
            |t| {
                t.click(6.0, 45.0);
                t.send(Event::DoubleClick(t.at(6.0, 45.0)))
            },
            false,
        ),
        // Or the double click takes the place of the second press.
        (|t| t.send(Event::DoubleClick(t.at(5.0, 45.0))), false),
        (|t| t.down(10.5, 10.5), true),
    ];
    for (tool, closed) in [(Tool::ClosedPolygon, true), (Tool::OpenPolygon, false)] {
        for (end, by_first) in ends {
            if by_first && !closed {
                continue;
            }
            let mut t = Bench::new(tool);
            p.iter().for_each(|q| drop(t.click(q.x, q.y)));
            assert_eq!(applied(end(&mut t)).len(), 1);
            let points = p.to_vec();
            let expected = match closed {
                true => Shape::ClosedPolygon(points),
                false => Shape::OpenPolygon(points),
            };
            assert_eq!(t.only(), expected);
            // What is left of the double click starts nothing.
            assert_eq!(t.up(5.0, 45.0), Outcome::Ignored);
            assert_eq!(
                t.send(Event::DoubleClick(t.at(5.0, 45.0))),
                Outcome::Ignored
            );
            assert_eq!(t.shapes().len(), 1);
        }
    }
}

#[test]
fn an_unfinished_polygon() {
    let mut t = Bench::new(Tool::ClosedPolygon);
    t.click(10.0, 10.0);
    t.click(20.0, 10.0);
    assert_eq!(
        t.send(Event::Finish),
        Outcome::Refused(Refusal::TooFewPoints)
    );
    t.click(50.0, 50.0);
    // Takes back the last point, and the drawing goes on.
    assert_eq!(t.send(Event::Delete), Outcome::Preview);
    // Another image is under the pointer meanwhile.
    t.image.key = ImageKey(2);
    assert_eq!(t.down(1.0, 1.0), Outcome::Refused(Refusal::OtherImage));
    assert_eq!(t.move_to(1.0, 1.0), Outcome::Ignored);
    t.image.key = KEY;
    t.click(20.0, 20.0);
    applied(t.send(Event::Finish));
    let expected = [pt(10.0, 10.0), pt(20.0, 10.0), pt(20.0, 20.0)];
    assert_eq!(t.only(), Shape::ClosedPolygon(expected.to_vec()));
    // Undo gives up the drawing before it takes back a step.
    t.click(1.0, 1.0);
    assert!(t.editor.undo(&mut t.doc));
    assert_eq!((t.shapes().len(), t.editor.is_active()), (1, false));
    assert!(t.editor.undo(&mut t.doc));
    assert_eq!(t.shapes().len(), 0);
    t.click(1.0, 1.0);
    assert_eq!(t.send(Event::Delete), Outcome::Cancelled);
}

#[test]
fn modifiers_work_in_the_patient() {
    // Rows are twice as far apart as columns.
    let spacing = Spacing::millimetres(1.0, 2.0).unwrap();
    let draw = |tool, modifiers, to: (f64, f64)| {
        let mut t = Bench::new(tool);
        t.image.spacing = spacing;
        t.modifiers = modifiers;
        // Alt at the press belongs to the viewer.
        t.modifiers.alt = false;
        t.down(40.0, 40.0);
        t.modifiers = modifiers;
        t.move_to(44.0, 41.0);
        applied(t.up(to.0, to.1));
        t.only()
    };
    let c = pt(40.0, 40.0);
    // 10 mm across, 6 mm down.
    let to = (50.0, 43.0);
    assert_eq!(
        draw(Tool::Rect, SHIFT, to),
        Shape::Rect {
            a: c,
            b: pt(50.0, 45.0)
        }
    );
    assert_eq!(
        draw(Tool::Oval, SHIFT, to),
        Shape::Oval {
            center: c,
            rx: 10.0,
            ry: 5.0
        }
    );
    assert_eq!(
        draw(Tool::Rect, ALT, to),
        Shape::Rect {
            a: pt(30.0, 37.0),
            b: pt(50.0, 43.0)
        }
    );
    let corner = Shape::Oval {
        center: pt(45.0, 41.5),
        rx: 5.0,
        ry: 1.5,
    };
    assert_eq!(draw(Tool::Oval, ALT, to), corner);
    // Lines: the projection on the nearest of eight directions.
    for (to, end) in [
        ((50.0, 41.0), (50.0, 40.0)),
        ((41.0, 50.0), (40.0, 50.0)),
        ((50.0, 46.0), (51.0, 45.5)),
        ((30.0, 46.0), (29.0, 45.5)),
        ((30.0, 34.0), (29.0, 34.5)),
    ] {
        let Shape::Length { b, .. } = draw(Tool::Length, SHIFT, to) else {
            panic!()
        };
        assert!(
            (b.x - end.0).abs() < 1e-9 && (b.y - end.1).abs() < 1e-9,
            "{to:?} {b:?}"
        );
    }
}

#[test]
fn hit_distance_is_in_screen_units() {
    let rect = Shape::Rect {
        a: pt(20.0, 20.0),
        b: pt(60.0, 60.0),
    };
    let (mut t, ids) = Bench::with([rect]);
    t.editor.select(ids.clone());
    // The same 5 and 7 screen units at every zoom; the reach is 6.
    for scale in [0.25, 1.0, 4.0, 40.0] {
        let image = &t.image;
        let view = View {
            image,
            scale: [scale; 2],
        };
        let hit = |d: f64| t.editor.hit(&t.doc, view, pt(20.0 - d / scale, 20.0));
        assert_eq!(hit(5.0), Some((ids[0], Hit::Handle(0))), "{scale}");
        assert_eq!(hit(7.0), None, "{scale}");
    }
    // Pixels that are twice as high on the screen.
    let view = View {
        image: &t.image,
        scale: [2.0, 4.0],
    };
    let hit = |x, y| t.editor.hit(&t.doc, view, pt(x, y)).is_some();
    assert_eq!((hit(17.5, 40.0), hit(40.0, 17.5)), (true, false));
}

#[test]
fn select_move_and_marquee() {
    let square = |x: f64| Shape::Rect {
        a: pt(x, 10.0),
        b: pt(x + 10.0, 20.0),
    };
    let (mut t, ids) = Bench::with([square(10.0), square(30.0), square(50.0)]);
    let selected = |t: &Bench| t.editor.selection().iter().copied().collect::<Vec<_>>();
    assert_eq!(t.click(15.0, 15.0), Outcome::Selection);
    assert_eq!(selected(&t), [ids[0]]);
    t.modifiers = SHIFT;
    t.click(35.0, 15.0);
    assert_eq!(selected(&t), ids[..2]);
    t.click(15.0, 15.0);
    assert_eq!(selected(&t), ids[1..2]);
    t.click(15.0, 15.0);
    t.modifiers = Modifiers::default();
    // A small movement is a click. Both are selected and move together, as one step.
    t.down(15.0, 15.0);
    assert_eq!(t.move_to(15.5, 15.0), Outcome::Ignored);
    t.move_to(18.0, 19.0);
    let shown = t
        .editor
        .shown(&t.doc, KEY)
        .nth(1)
        .unwrap()
        .roi
        .shape
        .clone();
    assert_eq!(
        shown,
        Shape::Rect {
            a: pt(33.0, 14.0),
            b: pt(43.0, 24.0)
        }
    );
    assert_eq!(t.shapes()[1], square(30.0));
    applied(t.up(18.0, 19.0));
    assert_eq!(t.shapes()[1], shown);
    assert_eq!((t.shapes()[2].clone(), t.doc.steps().0), (square(50.0), 1));
    t.editor.undo(&mut t.doc);
    assert_eq!(t.shapes(), [square(10.0), square(30.0), square(50.0)]);
    // A click on one of several selects only that one.
    t.click(15.0, 15.0);
    assert_eq!(selected(&t), ids[..1]);
    // Along one axis.
    t.modifiers = SHIFT;
    t.send(Event::Escape);
    t.drag((55.0, 15.0), (65.0, 17.0));
    assert_eq!(t.shapes()[2], square(60.0));
    // The rectangle takes what is entirely inside.
    t.modifiers = Modifiers::default();
    t.down(5.0, 5.0);
    t.move_to(45.0, 30.0);
    assert_eq!(
        t.editor.selection_frame(KEY),
        Some([pt(5.0, 5.0), pt(45.0, 30.0)])
    );
    t.up(65.0, 30.0);
    assert_eq!(selected(&t), ids[..2]);
    assert_eq!(t.click(5.0, 90.0), Outcome::Selection);
    assert!(selected(&t).is_empty());
    assert_eq!(
        t.send(Event::DoubleClick(t.at(15.0, 15.0))),
        Outcome::Open(ids[0])
    );
}

#[test]
fn handles_points_and_locks() {
    let square = [
        pt(10.0, 10.0),
        pt(30.0, 10.0),
        pt(30.0, 30.0),
        pt(10.0, 30.0),
    ];
    let (mut t, ids) = Bench::with([Shape::ClosedPolygon(square.to_vec())]);
    t.editor.select(ids.clone());
    let points = |t: &Bench| match t.only() {
        Shape::ClosedPolygon(p) => p,
        other => panic!("{other:?}"),
    };
    // The handle keeps its distance to the pointer.
    applied(t.drag((31.0, 11.0), (36.0, 6.0)));
    assert_eq!(points(&t)[1], pt(35.0, 5.0));
    t.editor.undo(&mut t.doc);
    // Add a point on an edge and drag it in the same step.
    t.modifiers = ALT;
    applied(t.drag((30.0, 20.0), (40.0, 20.0)));
    assert_eq!(points(&t)[2], pt(40.0, 20.0));
    assert_eq!((points(&t).len(), t.doc.steps().0), (5, 1));
    // The new point is the active one.
    assert_eq!(t.editor.active_point(&t.doc), Some((ids[0], 2)));
    applied(t.send(Event::Delete));
    assert_eq!(points(&t), square);
    // Alt and click removes a point, down to a triangle.
    applied(t.down(10.0, 10.0));
    assert_eq!(t.down(30.0, 10.0), Outcome::Refused(Refusal::TooFewPoints));
    assert_eq!(points(&t), square[1..]);
    t.modifiers = Modifiers::default();
    // A point that was clicked is not removed from an outline that changed since.
    t.click(30.0, 10.0);
    assert!(t.editor.active_point(&t.doc).is_some());
    t.doc.undo();
    assert_eq!(t.editor.active_point(&t.doc), None);

    let roi = Roi {
        locked: true,
        ..Roi::clone(t.doc.get(ids[0]).unwrap())
    };
    t.doc.apply([Change::Replace { id: ids[0], roi }]).unwrap();
    let before = state(&t.doc);
    let locked = Outcome::Refused(Refusal::Locked);
    assert_eq!(t.down(10.0, 10.0), locked);
    assert_eq!(t.drag((20.0, 20.0), (40.0, 40.0)), locked);
    assert_eq!(t.send(Event::Delete), locked);
    assert_eq!(
        edit::translate(&mut t.doc, &ids, 1.0, 1.0),
        Err(Refusal::Locked)
    );
    assert_eq!(state(&t.doc), before);
    let roi = Roi {
        selectable: false,
        ..before[0].2.clone()
    };
    t.doc.apply([Change::Replace { id: ids[0], roi }]).unwrap();
    t.click(20.0, 20.0);
    assert!(t.editor.selection().is_empty());
}

#[test]
fn delete_takes_the_selection_on_all_images_in_one_step() {
    let rect = |x| Shape::Rect {
        a: pt(x, 10.0),
        b: pt(x + 5.0, 30.0),
    };
    let (mut t, mut ids) = Bench::with([rect(10.0), rect(20.0)]);
    for (key, locked) in [(2, false), (3, true)] {
        let roi = Roi {
            locked,
            ..Roi::new(rect(30.0))
        };
        ids.extend(t.doc.load(ImageKey(key), [roi]));
    }
    let left = |t: &Bench| -> Vec<bool> { ids.iter().map(|i| t.doc.get(*i).is_some()).collect() };
    // Of the first image one, and all of the others.
    t.editor.select(ids[1..].to_vec());
    applied(t.send(Event::Delete));
    assert_eq!(left(&t), [true, false, false, true]);
    assert_eq!(t.doc.steps(), (1, 0));
    assert!(t.editor.undo(&mut t.doc));
    assert_eq!(left(&t), [true; 4]);
    // The image under the pointer need not be among them.
    t.editor.select([ids[2]]);
    applied(t.send(Event::Delete));
    assert_eq!(left(&t), [true, true, false, true]);
    // Only locked ones are left.
    t.editor.select([ids[3]]);
    assert_eq!(t.send(Event::Delete), Outcome::Refused(Refusal::Locked));
}

#[test]
fn a_change_from_elsewhere_ends_a_drag() {
    let (mut t, ids) = Bench::with([Shape::Rect {
        a: pt(10.0, 10.0),
        b: pt(30.0, 30.0),
    }]);
    t.down(20.0, 20.0);
    t.move_to(30.0, 30.0);
    edit::translate(&mut t.doc, &ids, 1.0, 0.0).unwrap();
    assert_eq!(t.up(40.0, 40.0), Outcome::Refused(Refusal::Changed));
    t.down(20.0, 20.0);
    t.move_to(30.0, 30.0);
    edit::remove(&mut t.doc, &ids).unwrap();
    assert_eq!(t.up(40.0, 40.0), Outcome::Refused(Refusal::NoSuchRoi));
    // An edit that leaves nothing is refused.
    t.doc.undo();
    t.editor.select(ids.clone());
    let before = state(&t.doc);
    assert_eq!(
        t.drag((11.0, 10.0), (31.0, 10.0)),
        Outcome::Refused(Refusal::TooSmall)
    );
    assert_eq!(state(&t.doc), before);
}

/// Pixels whose centre is within `radii` of the segment, by dense sampling.
fn swept(a: Point, b: Point, (rx, ry): (f64, f64)) -> impl Fn((i64, i64)) -> bool {
    move |(c, r)| {
        (0..=20_000).any(|i| {
            let t = f64::from(i) / 20_000.0;
            let x = (c as f64 - a.x - (b.x - a.x) * t) / rx;
            let y = (r as f64 - a.y - (b.y - a.y) * t) / ry;
            x * x + y * y <= 1.0
        })
    }
}

#[test]
fn brush_and_eraser() {
    let frame = || (0..100).flat_map(|r| (0..100).map(move |c| (c, r)));
    let mask = |t: &Bench| match t.only() {
        Shape::Brush(m) => m,
        other => panic!("{other:?}"),
    };
    let mut t = Bench::new(Tool::Brush);
    t.image.spacing = Spacing::millimetres(0.5, 1.0).unwrap();
    t.editor.settings.brush = Radius::Millimetres(3.0);
    // 6 columns and 3 rows. Strokes along an axis are exact.
    let radii = (6.0, 3.0);
    applied(t.drag((20.0, 30.0), (60.0, 30.0)));
    let line = swept(pt(20.0, 30.0), pt(60.0, 30.0), radii);
    let painted: std::collections::BTreeSet<_> = frame().filter(|p| line(*p)).collect();
    assert_eq!(pixels(&mask(&t)), painted);
    // More of the same brush, since it is selected.
    applied(t.click(20.0, 50.0));
    let dot = swept(pt(20.0, 50.0), pt(20.0, 50.0), radii);
    let both = frame().filter(|p| line(*p) || dot(*p)).collect();
    assert_eq!(pixels(&mask(&t)), both);
    // Command inverts the brush, and gives the first state back.
    t.modifiers = COMMAND;
    applied(t.click(20.0, 50.0));
    let left: std::collections::BTreeSet<_> = both.iter().copied().filter(|p| !dot(*p)).collect();
    assert_eq!(pixels(&mask(&t)), left);
    let (_, _, w, h) = mask(&t).bounds();
    assert_eq!((w, h), (53, 7), "the empty rows are gone");
    // Not selected: the eraser finds the brush under the pointer. Nothing is left.
    t.modifiers = Modifiers::default();
    t.editor.set_tool(Tool::Eraser);
    t.editor.select([]);
    assert_eq!(t.down(90.0, 90.0), Outcome::Ignored);
    t.editor.settings.brush = Radius::Pixels(200.0);
    applied(t.click(40.0, 30.0));
    assert!(t.shapes().is_empty());
    t.editor.undo(&mut t.doc);
    assert_eq!(pixels(&mask(&t)), left);
    // A tiny brush draws a line without gaps, one pixel per column.
    let mut t = Bench::new(Tool::Brush);
    t.editor.settings.brush = Radius::Pixels(0.1);
    applied(t.drag((10.4, 10.4), (30.4, 17.4)));
    let thin = pixels(&mask(&t));
    let columns: Vec<_> = thin.iter().map(|p| p.0).collect();
    assert_eq!(
        columns.iter().min().zip(columns.iter().max()),
        Some((&10, &30))
    );
    let steps: Vec<_> = (10..30)
        .map(|c| {
            thin.iter()
                .any(|p| p.0 == c && thin.iter().any(|q| q.0 == c + 1 && (q.1 - p.1).abs() <= 1))
        })
        .collect();
    assert!(steps.iter().all(|s| *s));
    // No spacing in mm.
    t.editor.settings.brush = Radius::Millimetres(1.0);
    assert_eq!(t.down(5.0, 5.0), Outcome::Refused(Refusal::NoSpacing));
}

#[test]
fn resize_and_conversion_commands() {
    let mut data = vec![0; 16];
    data[5] = 1;
    data[6] = 1;
    let (mut t, ids) = Bench::with([
        Shape::Rect {
            a: pt(10.0, 10.0),
            b: pt(20.0, 30.0),
        },
        Shape::Oval {
            center: pt(10.0, 10.0),
            rx: 3.0,
            ry: 4.0,
        },
        Shape::Brush(Mask::new(8, 8, 4, 4, data).unwrap()),
        Shape::Point(pt(8.0, 9.0)),
    ]);
    let double = Affine::scaling(pt(10.0, 10.0), 2.0, 3.0);
    let image = t.image.clone();
    edit::transform(&mut t.doc, &image, &ids, &double).unwrap();
    let shapes = t.shapes();
    assert_eq!(
        shapes[0],
        Shape::Rect {
            a: pt(10.0, 10.0),
            b: pt(30.0, 70.0)
        }
    );
    assert_eq!(
        shapes[1],
        Shape::Oval {
            center: pt(10.0, 10.0),
            rx: 6.0,
            ry: 12.0
        }
    );
    // Pixels (9, 9) and (10, 9) cover 8.5..10.5 by 8.5..9.5, then 7..11 by 5.5..8.5.
    let Shape::Brush(m) = &shapes[2] else {
        panic!()
    };
    let expected = (6..9).flat_map(|r| (7..11).map(move |c| (c, r))).collect();
    assert_eq!(pixels(m), expected);
    assert_eq!(shapes[3], Shape::Point(pt(6.0, 7.0)));
    // One ROI that would leave the image stops the whole command.
    let far = Affine {
        t: [500.0, 0.0],
        ..Affine::scaling(pt(0.0, 0.0), 1.0, 1.0)
    };
    let result = edit::transform(&mut t.doc, &image, &ids, &far);
    assert_eq!((result, t.shapes()), (Err(Refusal::OutsideImage), shapes));

    let to_brush = edit::to_brush(&mut t.doc, &image, &ids[..2]);
    assert!(to_brush.unwrap().undoable);
    let Shape::Brush(m) = &t.shapes()[0] else {
        panic!()
    };
    assert_eq!(m.count(), 20 * 60);
    let radius = Radius::Pixels(1.0);
    let erode = morphology::Operation::Erode;
    edit::morphology(&mut t.doc, &image, &ids[..1], erode, radius).unwrap();
    let Shape::Brush(m) = &t.shapes()[0] else {
        panic!()
    };
    assert_eq!(m.count(), 18 * 58);
    let result = edit::morphology(&mut t.doc, &image, &ids[3..], erode, radius);
    assert_eq!(result, Err(Refusal::NotABrush));
    let all = Radius::Pixels(50.0);
    let result = edit::morphology(&mut t.doc, &image, &ids[..1], erode, all);
    assert_eq!(result, Err(Refusal::Empty));
}

/// Horos starts them as 100 points of the screen, with lines of 40 at 20 and 40.
#[test]
fn a_click_makes_perpendiculars() {
    let mut t = Bench::new(Tool::Perpendicular);
    t.scale = 5.0;
    applied(t.click(10.0, 20.0));
    let expected = Shape::Perpendicular {
        line: [pt(10.0, 20.0), pt(30.0, 20.0)],
        ends: [pt(14.0, 28.0), pt(18.0, 28.0)],
        aspect: 1.0,
    };
    assert_eq!(t.only(), expected);

    // Rows of 2 mm and columns of 1 mm: the line goes 10 mm across and 20 mm down.
    let mut t = Bench::new(Tool::Perpendicular);
    t.image.spacing = Spacing::millimetres(1.0, 2.0).unwrap();
    applied(t.drag((10.0, 10.0), (20.0, 20.0)));
    let shape = t.only();
    let [a, b] = shape.feet().unwrap();
    assert_eq!([a, b], [pt(12.0, 12.0), pt(14.0, 14.0)]);
    let Shape::Perpendicular { ends, .. } = shape else {
        panic!()
    };
    // Across that is 20 mm to the left and 10 mm down.
    assert_eq!(
        ends,
        [pt(12.0 - 8.0, 12.0 + 2.0), pt(14.0 - 8.0, 14.0 + 2.0)]
    );
}

#[test]
fn new_rois_get_numbers() {
    let mut t = Bench::new(Tool::Rect);
    let names = |t: &Bench| -> Vec<String> {
        let rois = t.doc.images().flat_map(|i| t.doc.rois(i));
        rois.map(|r| r.1.name.clone()).collect()
    };
    applied(t.drag((1.0, 1.0), (5.0, 5.0)));
    t.editor.settings.style.numbered = true;
    applied(t.drag((11.0, 1.0), (15.0, 5.0)));
    // Also on other images.
    t.image.key = ImageKey(9);
    applied(t.drag((11.0, 1.0), (15.0, 5.0)));
    t.editor.set_tool(Tool::Point);
    let point = applied(t.click(40.0, 40.0));
    applied(t.click(60.0, 40.0));
    assert_eq!(
        names(&t),
        ["", "Rectangle 1", "Rectangle 2", "Point 1", "Point 2"]
    );
    // The first one that is free, whatever else is called like it.
    let odd = ["Point 3a", "Point", "Point  4", "Points 5", "Point 3"];
    edit::remove(&mut t.doc, &point).unwrap();
    t.doc.load(
        KEY,
        odd.map(|name| Roi {
            name: name.into(),
            ..Roi::new(Shape::Point(pt(1.0, 1.0)))
        }),
    );
    applied(t.click(80.0, 40.0));
    assert_eq!(names(&t).last().unwrap(), "Point 1");
    applied(t.click(40.0, 60.0));
    assert_eq!(names(&t).last().unwrap(), "Point 4");
    // A text of the user is taken as it is.
    t.editor.settings.style.name = "mine".into();
    applied(t.click(60.0, 60.0));
    assert_eq!(names(&t).last().unwrap(), "mine");
}

#[test]
fn flips_stay_in_their_place() {
    let mask = Mask::new(8, 9, 3, 2, vec![1, 1, 0, 0, 1, 0]).unwrap();
    let rect = Shape::Rect {
        a: pt(10.0, 10.0),
        b: pt(20.0, 30.0),
    };
    let oval = Shape::Oval {
        center: pt(10.0, 10.0),
        rx: 3.0,
        ry: 4.0,
    };
    let (mut t, ids) = Bench::with([
        // From 1 to 9 and from 1 to 7.
        Shape::ClosedPolygon(vec![pt(1.0, 1.0), pt(9.0, 1.0), pt(2.0, 7.0)]),
        Shape::Arrow {
            head: pt(2.0, 2.0),
            tail: pt(6.0, 5.0),
        },
        Shape::Brush(mask),
        rect.clone(),
        oval.clone(),
    ]);
    let before = t.shapes();
    assert!(
        edit::flip(&mut t.doc, &ids, Flip::Horizontal)
            .unwrap()
            .undoable
    );
    let shapes = t.shapes();
    let expected = vec![pt(9.0, 1.0), pt(1.0, 1.0), pt(8.0, 7.0)];
    assert_eq!(shapes[0], Shape::ClosedPolygon(expected));
    let turned = Shape::Arrow {
        head: pt(6.0, 2.0),
        tail: pt(2.0, 5.0),
    };
    assert_eq!(shapes[1], turned);
    let brush = |i: usize, shapes: &[Shape]| match &shapes[i] {
        Shape::Brush(mask) => pixels(mask).into_iter().collect::<Vec<_>>(),
        _ => panic!(),
    };
    assert_eq!(brush(2, &shapes), [(9, 9), (9, 10), (10, 9)]);
    // Both look the same from behind.
    assert_eq!(pixels_of(&shapes[3]), pixels_of(&rect));
    assert_eq!(shapes[4], oval);
    edit::flip(&mut t.doc, &ids, Flip::Horizontal).unwrap();
    edit::flip(&mut t.doc, &ids[..3], Flip::Vertical).unwrap();
    let shapes = t.shapes();
    let expected = vec![pt(1.0, 7.0), pt(9.0, 7.0), pt(2.0, 1.0)];
    assert_eq!(shapes[0], Shape::ClosedPolygon(expected));
    assert_eq!(brush(2, &shapes), [(8, 10), (9, 9), (9, 10)]);
    edit::flip(&mut t.doc, &ids[..3], Flip::Vertical).unwrap();
    assert_eq!(t.shapes()[..3], before[..3]);
    // A locked one stops all.
    edit::set_locked(&mut t.doc, &ids[1..2], true).unwrap();
    let locked = edit::flip(&mut t.doc, &ids, Flip::Vertical);
    assert_eq!(locked, Err(Refusal::Locked));
    assert_eq!(t.shapes()[..3], before[..3]);
}

fn pixels_of(shape: &Shape) -> Vec<(i64, i64)> {
    let mask = Roi::new(shape.clone()).mask(64, 64).unwrap();
    pixels(&mask).into_iter().collect()
}

#[test]
fn brush_to_polygons_and_back() {
    // A ring with a hole, and a part of its own.
    let row = |text: &str| {
        text.bytes()
            .map(|b| u8::from(b == b'#'))
            .collect::<Vec<_>>()
    };
    let data = ["#####..", "#...#..", "#...#.#", "#####.#"]
        .map(row)
        .concat();
    let brush = Shape::Brush(Mask::new(8, 9, 7, 4, data).unwrap());
    let line = Shape::Length {
        a: pt(1.0, 1.0),
        b: pt(5.0, 5.0),
    };
    let (mut t, ids) = Bench::with([brush.clone(), line]);
    let result = edit::to_polygon(&mut t.doc, &ids);
    assert_eq!(result, Err(Refusal::NotABrush));
    let made = edit::to_polygon(&mut t.doc, &ids[..1]).unwrap();
    assert!(made.undoable && made.added.len() == 1);
    let both = [ids[0], made.added[0]];
    let parts = both.map(|id| {
        let roi = t.doc.get(id).unwrap();
        assert!(matches!(roi.shape, Shape::ClosedPolygon(_)));
        assert_eq!(roi.smooth, Some(false));
        roi.mask(64, 64).unwrap()
    });
    assert_eq!(parts.each_ref().map(|m| m.count()), [14, 2]);
    // And back, and in one: the same pixels.
    let image = t.image.clone();
    edit::to_brush(&mut t.doc, &image, &both).unwrap();
    edit::merge_brushes(&mut t.doc, &both).unwrap();
    let last = t.doc.get(both[1]).unwrap();
    assert_eq!(pixels_of(&last.shape), pixels_of(&brush));
    assert!(t.doc.undo() && t.doc.undo() && t.doc.undo());
    assert_eq!(t.shapes()[0], brush);

    // Pixels that do not touch each other.
    let noise = (0..64 * 64).map(|i| u8::from(i / 64 % 2 == 0 && i % 2 == 0));
    let noise = Shape::Brush(Mask::new(0, 0, 64, 64, noise.collect()).unwrap());
    let (mut t, ids) = Bench::with([noise]);
    let result = edit::to_polygon(&mut t.doc, &ids);
    assert_eq!(result, Err(Refusal::TooManyParts));
}

/// The end point of a length is corrected, and the next one drawn, with one tool.
#[test]
fn a_drawing_tool_changes_what_is_under_it() {
    let mut t = Bench::new(Tool::Length);
    let line = |t: &Bench, i: usize| match t.shapes()[i] {
        Shape::Length { a, b } => [a, b],
        _ => panic!(),
    };
    applied(t.drag((10.0, 10.0), (40.0, 10.0)));
    let first = *t.editor.selection().iter().next().unwrap();
    applied(t.drag((10.0, 50.0), (40.0, 50.0)));
    // The end of the first one, which is not selected any more: 0.5 pixels are 2 on the screen.
    assert_eq!(t.down(40.5, 10.0), Outcome::Preview);
    t.move_to(50.0, 14.0);
    assert!(applied(t.up(60.5, 20.0)).is_empty());
    assert_eq!(line(&t, 0), [pt(10.0, 10.0), pt(60.0, 20.0)]);
    assert_eq!(t.editor.selection().iter().collect::<Vec<_>>(), [&first]);
    // The middle of a line moves all of it.
    t.drag((25.0, 50.0), (25.0, 60.0));
    assert_eq!(line(&t, 1), [pt(10.0, 60.0), pt(40.0, 60.0)]);
    // A click selects, and a double click opens it. Nothing is drawn.
    t.click(35.0, 15.0);
    assert!(t.editor.selection().contains(&first));
    t.click(35.0, 15.0);
    assert_eq!(
        t.send(Event::DoubleClick(t.at(35.0, 15.0))),
        Outcome::Open(first)
    );
    assert_eq!(t.shapes().len(), 2);
    assert_eq!(t.editor.tool(), Tool::Length);

    // Shift makes a new one there, and without the key any direction is free afterwards.
    t.modifiers = SHIFT;
    t.down(60.0, 20.0);
    t.modifiers = Modifiers::default();
    applied(t.up(70.0, 24.0));
    assert_eq!(line(&t, 2), [pt(60.0, 20.0), pt(70.0, 24.0)]);
}

/// Ovals and rectangles inside of each other, and points beside each other.
#[test]
fn inside_of_an_roi_there_is_room_for_another() {
    let mut t = Bench::new(Tool::Oval);
    applied(t.drag((50.0, 50.0), (80.0, 80.0)));
    // From the same centre, from a corner of the box around it, and 3 pixels off the line,
    // which are 12 on the screen.
    applied(t.drag((50.0, 50.0), (60.0, 60.0)));
    t.editor.select([]);
    applied(t.drag((80.0, 80.0), (90.0, 90.0)));
    applied(t.drag((77.0, 50.0), (74.0, 52.0)));
    assert_eq!(t.shapes().len(), 4);

    t.editor.set_tool(Tool::Point);
    applied(t.click(10.0, 10.0));
    // 1.75 pixels are 7 on the screen.
    applied(t.click(11.75, 10.0));
    assert_eq!(t.shapes().len(), 6);
    t.click(11.0, 10.0);
    assert_eq!(t.shapes().len(), 6);
    // The rest of a double click that made one opens nothing.
    applied(t.click(20.0, 90.0));
    t.click(20.0, 90.0);
    let double = Event::DoubleClick(t.at(20.0, 90.0));
    assert_eq!(t.send(double), Outcome::Ignored);
    t.click(20.0, 90.0);
    assert!(matches!(t.send(double), Outcome::Open(_)));
    assert_eq!(t.shapes().len(), 7);
}

#[test]
fn ctrl_and_alt_beside_all_rois_are_for_the_viewer() {
    for tool in [
        Tool::Select,
        Tool::Length,
        Tool::Rect,
        Tool::ClosedPolygon,
        Tool::Brush,
        Tool::Eraser,
        Tool::Repulsor,
    ] {
        for modifiers in [ALT, COMMAND] {
            let mut t = Bench::new(tool);
            let line = Shape::Length {
                a: pt(10.0, 10.0),
                b: pt(40.0, 10.0),
            };
            t.doc.load(KEY, [Roi::new(line)]);
            t.modifiers = modifiers;
            assert_eq!(t.down(50.0, 50.0), Outcome::Ignored, "{tool:?}");
            assert!(!t.editor.is_active());
            assert_eq!(t.up(50.0, 50.0), Outcome::Ignored);
            assert_eq!(t.shapes().len(), 1);
        }
    }
    // Between two points of a polygon, which goes on.
    let mut t = Bench::new(Tool::OpenPolygon);
    t.click(10.0, 10.0);
    t.modifiers = COMMAND;
    assert_eq!(t.down(50.0, 50.0), Outcome::Ignored);
    t.modifiers = Modifiers::default();
    t.click(20.0, 20.0);
    applied(t.send(Event::Finish));
    let points = vec![pt(10.0, 10.0), pt(20.0, 20.0)];
    assert_eq!(t.only(), Shape::OpenPolygon(points));
}

/// The brush under the pointer goes on, Shift begins another one, and Ctrl cuts an edge off,
/// also from outside.
#[test]
fn a_brush_goes_on_with_what_is_under_it() {
    let mut t = Bench::new(Tool::Brush);
    t.editor.settings.brush = Radius::Pixels(4.0);
    let counts = |t: &Bench| -> Vec<u64> {
        let count = |s: &Shape| match s {
            Shape::Brush(mask) => mask.count() as u64,
            _ => panic!(),
        };
        t.shapes().iter().map(count).collect()
    };
    applied(t.click(20.0, 20.0));
    t.modifiers = SHIFT;
    applied(t.click(60.0, 60.0));
    applied(t.click(61.0, 60.0));
    assert_eq!(counts(&t).len(), 3);
    t.modifiers = Modifiers::default();
    let before = counts(&t);
    // The first one, although the last one is selected.
    applied(t.drag((20.0, 20.0), (30.0, 20.0)));
    let after = counts(&t);
    assert!(after[0] > before[0] && after[1..] == before[1..]);
    // Outside of its paint, but the circle reaches it.
    t.modifiers = COMMAND;
    assert_eq!(t.down(20.0, 29.0), Outcome::Ignored);
    applied(t.drag((20.0, 27.0), (20.0, 26.0)));
    assert!(counts(&t)[0] < after[0]);
}
