//! Thousands of ROIs on one image: what is shown of them, and that the work stays small.

use super::places::{CHOSEN, MANY, left_out};
use super::tests::{at, button, program, rois, settle, study, take};
use crate::testing::{Program, open, texts, with_data};
use eframe::egui::{self, Key, Modifiers, Pos2};
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_tools::{Change, Event, ImageKey, Pointer, View};

const ALL: usize = 5000;

/// Every kind of ROI, small ones, in rows over the whole image.
fn spread(n: usize) -> Vec<Roi> {
    let one = |i: usize| {
        let (x, y) = ((i % 100) as f64 * 1.8 + 5.0, (i / 100) as f64 * 2.0 + 5.0);
        let p = |a: f64, b: f64| Point::new(x + a, y + b);
        Roi::new(match i % 8 {
            0 => Shape::Length {
                a: p(0.0, 0.0),
                b: p(3.0, 2.0),
            },
            1 => Shape::Rect {
                a: p(0.0, 0.0),
                b: p(3.0, 2.0),
            },
            2 => Shape::Oval {
                center: p(1.0, 1.0),
                rx: 2.0,
                ry: 1.0,
            },
            3 => Shape::ClosedPolygon(vec![p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.0), p(0.0, 2.0)]),
            4 => Shape::OpenPolygon(vec![p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.0)]),
            5 => Shape::Brush(Mask::new(x as i32, y as i32, 3, 2, vec![1; 6]).unwrap()),
            6 => Shape::Point(p(0.0, 0.0)),
            _ => Shape::Angle {
                a: p(0.0, 0.0),
                vertex: p(2.0, 0.0),
                b: p(2.0, 2.0),
            },
        })
    };
    (0..n).map(one).collect()
}

fn on_one_spot(n: usize) -> Vec<Roi> {
    let oval = Shape::Oval {
        center: Point::new(60.0, 60.0),
        rx: 8.0,
        ry: 6.0,
    };
    vec![Roi::new(oval); n]
}

fn load(p: &mut Program, all: Vec<Roi>) -> ImageKey {
    let tile = study(p).active_tile();
    let rois = rois(p);
    let key = rois.on_screen.iter().find(|c| c.0 == tile).unwrap().1.key;
    rois.document.load(key, all);
    p.run_steps(3);
    settle(p);
    p.run_steps(3);
    key
}

fn says(p: &mut Program, text: &str) -> bool {
    let rect = p.ctx.content_rect();
    let all = texts(p, rect).join(" ").replace('\n', " ");
    all.contains(text)
}

/// Boxes that were compared for the labels in one frame.
fn work(p: &mut Program) -> usize {
    rois(p).places.work = 0;
    p.step();
    rois(p).places.work
}

/// The first of them, with the tool that selects and moves.
fn drag(p: &mut Program, event: fn(Pointer) -> Event, by: f64) {
    let rois = rois(p);
    let canvas = &rois.on_screen[0].1;
    let facts = rois.images.facts(canvas.key).unwrap();
    let view = View {
        image: &facts.info,
        scale: [100.0; 2],
    };
    let first = rois.document.rois(canvas.key).next().unwrap().1;
    let from = match &first.shape {
        Shape::Length { a, b } => Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0),
        _ => Point::new(60.0, 60.0),
    };
    let pointer = Pointer {
        at: Point::new(from.x + by, from.y),
        modifiers: Default::default(),
    };
    rois.editor.handle(&mut rois.document, view, event(pointer));
}

#[test]
fn the_note_lies_over_the_rois() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let rows = (0..ALL).map(|i| {
        let (x, y) = ((i % 100) as f64 * 1.8, (i / 100) as f64 * 3.0);
        let [a, b] = [0.0, 4.0].map(|by| Point::new(x + by, y + by));
        Roi::new(Shape::Rect { a, b })
    });
    load(&mut p, rows.collect());
    let start = &left_out(ALL)[..20];
    let shapes = &p.output().shapes;
    let is_note =
        |s: &egui::Shape| matches!(s, egui::Shape::Text(t) if t.galley.text().starts_with(start));
    let note = shapes.iter().position(|s| is_note(&s.shape)).unwrap();
    let place = shapes[note].shape.visual_bounding_rect();
    let lines = shapes.iter().enumerate().filter(|(_, s)| {
        let is_line =
            matches!(&s.shape, egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default());
        is_line && s.shape.visual_bounding_rect().intersects(place)
    });
    let last = lines.map(|(i, _)| i).max().expect("ROIs where the note is");
    assert!(last < note, "{last} {note}");
}

#[test]
fn of_many_only_those_that_are_looked_at_have_values() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::M);
    p.hover_at(Pos2::ZERO);
    load(&mut p, on_one_spot(MANY));
    assert_eq!(rois(&mut p).labels().len(), MANY);
    assert!(!says(&mut p, &left_out(MANY)));
    // One more is too many.
    load(&mut p, on_one_spot(1));
    assert_eq!(rois(&mut p).labels().len(), 0);
    assert!(says(&mut p, &left_out(MANY + 1)));

    // The one on top is under the pointer.
    let pos = at(&mut p, 60.0, 60.0);
    p.hover_at(pos);
    p.run_steps(2);
    settle(&mut p);
    let top = |p: &mut Program| {
        let rois = rois(p);
        let key = rois.on_screen[0].1.key;
        rois.document.rois(key).next_back().unwrap().0
    };
    let id = top(&mut p);
    let labels: Vec<_> = rois(&mut p).labels().iter().map(|l| l.id).collect();
    assert_eq!(labels, [Some(id)]);
    assert!(
        rois(&mut p).labels()[0]
            .lines
            .iter()
            .any(|l| l.starts_with("Area"))
    );
    // Its values stay when it is selected and the pointer is elsewhere.
    button(&mut p, pos, true, Modifiers::NONE);
    button(&mut p, pos, false, Modifiers::NONE);
    p.hover_at(Pos2::ZERO);
    p.run_steps(2);
    assert_eq!(rois(&mut p).labels().len(), 1);

    // Without one of them all others have theirs again.
    p.key_press(Key::Delete);
    p.run_steps(3);
    settle(&mut p);
    p.run_steps(3);
    assert_eq!(rois(&mut p).labels().len(), MANY);
    assert!(!says(&mut p, &left_out(MANY + 1)));
}

#[test]
fn thousands_of_rois_do_not_stop_the_window() {
    let folder = tempfile::tempdir().unwrap();
    for all in [on_one_spot(ALL), spread(ALL)] {
        let mut p = program(&folder.path().join(all.len().to_string()));
        take(&mut p, Key::M);
        let key = load(&mut p, all);
        assert!(says(&mut p, &left_out(ALL)));
        // All are drawn, and none is measured that nobody looks at.
        assert!(rois(&mut p).drawings.count() >= ALL * 6 / 8);
        assert!(rois(&mut p).measured.len() <= 1);
        // Also when all of them are selected and moved.
        let ids: Vec<_> = rois(&mut p).document.rois(key).map(|r| r.0).collect();
        rois(&mut p).editor.select(ids);
        // Beside the ROIs, and some searches of the whole image.
        let most = 7 * MANY * (2 * MANY + 60) + 5_000_000;
        assert!(work(&mut p) <= most);
        settle(&mut p);
        assert!((CHOSEN..=CHOSEN + 1).contains(&rois(&mut p).labels().len()));
        p.run_steps(3);
        assert_eq!(work(&mut p), 0);
        // Not with the mouse: it would take one of the labels, which lie over everything.
        drag(&mut p, Event::Down, 0.0);
        drag(&mut p, Event::Move, 10.0);
        assert!(work(&mut p) <= most);
        drag(&mut p, Event::Up, 10.0);
        p.step();
        let edge = |p: &mut Program| rois(p).document.rois(key).next().unwrap().1.shape.handles();
        let moved = edge(&mut p);
        // And they can be taken away again.
        rois(&mut p).undo(true);
        p.step();
        assert!((moved[0].x - edge(&mut p)[0].x - 10.0).abs() < 1e-9);
        p.key_press(Key::Delete);
        p.run_steps(2);
        assert_eq!(rois(&mut p).document.rois(key).count(), 0);
    }
}

/// A radiograph of 2000 by 2000 pixels.
fn large(folder: &std::path::Path) -> std::io::Result<usize> {
    use crate::testing::make_test_data::dicom::{Canvas, DX_CLASS, Dicom, EXPLICIT, Files};
    let mut files = Files::new(folder);
    let image = Dicom::new(900, 1, 1, DX_CLASS, "DX", "Large")
        .patient("Example^Large", "EX-0900", "19700101", "O")
        .study("20260401", "Large")
        .set(0x0028, 0x0030, "DS", "0.2\\0.2")
        .signed(&Canvas::new(2000, 2000, 60.0), 0.0, 1.0);
    files.write("large.dcm", image.bytes(EXPLICIT))?;
    Ok(1)
}

/// Whoever paints sees it in the frame of the same movement, however much is painted already.
/// The values of the pixels come later, and until then those of before are not there.
#[test]
fn paint_on_a_large_roi_follows_the_hand() {
    use super::tests::until_described;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, large);
    open(&mut p, "Large");
    take(&mut p, Key::B);
    until_described(&mut p);
    let image = rois(&mut p).active_canvas().unwrap().key;
    // 1800 by 1800 with teeth, so that it is a texture and not a few rectangles.
    let teeth = (0..1800 * 1800).map(|i| u8::from(i % 1800 < 1500 || i / 1800 % 7 < 4) * 255);
    let mask = Mask::new(50, 50, 1800, 1800, teeth.collect()).unwrap();
    let roi = viewer_roi::Roi::new(Shape::Brush(mask));
    let added = rois(&mut p).document.apply([Change::Add { image, roi }]);
    let id = added.unwrap().added[0];
    rois(&mut p).editor.select([id]);
    settle(&mut p);
    let shown = |p: &mut Program| {
        let r = rois(p);
        let mut all = r.editor.shown(&r.document, image);
        let Shape::Brush(mask) = &all.next().unwrap().roi.shape else {
            panic!()
        };
        mask.clone()
    };
    let painted = shown(&mut p);
    let from = at(&mut p, 1900.0, 300.0);
    p.hover_at(from);
    p.step();
    button(&mut p, from, true, egui::Modifiers::NONE);
    for y in (320..1500).step_by(40) {
        let to = at(&mut p, 1900.0, f64::from(y));
        p.hover_at(to);
        p.step();
        let now = shown(&mut p);
        assert!(now.contains(1900, i64::from(y)) && !painted.contains(1900, i64::from(y)));
        let lines = rois(&mut p).labels()[0].lines.clone();
        assert!(lines.iter().any(|l| l.ends_with('\u{2026}')), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("Mean")), "{lines:?}");
        // The flow takes this for the picture of the input, and still waits for the values.
        assert!(study(&mut p).answered() && !study(&mut p).settled());
    }
}
