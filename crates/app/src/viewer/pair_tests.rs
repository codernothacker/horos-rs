//! Two studies that are compared. The heights of all images are known, see
//! `examples/make_test_data/compare.rs`.

use super::{Content, StudyView, Tile, ViewId};
use crate::app::App;
use crate::browser::date;
use crate::testing::make_test_data::compare;
use crate::testing::*;
use eframe::egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;
use viewer_engine::{Command, Zoom};

fn compared(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, compare::STUDIES, compare::make);
    app(&mut p).report = None;
    p
}

fn study(p: &mut Program, name: &str) -> ViewId {
    let view = tab(p, name);
    placed(p);
    view
}

/// Opens it with one tile, without a look at the studies behind it.
fn tab(p: &mut Program, name: &str) -> ViewId {
    let a = app(p);
    let mut rows = (0..compare::STUDIES).filter_map(|i| a.browser.row(i));
    let id = rows.find(|r| r.description == name).unwrap().id;
    let view = a.open(id, None).unwrap();
    a.set_layout(view, 1, 1);
    view
}

fn ready(a: &App) -> bool {
    a.views().filter(|v| a.is_in_front(v.id)).all(|v| {
        let tiles = v.tiles().iter().filter_map(Tile::content);
        v.settled() && tiles.count() > 0 && v.active().is_some_and(Content::is_placed)
    })
}

fn placed(p: &mut Program) {
    until(p, "images", ready);
    p.run_steps(3);
}

fn linked(p: &mut Program, name: &str) -> [ViewId; 2] {
    let a = study(p, "Now");
    let b = tab(p, name);
    app(p).link(a, b);
    placed(p);
    [a, b]
}

fn at(p: &mut Program, id: ViewId) -> &StudyView {
    app(p).view(id).unwrap()
}

/// Height of the image in the coordinates of its own study, in mm.
fn z(p: &mut Program, id: ViewId) -> f64 {
    let content = at(p, id).active().unwrap();
    let geometry = content.geometry();
    let slice = geometry.slice(content.viewport.state().frame).unwrap();
    slice.plane.origin[2]
}

fn go(p: &mut Program, id: ViewId, command: Command) {
    app(p).view_mut(id).unwrap().apply(command);
    // The study may be drawn after the one that follows.
    p.run_steps(3);
    placed(p);
}

fn status(p: &mut Program, id: ViewId) -> String {
    at(p, id).pair_status().unwrap_or("nothing").to_owned()
}

/// Millimetres per point.
fn scale(p: &mut Program, id: ViewId) -> f64 {
    let content = at(p, id).active().unwrap();
    let mm = content.header().unwrap().pixel_spacing.unwrap()[0];
    mm / content.viewport.view().unwrap().zoom
}

#[test]
fn an_earlier_study_opens_beside_and_follows_by_position() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let a = study(&mut p, "Now");
    crate::testing::open_menu(&mut p, "Link");
    until(&mut p, "earlier studies", |_| true);
    p.run_steps(3);
    // Latest first, with a word about another patient, and only CT.
    for (day, name) in [
        ("20251201", "Same coordinates"),
        ("20250301", "Other coordinates"),
        ("20240601", "Without positions"),
        ("20230601", "Sagittal only  (name or birth date differs)"),
    ] {
        p.get_by_label(&format!("{}  CT  {name}", date(day)));
    }
    assert!(p.query_by_label_contains("MR  Other kind").is_none());
    assert_eq!(app(&mut p).views().count(), 1);

    p.get_by_label(&format!("{}  CT  Same coordinates", date("20251201")))
        .click();
    p.step();
    placed(&mut p);
    let b = view(app(&mut p)).unwrap().id;
    assert_ne!(a, b);
    app(&mut p).set_layout(b, 1, 1);
    placed(&mut p);
    // Both are in sight, and each says when it was made.
    p.run_steps(3);
    let place = |p: &mut Program, id, date: &str| {
        let written = &at(p, id).active().unwrap().cells()[0].written;
        let found = written.iter().find(|w| w.0 == date);
        found.unwrap_or_else(|| panic!("{date}: {written:?}")).1
    };
    let left = place(&mut p, a, "1 June 2026");
    let right = place(&mut p, b, "1 December 2025");
    assert!(left.height() > 20.0 && left.right() < right.left());
    // What is said about both stands between them, once.
    assert_eq!(p.get_all_by_label("End the link").count(), 1);
    assert!(p.query_by_label("LATER").is_none() && p.query_by_label("EARLIER").is_none());
    // 0 mm is 10 mm below the first slice there, and that is too far.
    p.get_by_label("Image 1 of 30");
    assert_eq!(z(&mut p, a), 0.0);
    let text = "Linked by position. Does not follow: the nearest slice is 10.0 mm away";
    assert_eq!(status(&mut p, a), text);
    assert_eq!(status(&mut p, b), text);

    for (frame, height) in [(12, 60.0), (3, 15.0), (20, 100.0)] {
        go(&mut p, a, Command::GoTo(frame));
        assert_eq!((z(&mut p, a), z(&mut p, b)), (height, height));
    }
    assert_eq!(status(&mut p, b), "Linked by position");
    // And the other way round, to the nearest one.
    go(&mut p, b, Command::GoTo(11));
    assert_eq!(z(&mut p, b), 37.5);
    assert!((z(&mut p, a) - 37.5).abs() <= 2.5);

    // The wheel over the image is enough.
    let image = p.get_by_label("Image 12 of 50").rect().center();
    p.hover_at(image);
    p.step();
    wheel(&mut p, -4.0, Modifiers::NONE);
    p.run_steps(3);
    assert_eq!((z(&mut p, a), z(&mut p, b)), (45.0, 47.5));

    // Not any more when the switch is off.
    app(&mut p).settings_mut().viewer.pair_scroll = false;
    go(&mut p, a, Command::GoTo(0));
    assert_eq!((z(&mut p, a), z(&mut p, b)), (0.0, 47.5));
    assert_eq!(status(&mut p, b), "Scrolling is not linked");
}

#[test]
fn lines_only_in_one_frame_of_reference() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let [a, b] = linked(&mut p, "Same coordinates");
    app(&mut p).set_layout(b, 1, 2);
    placed(&mut p);
    go(&mut p, a, Command::GoTo(12));
    let lines = |p: &mut Program, id: ViewId| -> Vec<usize> {
        let tiles = at(p, id).tiles().iter().filter_map(Tile::content);
        tiles.map(|c| c.marks.lines.len()).collect()
    };
    assert_eq!(lines(&mut p, a), [0]);
    assert_eq!(lines(&mut p, b), [0, 1]);
    // The line is that of the other study, at 60 mm: 90 mm below the first row.
    let tile = at(&mut p, b).tiles()[1].content().unwrap();
    let line = tile.marks.lines[0].1;
    assert!((line.from[1] - 45.0).abs() < 1e-6, "{line:?}");
    assert!(tile.marks.refused.is_some());

    let c = tab(&mut p, "Sagittal only");
    app(&mut p).link(a, c);
    placed(&mut p);
    // Another name, so it asks. Nothing is linked before.
    assert!(at(&mut p, c).pair_status().is_none());
    go(&mut p, a, Command::GoTo(14));
    assert_eq!(at(&mut p, c).active().unwrap().viewport.state().frame, 0);
    let asked = p.get_all_by_label("Different patients? Not the same: name");
    assert_eq!(asked.count(), 1);
    p.get_all_by_label("Link all the same")
        .next()
        .unwrap()
        .click();
    p.run_steps(4);
    assert_eq!(status(&mut p, c), "Not linked: the planes are not parallel");
    assert_eq!(lines(&mut p, c), [0]);
    // The warning stays.
    let warned = p.get_all_by_label("Different patients? Not the same: name");
    assert_eq!(warned.count(), 1);
    assert!(p.query_by_label("Link all the same").is_none());
    // The study before is alone again, behind the new one.
    assert!(!app(&mut p).is_in_front(b) && app(&mut p).is_in_front(a));
    assert!(app(&mut p).pair_of(b).is_none());
    p.get_all_by_label("End the link").next().unwrap().click();
    p.run_steps(3);
    assert!(at(&mut p, c).pair_status().is_none());
}

#[test]
fn a_match_by_hand_goes_on_in_millimetres() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let [a, b] = linked(&mut p, "Other coordinates");
    let refused = "Not linked: the series have different or unknown frames of reference";
    assert_eq!(status(&mut p, a), refused);
    assert_eq!(status(&mut p, b), refused);
    // Never by position, and not by number either.
    go(&mut p, a, Command::GoTo(9));
    go(&mut p, b, Command::GoTo(15));
    assert_eq!((z(&mut p, a), z(&mut p, b)), (45.0, 45.0 + compare::OFFSET));

    let buttons = p.get_all_by_label("Match these images");
    assert_eq!(buttons.count(), 1);
    p.get_all_by_label("Match these images")
        .next()
        .unwrap()
        .click();
    p.run_steps(4);
    assert_eq!(status(&mut p, a), "Matched by hand, offset +690.0 mm");
    assert_eq!(status(&mut p, b), "Matched by hand, offset -690.0 mm");
    for (frame, height) in [(12, 60.0), (3, 15.0), (24, 120.0), (13, 65.0)] {
        go(&mut p, a, Command::GoTo(frame));
        let (now, before) = (z(&mut p, a), z(&mut p, b));
        assert_eq!(now, height);
        // Slices are 3 mm apart there.
        assert!((before - compare::OFFSET - height).abs() <= 1.5, "{before}");
    }
    go(&mut p, b, Command::GoTo(35));
    assert_eq!(
        (z(&mut p, a), z(&mut p, b)),
        (105.0, 105.0 + compare::OFFSET)
    );
    // Beyond the end it stays, and says so.
    go(&mut p, b, Command::GoTo(59));
    assert_eq!(z(&mut p, a), 105.0);
    assert_eq!(
        status(&mut p, a),
        "Matched by hand, offset +690.0 mm. Does not follow: the nearest slice is 32.0 mm away"
    );
    go(&mut p, b, Command::GoTo(35));

    // Zoom by size: pixels of 2 and of 1 mm.
    app(&mut p).settings_mut().viewer.pair_zoom = true;
    go(&mut p, a, Command::SetZoom(Zoom::Scale(5.0)));
    let (now, before) = (scale(&mut p, a), scale(&mut p, b));
    assert!((now - 0.4).abs() < 1e-9 && (now - before).abs() < 1e-9);
    // The middles of the images were matched. 20 mm to the right in both.
    go(&mut p, a, Command::Pan { dx: -50.0, dy: 0.0 });
    let middle = |p: &mut Program, id| {
        let v = &at(p, id).active().unwrap().viewport;
        v.free_view().unwrap().center
    };
    assert_eq!(middle(&mut p, a), [73.5, 63.5]);
    let moved = middle(&mut p, b);
    assert!((moved[0] - 147.5).abs() < 1e-6 && (moved[1] - 127.5).abs() < 1e-6);

    p.get_all_by_label("Undo the match").next().unwrap().click();
    p.run_steps(3);
    assert_eq!(status(&mut p, b), refused);
    go(&mut p, a, Command::GoTo(0));
    assert_eq!(z(&mut p, b), 105.0 + compare::OFFSET);
}

#[test]
fn no_positions_no_link() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let [a, b] = linked(&mut p, "Without positions");
    let text = "Not linked: the image has no position in patient space";
    assert_eq!(status(&mut p, a), text);
    assert_eq!(status(&mut p, b), text);
    assert!(p.query_by_label("Match these images").is_none());
    go(&mut p, a, Command::GoTo(9));
    assert_eq!(at(&mut p, b).active().unwrap().viewport.state().frame, 0);
}

#[test]
fn windows_closing_and_a_new_start() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let [a, b] = linked(&mut p, "Other coordinates");
    go(&mut p, a, Command::GoTo(9));
    go(&mut p, b, Command::GoTo(15));
    p.get_all_by_label("Match these images")
        .next()
        .unwrap()
        .click();
    p.run_steps(3);
    let offset = |p: &mut Program, id| app(p).pair_of(id).and_then(|pair| pair.offset());
    assert_eq!(offset(&mut p, a), Some(compare::OFFSET));
    let docked = app(&mut p).session();

    // Each window goes on, whichever is drawn first.
    for (own, frame) in [(b, 12), (a, 18), (b, 21)] {
        app(&mut p).tear_off(own);
        p.run_steps(3);
        go(&mut p, a, Command::GoTo(frame));
        let height = z(&mut p, a);
        assert!((z(&mut p, b) - compare::OFFSET - height).abs() <= 1.5);
        assert_eq!(status(&mut p, b), "Matched by hand, offset -690.0 mm");
    }
    go(&mut p, b, Command::GoTo(35));
    assert_eq!(z(&mut p, a), 105.0);
    app(&mut p).dock(a);
    app(&mut p).dock(b);
    p.run_steps(3);
    // Behind the other tab it does nothing, and catches up when it is shown.
    go(&mut p, b, Command::GoTo(25));
    assert!(!app(&mut p).is_in_front(a));
    assert_eq!(z(&mut p, a), 105.0);
    app(&mut p).view_request(a, super::ViewRequest::Beside);
    placed(&mut p);
    assert!(app(&mut p).is_in_front(a) && app(&mut p).is_in_front(b));
    assert_eq!(z(&mut p, a), 75.0);

    // After a new start of the program.
    let text = serde_json::to_string(&docked).unwrap();
    assert!(!text.contains("Compare") && !text.contains("2.25."));
    for id in [a, b] {
        app(&mut p).close_view(id);
    }
    assert!(app(&mut p).pair_of(a).is_none());
    let saved: crate::session::Session = serde_json::from_str(&text).unwrap();
    app(&mut p).restore(saved);
    placed(&mut p);
    let again: Vec<ViewId> = app(&mut p).views().map(|v| v.id).collect();
    let [a, b] = again[..] else {
        panic!("{again:?}")
    };
    assert!((offset(&mut p, a).unwrap() - compare::OFFSET).abs() < 1e-9);
    assert_eq!(app(&mut p).session().pairs, docked.pairs);
    assert_eq!((z(&mut p, a), z(&mut p, b)), (45.0, 45.0 + compare::OFFSET));
    go(&mut p, a, Command::GoTo(12));
    assert_eq!(z(&mut p, b), 60.0 + compare::OFFSET);

    // The one that is left is a study like any other.
    app(&mut p).close_view(b);
    p.run_steps(3);
    assert!(app(&mut p).pair_of(a).is_none());
    assert!(p.query_by_label("End the link").is_none());
    p.key_press(Key::End);
    p.step();
    assert_eq!(z(&mut p, a), 145.0);
}

/// Each study has one image, and still everybody sees which of them the keys are for.
#[test]
fn the_study_with_the_keys_is_marked() {
    use crate::viewer::tile::ACTIVE;
    use eframe::egui::{Rect, Shape};
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let [a, b] = linked(&mut p, "Same coordinates");
    let frames = |p: &Program| -> Vec<Rect> {
        let shapes = p.output().shapes.iter();
        let frame = |s: &eframe::egui::epaint::ClippedShape| match &s.shape {
            // The small pictures of the series have frames too.
            Shape::Rect(r) if r.stroke.width == ACTIVE && r.rect.height() > 200.0 => Some(r.rect),
            _ => None,
        };
        shapes.filter_map(frame).collect()
    };
    for id in [a, b, a] {
        let tile = at(&mut p, id).own;
        p.hover_at(tile.center());
        p.step();
        for pressed in [true, false] {
            p.event(eframe::egui::Event::PointerButton {
                pos: tile.center(),
                button: eframe::egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            p.step();
        }
        p.run_steps(3);
        let frames = frames(&p);
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert!(tile.contains(frames[0].center()), "{tile} {frames:?}");
    }
    // Alone there is nothing to tell apart.
    app(&mut p).close_view(b);
    p.run_steps(3);
    assert!(frames(&p).is_empty());
}

/// Also where the tabs above one of them have a scroll bar, and the thumbnails take room at one
/// side only.
#[test]
fn both_studies_have_the_same_area() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let a = study(&mut p, "Now");
    // These stay behind it, and their tabs beside its own.
    for name in ["Without positions", "Sagittal only", "Other coordinates"] {
        tab(&mut p, name);
    }
    let a = {
        let study = at(&mut p, a).study;
        app(&mut p).open(study, None).unwrap()
    };
    let other = {
        let a = app(&mut p);
        let mut rows = (0..compare::STUDIES).filter_map(|i| a.browser.row(i));
        let row = rows.find(|r| r.description == "Same coordinates");
        row.unwrap().id
    };
    let b = app(&mut p).open_beside(a, other).unwrap();
    for hidden in [false, true] {
        app(&mut p).settings_mut().viewer.controls_hidden = hidden;
        for width in [1920.0, 1400.0, 1000.0, 800.0] {
            p.set_size(vec2(width, 760.0));
            p.run_steps(4);
            placed(&mut p);
            let place = |p: &mut Program, id| {
                let content = at(p, id).active().unwrap();
                let written = &content.cells()[0].written;
                // The first and the last line in the corners.
                let tops = written.iter().map(|w| w.1.top());
                let bottoms = written.iter().map(|w| w.1.bottom());
                let image = content.viewport.image().unwrap().size[0];
                let zoom = content.viewport.view().unwrap().zoom;
                let sides = [
                    tops.fold(f32::INFINITY, f32::min),
                    bottoms.fold(0.0, f32::max),
                ];
                (sides, f64::from(image) * zoom)
            };
            let (left, right) = (place(&mut p, a), place(&mut p, b));
            let what = format!("{width}, hidden: {hidden}: {left:?} and {right:?}");
            assert!((left.1 - right.1).abs() < 1.0, "{what}");
            for i in 0..2 {
                assert!((left.0[i] - right.0[i]).abs() < 1.0, "{what}");
            }
        }
    }
}

/// Without a common frame of reference nothing is matched, but it begins at about the same part.
#[test]
fn unknown_positions_begin_at_the_same_share() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let a = study(&mut p, "Now");
    go(&mut p, a, Command::GoTo(12));
    let b = tab(&mut p, "Other coordinates");
    app(&mut p).link(a, b);
    placed(&mut p);
    p.run_steps(4);
    let shown = |p: &mut Program, id| {
        let v = &at(p, id).active().unwrap().viewport;
        v.state().frame as f64 / (v.frame_count() - 1) as f64
    };
    let (first, second) = (shown(&mut p, a), shown(&mut p, b));
    assert!(
        first > 0.2 && (first - second).abs() < 0.03,
        "{first} {second}"
    );
    let refused = "Not linked: the series have different or unknown frames of reference";
    assert_eq!(status(&mut p, b), refused);
    // It stays there when the other one goes on.
    go(&mut p, a, Command::GoTo(3));
    assert_eq!(shown(&mut p, b), second);
}

/// The dates have other lengths, so one of them may have room beside the name where the other
/// has none.
#[test]
fn the_texts_of_both_studies_are_level() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let ids = linked(&mut p, "Same coordinates");
    let mut kinds = std::collections::BTreeSet::new();
    for width in (560..1200).step_by(16) {
        p.set_size(vec2(width as f32, 800.0));
        p.run_steps(4);
        let places = ids.map(|id| {
            let view = at(&mut p, id);
            let day = &view.row.as_ref().unwrap().study_date;
            let title = crate::look::day_title(day);
            let text = &view.active().unwrap().cells()[0].written;
            let find = |t: &str| text.iter().find(|w| w.0 == t).map(|w| w.1);
            let name = view.identity(false).0;
            Some((find(&title)?.top(), find(&name)?.top()))
        });
        let [Some(a), Some(b)] = places else {
            continue;
        };
        assert!((a.0 - b.0).abs() < 1.0, "{width}: {places:?}");
        kinds.insert(a.0 > a.1 + 5.0);
    }
    // Beside each other and below each other.
    assert_eq!(kinds.len(), 2);
}
