use crate::app::App;
use crate::testing::make_test_data::roi::{self as data, HEIGHT, SPACING, WIDTH};
use crate::testing::{Program, app, open, until, view, with_data};
use crate::viewer::StudyView;
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::kittest::Queryable;
use std::sync::Arc;
use viewer_engine::{Command, Zoom};
use viewer_roi::{Point, Roi, Shape, Spacing, angle_degrees};
use viewer_roi_tools::{Change, Tool};
use viewer_types::{Frame, Pixels};

pub fn program(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, 1, data::make);
    open(&mut p, "Regions");
    p
}

pub fn rois(p: &mut Program) -> &mut super::Rois {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap().rois_mut()
}

pub fn study(p: &mut Program) -> &mut StudyView {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap()
}

pub fn settle(p: &mut Program) {
    until(p, "values", |a| view(a).is_some_and(StudyView::settled));
}

/// Takes a tool, and waits until the image can be drawn on.
pub fn take(p: &mut Program, key: Key) {
    p.key_press(key);
    p.step();
    until_described(p);
}

/// Until the images say enough about themselves to be drawn on.
pub fn until_described(p: &mut Program) {
    until(p, "description", |a| {
        let rois = view(a).unwrap().rois();
        rois.on_screen
            .iter()
            .all(|c| rois.images.facts(c.1.key).is_some())
    });
}

pub fn at(p: &mut Program, x: f64, y: f64) -> Pos2 {
    let tile = study(p).active_tile();
    rois(p).to_screen(tile, Point::new(x, y)).expect("an image")
}

pub fn button(p: &mut Program, pos: Pos2, pressed: bool, modifiers: Modifiers) {
    p.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    });
    p.step();
}

pub fn pull_with(p: &mut Program, points: &[(f64, f64)], modifiers: Modifiers) {
    let points: Vec<Pos2> = points.iter().map(|(x, y)| at(p, *x, *y)).collect();
    p.hover_at(points[0]);
    p.step();
    button(p, points[0], true, modifiers);
    for to in &points[1..] {
        p.hover_at(*to);
        p.step();
    }
    button(p, *points.last().unwrap(), false, modifiers);
}

/// Press at the first point, over the others, and let go at the last one.
pub fn pull(p: &mut Program, points: &[(f64, f64)]) {
    pull_with(p, points, Modifiers::NONE);
}

/// Clicks so far apart in time that they are no double click.
fn click(p: &mut Program, x: f64, y: f64) {
    p.input_mut().time = Some(p.ctx.input(|i| i.time) + 1.0);
    p.step();
    let pos = at(p, x, y);
    p.hover_at(pos);
    p.step();
    button(p, pos, true, Modifiers::NONE);
    button(p, pos, false, Modifiers::NONE);
}

pub fn last(p: &mut Program) -> Arc<Roi> {
    let tile = study(p).active_tile();
    rois(p).on_image(tile).last().cloned().expect("an ROI")
}

pub fn lines(p: &mut Program) -> Vec<String> {
    settle(p);
    let labels = &rois(p).labels;
    labels.iter().flat_map(|l| l.lines.clone()).collect()
}

fn near(a: Point, b: (f64, f64)) {
    let off = (a.x - b.0).hypot(a.y - b.1);
    assert!(off < 0.02, "{a:?} is not {b:?}");
}

fn frame(slice: u32) -> Frame {
    let pixels = (0..WIDTH * HEIGHT).map(|i| data::value(i % WIDTH, i / WIDTH, slice) as f32);
    Frame {
        width: WIDTH,
        height: HEIGHT,
        pixels: Pixels::Gray(pixels.collect::<Vec<_>>().into()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: Default::default(),
        voi_lut: None,
    }
}

/// How the image can lie on the screen.
#[derive(Clone, Copy, Debug)]
struct Lie {
    zoom: f64,
    flip: bool,
    turn: f64,
}

/// Nothing is left that a tool could take hold of.
fn clear(p: &mut Program) {
    let rois = rois(p);
    let key = rois.active_canvas().unwrap().key;
    let all = rois.document.rois(key).map(|(id, _)| Change::Remove { id });
    let all: Vec<Change> = all.collect();
    rois.document.apply(all).unwrap();
    p.step();
}

/// Draws one of every kind, and checks points and values against the library.
fn draw_all(p: &mut Program, lie: Lie) {
    study(p).apply(Command::Reset);
    study(p).apply(Command::SetZoom(Zoom::Scale(lie.zoom)));
    if lie.flip {
        study(p).apply(Command::FlipHorizontal);
    }
    study(p).apply(Command::SetRotation(lie.turn));
    p.step();
    p.step();
    let mm = Spacing::millimetres(SPACING[0], SPACING[1]).unwrap();
    let (a, b) = ((90.0, 70.0), (130.0, 100.0));
    let points = |p: &mut Program| last(p).shape.handles();

    clear(p);
    take(p, Key::L);
    pull(p, &[a, (100.0, 90.0), b]);
    let h = points(p);
    near(h[0], a);
    near(h[1], b);
    assert!(matches!(last(p).shape, Shape::Length { .. }));
    // 40 columns of 0.5 mm and 30 rows of 0.8 mm.
    let length = last(p).length(mm).unwrap();
    assert!(
        (length - 20.0_f64.hypot(24.0)).abs() < 0.02,
        "{length} {lie:?}"
    );

    clear(p);
    take(p, Key::W);
    pull(p, &[a, b]);
    assert!(matches!(last(p).shape, Shape::Arrow { .. }));
    near(points(p)[0], a);

    clear(p);
    take(p, Key::Q);
    pull(p, &[a, b]);
    let Shape::Rect { a: from, b: to } = last(p).shape else {
        panic!("{lie:?}")
    };
    near(from, a);
    near(to, b);

    clear(p);
    take(p, Key::C);
    pull(p, &[(100.0, 80.0), (120.0, 95.0)]);
    let Shape::Oval { center, rx, ry } = last(p).shape else {
        panic!("{lie:?}")
    };
    near(center, (100.0, 80.0));
    near(Point::new(rx, ry), (20.0, 15.0));

    clear(p);
    take(p, Key::A);
    for (x, y) in [(90.0, 70.0), (100.0, 100.0), (130.0, 100.0)] {
        click(p, x, y);
    }
    assert!(matches!(last(p).shape, Shape::Angle { .. }), "{lie:?}");
    let angle = angle_degrees(&last(p).shape, mm).unwrap();
    // The sides are (-5, -24) mm and (15, 0) mm.
    let by_hand = 180.0 - (24.0_f64 / 5.0).atan().to_degrees();
    assert!((angle - by_hand).abs() < 0.1, "{angle} {by_hand} {lie:?}");

    clear(p);
    take(p, Key::Y);
    for (x, y) in [(80.0, 70.0), (120.0, 70.0), (80.0, 100.0), (120.0, 90.0)] {
        click(p, x, y);
    }
    let Shape::Cobb { first, second } = last(p).shape else {
        panic!("{lie:?}")
    };
    near(first[1], (120.0, 70.0));
    near(second[0], (80.0, 100.0));

    for (key, closed) in [(Key::G, true), (Key::U, false)] {
        clear(p);
        take(p, key);
        let corners = [(80.0, 70.0), (120.0, 75.0), (110.0, 100.0), (85.0, 95.0)];
        for (x, y) in corners {
            click(p, x, y);
        }
        p.key_press(Key::Enter);
        p.step();
        let shape = last(p).shape.clone();
        assert_eq!(matches!(shape, Shape::ClosedPolygon(_)), closed);
        assert_eq!(matches!(shape, Shape::OpenPolygon(_)), !closed);
        for (h, c) in shape.handles().iter().zip(corners) {
            near(*h, c);
        }
        assert_eq!(shape.handles().len(), 4);
    }

    clear(p);
    take(p, Key::D);
    pull(
        p,
        &[(80.0, 70.0), (110.0, 72.0), (112.0, 95.0), (84.0, 96.0)],
    );
    assert!(matches!(last(p).shape, Shape::Pencil(_)), "{lie:?}");
    near(points(p)[1], (110.0, 72.0));

    clear(p);
    take(p, Key::X);
    click(p, 101.0, 83.0);
    let Shape::Point(point) = last(p).shape else {
        panic!("{lie:?}")
    };
    near(point, (101.0, 83.0));

    clear(p);
    take(p, Key::B);
    pull(p, &[(90.0, 80.0), (110.0, 80.0)]);
    let Shape::Brush(mask) = last(p).shape.clone() else {
        panic!("{lie:?}")
    };
    // Radius 5 around a line of 20 pixels. Pixel centres on the edge may go either way.
    assert!(mask.contains(90, 84) && mask.contains(110, 76) && mask.contains(114, 80));
    assert!(!mask.contains(100, 86) && !mask.contains(100, 74) && !mask.contains(116, 80));
    let before = mask.count();
    take(p, Key::E);
    pull(p, &[(100.0, 80.0), (100.0, 81.0)]);
    let Shape::Brush(mask) = last(p).shape.clone() else {
        panic!("{lie:?}")
    };
    assert!(mask.count() < before && !mask.contains(100, 80), "{lie:?}");

    clear(p);
    take(p, Key::T);
    click(p, 95.0, 90.0);
    let Shape::Text { at, .. } = last(p).shape else {
        panic!("{lie:?}")
    };
    near(at, (95.0, 90.0));
    p.key_press(Key::Escape);
    p.step();
}

#[test]
fn every_tool_draws_where_the_pointer_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    for lie in [
        Lie {
            zoom: 0.5,
            flip: false,
            turn: 0.0,
        },
        Lie {
            zoom: 1.0,
            flip: true,
            turn: 0.0,
        },
        Lie {
            zoom: 3.0,
            flip: false,
            turn: 0.0,
        },
        Lie {
            zoom: 3.0,
            flip: true,
            turn: 1.0,
        },
        Lie {
            zoom: 1.0,
            flip: false,
            turn: std::f64::consts::FRAC_PI_2,
        },
    ] {
        draw_all(&mut p, lie);
        assert_eq!(rois(&mut p).on_image(0).len(), 1, "{lie:?}");
        p.key_press(Key::Escape);
        p.step();
        p.key_press(Key::Escape);
        p.step();
        assert_eq!(rois(&mut p).tool(), None);
    }
}

#[test]
fn the_unit_of_lengths_follows_the_setting_at_once() {
    use crate::length::Unit;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::L);
    // 40 columns of 0.5 mm.
    pull(&mut p, &[(90.0, 70.0), (130.0, 70.0)]);
    let length = |p: &mut Program| {
        let all = lines(p);
        let found = all.iter().find(|l| l.starts_with("Length"));
        found.cloned().expect("a length")
    };
    assert!(length(&mut p).ends_with(" cm"));
    app(&mut p).settings_mut().program.length = Unit::Mm;
    p.run_steps(2);
    let text = length(&mut p);
    let number = text
        .strip_prefix("Length ")
        .and_then(|t| t.strip_suffix(" mm"));
    let number: f64 = number.expect("mm").parse().unwrap();
    assert!((number - 20.0).abs() < 0.05, "{text}");
    app(&mut p).settings_mut().program.length = Unit::Cm;
    p.run_steps(2);
    assert!(length(&mut p).ends_with(" cm"));
}

#[test]
fn values_are_those_of_the_library_with_units() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::Q);
    // Between pixels, so that it holds the columns 20 to 29 and the rows 40 to 44.
    pull(&mut p, &[(19.5, 39.5), (29.5, 44.5)]);
    let text = lines(&mut p);
    let roi = last(&mut p);
    let stats = roi
        .statistics(&frame(1), viewer_roi::Channel::Value)
        .unwrap();
    assert_eq!(stats.count, 50);
    // By hand: 2 * 24.5 - 42 + 10.
    assert!((stats.mean - 17.0).abs() < 1e-6, "{stats:?}");
    assert!(text.iter().any(|t| t.starts_with("Mean 17 HU")), "{text:?}");
    assert!(
        text.contains(&"Min 6  Max 28 HU  50 pixels".into()),
        "{text:?}"
    );
    // 10 columns of 0.5 mm by 5 rows of 0.8 mm.
    assert!(text.contains(&"Area 20.000 mm\u{b2}".into()), "{text:?}");

    // While it is moved, the old numbers are gone at once.
    p.key_press(Key::M);
    p.step();
    let from = at(&mut p, 24.0, 42.0);
    p.hover_at(from);
    p.step();
    button(&mut p, from, true, Modifiers::NONE);
    let to = at(&mut p, 64.0, 42.0);
    p.hover_at(to);
    p.step();
    p.step();
    let text: Vec<String> = rois(&mut p).labels[0].lines.clone();
    assert!(!text.iter().any(|t| t.contains("Mean")), "{text:?}");
    assert!(text.contains(&"Pixel values: \u{2026}".into()), "{text:?}");
    button(&mut p, to, false, Modifiers::NONE);
    let text = lines(&mut p);
    assert!(text.iter().any(|t| t.starts_with("Mean 97 HU")), "{text:?}");

    // The size of pixels at the detector, and none at all.
    for (series, unit) in [(1, "at the detector"), (2, "pixels")] {
        let id = study(&mut p).series_ids()[series];
        let a = app(&mut p);
        let v = view(a).unwrap().id;
        a.with_view(v, |view, services| view.show_series(0, id, services));
        settle(&mut p);
        take(&mut p, Key::L);
        pull(&mut p, &[(20.0, 20.0), (60.0, 50.0)]);
        let text = lines(&mut p);
        let wanted = match unit {
            "pixels" => "Length 50.0 pixels".to_owned(),
            _ => "Length 1.000 cm at the detector".to_owned(),
        };
        assert!(text.contains(&wanted), "{text:?}");
    }
}

#[test]
fn two_tiles_show_the_same_rois_and_undo_has_an_order() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = study(&mut p).series_ids()[0];
    let a = app(&mut p);
    let v = view(a).unwrap().id;
    a.set_layout(v, 1, 2);
    a.with_view(v, |view, services| view.show_series(1, id, services));
    settle(&mut p);
    take(&mut p, Key::L);
    pull(&mut p, &[(50.0, 50.0), (90.0, 80.0)]);
    p.step();
    assert_eq!(rois(&mut p).on_image(0), rois(&mut p).on_image(1));
    settle(&mut p);
    let labels = &rois(&mut p).labels;
    assert_eq!(labels.len(), 2);
    assert_eq!(labels[0].lines, labels[1].lines);

    take(&mut p, Key::Q);
    pull(&mut p, &[(60.0, 60.0), (100.0, 100.0)]);
    let count = |p: &mut Program| {
        p.step();
        rois(p).on_image(0).len()
    };
    assert_eq!(count(&mut p), 2);
    let command = |p: &mut Program, modifiers, key| {
        p.key_press_modifiers(modifiers, key);
        p.step();
    };
    command(&mut p, Modifiers::COMMAND, Key::Z);
    assert_eq!(count(&mut p), 1);
    command(&mut p, Modifiers::COMMAND, Key::Z);
    assert_eq!(count(&mut p), 0);
    command(&mut p, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    command(&mut p, Modifiers::COMMAND, Key::Y);
    assert_eq!(count(&mut p), 2);

    // Without a tool it is about the view, and the ROIs stay.
    while rois(&mut p).tool().is_some() {
        p.key_press(Key::Escape);
        p.step();
    }
    let inverted = |a: &App| view(a).unwrap().active().unwrap().viewport.state().invert;
    p.key_press(Key::I);
    p.step();
    assert!(inverted(app(&mut p)));
    command(&mut p, Modifiers::COMMAND, Key::Z);
    assert!(!inverted(app(&mut p)));
    assert_eq!(count(&mut p), 2);
}

#[test]
fn the_pointer_belongs_to_one_of_the_two() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    // The images have 1122 points, beside the list of the series.
    p.set_size(vec2(1232.0, 800.0));
    p.run_steps(4);
    settle(&mut p);
    let window = |p: &mut Program| {
        let v = view(app(p)).unwrap();
        v.active().unwrap().viewport.windowing().unwrap().window
    };
    let before = window(&mut p);
    take(&mut p, Key::L);
    pull(&mut p, &[(50.0, 50.0), (90.0, 80.0)]);
    assert_eq!(window(&mut p), before);
    // Nothing is there to erase, so the drag is one of the viewer.
    take(&mut p, Key::E);
    pull(&mut p, &[(150.0, 20.0), (190.0, 50.0)]);
    assert_ne!(window(&mut p), before);
    assert_eq!(rois(&mut p).on_image(0).len(), 1);

    // The values can be moved, and the image stays.
    p.key_press(Key::M);
    p.step();
    settle(&mut p);
    let before = window(&mut p);
    let label = rois(&mut p).labels[0].rect;
    crate::testing::drag(
        &mut p,
        PointerButton::Primary,
        label.center(),
        vec2(60.0, -40.0),
    );
    p.step();
    let moved = rois(&mut p).labels[0].rect;
    assert!((moved.center() - label.center() - vec2(60.0, -40.0)).length() < 1.0);
    assert_eq!(window(&mut p), before);

    // Another tool is refused with a reason at the pointer.
    take(&mut p, Key::Q);
    pull(&mut p, &[(-900.0, 20.0), (-900.0, 20.0)]);
    // A double click must not put one tile over the others.
    assert!(!view(app(&mut p)).unwrap().is_enlarged());
}

#[test]
fn names_and_colours_are_typed_as_they_are() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::T);
    click(&mut p, 60.0, 60.0);
    p.step();
    // The field for the text has the keyboard, so letters are no shortcuts.
    p.event(Event::Text(" for L & Q \u{e4}".into()));
    p.step();
    assert!(rois(&mut p).is_unsaved());
    p.key_press(Key::Enter);
    p.step();
    p.step();
    let Shape::Text { text, .. } = last(&mut p).shape.clone() else {
        panic!()
    };
    assert_eq!(text, "Text for L & Q \u{e4}");
    assert_eq!(rois(&mut p).tool(), Some(Tool::Text));
    p.get_by_label("Locked").click();
    p.step();
    p.step();
    assert!(last(&mut p).locked);
    // A locked ROI is not deleted.
    p.key_press(Key::Delete);
    p.step();
    assert_eq!(rois(&mut p).on_image(0).len(), 1);
}

/// On all images.
fn count(p: &mut Program) -> usize {
    let document = &rois(p).document;
    document.images().map(|i| document.rois(i).count()).sum()
}

#[test]
fn delete_takes_what_is_selected_whichever_images_are_known() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    for image in 0..data::SLICES as usize {
        study(&mut p).apply(Command::GoTo(image));
        p.step();
        settle(&mut p);
        take(&mut p, Key::Q);
        pull(&mut p, &[(40.0, 40.0), (60.0, 50.0)]);
        assert_eq!(count(&mut p), image + 1);
    }
    // All of them at once, which is one step.
    let slices = data::SLICES as usize;
    let roi = rois(&mut p);
    let images: Vec<_> = roi.document.images().collect();
    let all = images.iter().flat_map(|i| roi.document.rois(*i));
    let all: Vec<_> = all.map(|r| r.0).collect();
    assert_eq!(all.len(), slices);
    roi.editor.select(all);
    p.key_press(Key::Delete);
    p.step();
    assert_eq!(count(&mut p), 0);
    let roi = rois(&mut p);
    assert!(roi.editor.undo(&mut roi.document));
    assert_eq!(count(&mut p), slices);
    for left in (0..data::SLICES as usize).rev() {
        study(&mut p).apply(Command::GoTo(left));
        p.step();
        settle(&mut p);
        let key = rois(&mut p).on_screen[0].1.key;
        let id = rois(&mut p).document.rois(key).next().unwrap().0;
        rois(&mut p).editor.select([id]);
        p.key_press(Key::Delete);
        p.step();
        assert_eq!(count(&mut p), left);
    }
}

#[test]
fn marked_images_are_opened_together_from_the_list() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    // The button is in the line of tools, not in the menu at its end.
    p.set_size(vec2(1500.0, 800.0));
    let id = study(&mut p).id;
    let none = Modifiers::NONE;
    let open_with = |p: &mut Program, held: Modifiers, name: &str| {
        app(p).show_studies();
        p.run_steps(3);
        p.event(Event::ModifiersChanged(held));
        p.event(Event::PointerMoved(Pos2::new(600.0, 600.0)));
        p.run_steps(2);
        let at = p.get_by_label_contains(name).rect().center();
        p.hover_at(at);
        p.step();
        button(p, at, true, held);
        button(p, at, false, held);
        p.event(Event::ModifiersChanged(Modifiers::NONE));
        p.run_steps(2);
    };
    let both = "View all key images and images with ROIs";
    // Nothing is marked yet.
    open_with(&mut p, none, both);
    until(&mut p, "answer", |a| a.trouble.is_some());
    let text = "There are no key images and no images with ROIs in this selection.";
    p.get_by_label(text);

    let of = study(&mut p).study;
    assert_eq!(app(&mut p).open(of, None), Some(id));
    p.run_steps(3);
    settle(&mut p);
    take(&mut p, Key::L);
    pull(&mut p, &[(50.0, 50.0), (90.0, 80.0)]);
    while rois(&mut p).tool().is_some() {
        p.key_press(Key::Escape);
        p.step();
    }
    p.key_press(Key::End);
    p.step();
    let last = study(&mut p).active().unwrap().viewport.state().frame;
    assert!(last > 0);
    p.key_press(Key::K);
    p.run_steps(3);

    let images = |p: &mut Program| {
        settle(p);
        let content = study(p).active().unwrap();
        (
            content.viewport.frame_count(),
            content.row.description.clone(),
        )
    };
    // The ROI may not be saved yet, and counts all the same.
    open_with(&mut p, none, both);
    until(&mut p, "both", |a| {
        let content = view(a).unwrap().active();
        content.is_some_and(|c| c.row.id.0 < 0)
    });
    let found = (2, "Images with ROIs and key images".to_owned());
    assert_eq!(images(&mut p), found);
    assert_eq!(rois(&mut p).on_image(0).len(), 1);
    assert!(app(&mut p).trouble.is_none());
    // They may be of several series, which never become one thick image.
    let slab = crate::viewer::slab::Slab {
        kind: viewer_engine::SlabKind::Max,
        images: 2,
    };
    study(&mut p).slab_in(0, Some(slab)).unwrap();
    assert!(study(&mut p).active().unwrap().slab().is_none());

    // They come back after a new start.
    let saved = study(&mut p).save();
    until(&mut p, "saved", |a| !view(a).unwrap().rois().is_unsaved());
    app(&mut p).close_view(id);
    let id = app(&mut p).open(of, None).unwrap();
    app(&mut p).view_mut(id).unwrap().restore(saved);
    until(&mut p, "restored", |a| view(a).unwrap().settled());
    assert_eq!(images(&mut p), found);

    let now = |id: i64| move |a: &App| view(a).unwrap().active().is_some_and(|c| c.row.id.0 == id);
    open_with(&mut p, Modifiers::ALT, "View all key images");
    until(&mut p, "keys", now(-1));
    assert_eq!(images(&mut p), (1, "Key images".into()));
    assert!(study(&mut p).active().unwrap().is_key());
    // It stays on the screen when its mark is removed.
    p.key_press(Key::K);
    p.run_steps(20);
    assert_eq!(images(&mut p).0, 1);
    open_with(&mut p, Modifiers::SHIFT, "View all images with ROIs");
    until(&mut p, "ROIs", now(-2));
    assert_eq!(images(&mut p), (1, "Images with ROIs".into()));
    assert_eq!(rois(&mut p).on_image(0).len(), 1);
}

#[test]
fn two_rois_have_two_colours() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::L);
    pull(&mut p, &[(10.0, 10.0), (30.0, 10.0)]);
    pull_with(&mut p, &[(10.0, 30.0), (30.0, 30.0)], Modifiers::SHIFT);
    let all = rois(&mut p).on_image(0);
    assert_eq!(all.len(), 2);
    assert_ne!(all[0].color, all[1].color);
    // Without the setting all are as chosen.
    let own = &mut app(&mut p).settings_mut().viewer.rois;
    (own.color_in_turn, own.color) = (false, [0.0, 0.0, 1.0]);
    p.step();
    pull_with(&mut p, &[(10.0, 50.0), (30.0, 50.0)], Modifiers::SHIFT);
    assert_eq!(rois(&mut p).on_image(0)[2].color, [0.0, 0.0, 1.0]);
}

/// Wherever an ROI lies, and however many there are, their values leave the name, the sides, the
/// other texts and the controls free.
#[test]
fn values_cover_no_text_of_the_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = study(&mut p).series_ids()[0];
    let a = app(&mut p);
    let v = view(a).unwrap().id;
    a.set_layout(v, 1, 2);
    a.with_view(v, |view, services| view.show_series(1, id, services));
    settle(&mut p);
    let free = |p: &mut Program, wanted: usize, what: &str| {
        settle(p);
        let labels = &rois(p).labels;
        let cards: Vec<_> = labels.iter().map(|l| (l.tile, l.rect)).collect();
        assert_eq!(cards.len(), wanted, "{what}");
        let controls = crate::viewer::floating_places(&p.ctx);
        assert!(!controls.is_empty());
        for (tile, card) in cards {
            let content = study(p).tiles()[tile].content().unwrap();
            let written = content.cells()[0].written.iter();
            let texts = written.map(|(text, at)| (text.as_str(), *at));
            for (text, at) in texts.chain(controls.iter().map(|at| ("a control", *at))) {
                let both = at.intersect(card);
                let apart = both.width() < 1.0 || both.height() < 1.0;
                assert!(apart, "{what}, tile {tile}: {text} {at} below {card}");
            }
        }
    };
    let (w, h) = (f64::from(WIDTH), f64::from(HEIGHT));
    let places = (0..5).flat_map(|x| (0..5).map(move |y| (x, y)));
    let places = places.map(|(x, y)| [w, h].into_iter().zip([x, y]));
    let places: Vec<Vec<f64>> = places
        .map(|place| {
            place
                .map(|(size, i)| size * (0.1 + 0.2 * f64::from(i)))
                .collect()
        })
        .collect();
    let draw = |p: &mut Program, at: &[f64]| {
        rois(p).set_tool(Some(Tool::Oval));
        p.step();
        // Also where the values of another one are.
        let to = (at[0] + 16.0, at[1] + 12.0);
        pull_with(p, &[(at[0], at[1]), to], Modifiers::SHIFT);
    };
    for at in &places {
        draw(&mut p, at);
        free(&mut p, 2, &format!("{at:?}"));
        p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        settle(&mut p);
    }
    for (i, at) in places.iter().step_by(4).enumerate() {
        draw(&mut p, at);
        free(&mut p, 2 * (i + 1), &format!("{} at once", i + 1));
    }
}

/// With the events of a real mouse, and a tool that draws.
#[test]
fn ctrl_moves_and_alt_windows_while_a_tool_is_on() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::L);
    until_described(&mut p);
    let mut held = |keys: Modifiers| {
        let from = at(&mut p, 20.0, 20.0);
        let to = from + vec2(30.0, 12.0);
        let looks = |p: &mut Program| {
            let content = study(p).active().unwrap();
            let window = content.viewport.windowing().unwrap().window;
            let place = content.viewport.view().unwrap().center;
            (
                place,
                [window.center, window.width],
                rois(p).on_image(0).len(),
            )
        };
        let before = looks(&mut p);
        p.event(Event::ModifiersChanged(keys));
        for (pos, pressed) in [(from, Some(true)), (to, None), (to, Some(false))] {
            p.event(Event::PointerMoved(pos));
            if let Some(pressed) = pressed {
                p.event(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: keys,
                });
            }
            p.step();
        }
        p.event(Event::ModifiersChanged(Modifiers::NONE));
        p.step();
        let after = looks(&mut p);
        [
            before.0 != after.0,
            before.1 != after.1,
            before.2 != after.2,
        ]
    };
    let [moved, windowed, drawn] = [
        [true, false, false],
        [false, true, false],
        [false, false, true],
    ];
    assert_eq!(held(Modifiers::COMMAND), moved);
    assert_eq!(held(Modifiers::ALT), windowed);
    assert_eq!(held(Modifiers::NONE), drawn);
}

/// Everything that belongs to an ROI is in sight in a narrow window, and nothing comes over the
/// image while something is drawn on it.
#[test]
fn the_bar_is_whole_and_not_in_the_way() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::L);
    pull(&mut p, &[(40.0, 40.0), (90.0, 40.0)]);
    settle(&mut p);
    for width in [700.0, 830.0, 1000.0, 1600.0] {
        p.set_size(vec2(width, 760.0));
        rois(&mut p).set_tool(Some(Tool::Select));
        p.run_steps(4);
        let window = p.ctx.content_rect();
        // The dock, above the status line.
        p.hover_at(window.center_bottom() - vec2(0.0, 90.0));
        p.run_steps(3);
        let place = p.get_by_label("Locked").rect();
        p.hover_at(place.center());
        p.run_steps(3);
        for name in ["Locked", "Smooth", "Delete"] {
            // Its key is a part of the last one's name.
            let Some(there) = p.query_all_by_label_contains(name).next() else {
                assert_eq!(name, "Smooth");
                continue;
            };
            let there = there.rect();
            assert!(window.contains_rect(there), "{width}: {name} {there}");
            let bars = crate::viewer::places_taken(&p.ctx);
            assert!(
                bars.iter().any(|b| b.contains_rect(there)),
                "{width}: {name} {there} {bars:?}"
            );
        }
    }

    // The second of three clicks is where the bar would come.
    take(&mut p, Key::A);
    click(&mut p, 60.0, 60.0);
    let shown = |p: &Program| {
        p.query_by_label("Locked")
            .or(p.query_by_label("New ROIs"))
            .is_some()
    };
    assert!(!shown(&p));
    let low = p.ctx.content_rect().center_bottom() - vec2(0.0, 90.0);
    p.hover_at(low);
    p.run_steps(3);
    assert!(!shown(&p));
    p.key_press(Key::Escape);
    p.run_steps(3);
    p.hover_at(low);
    p.run_steps(3);
    assert!(shown(&p));
}

/// As if one drew all of these, in one colour and without names.
fn side_by_side() -> Vec<Shape> {
    let p = |x: f64, y: f64| Point::new(x, y);
    let round = |x: f64, y: f64, rx: f64, ry: f64| Shape::Oval {
        center: p(x, y),
        rx,
        ry,
    };
    vec![
        Shape::Length {
            a: p(10.0, 12.0),
            b: p(50.0, 32.0),
        },
        Shape::Arrow {
            head: p(100.0, 30.0),
            tail: p(70.0, 12.0),
        },
        Shape::Angle {
            a: p(120.0, 10.0),
            vertex: p(120.0, 35.0),
            b: p(155.0, 35.0),
        },
        Shape::Cobb {
            first: [p(165.0, 8.0), p(195.0, 12.0)],
            second: [p(165.0, 36.0), p(195.0, 30.0)],
        },
        Shape::Rect {
            a: p(9.5, 55.5),
            b: p(39.5, 70.5),
        },
        round(75.0, 65.0, 17.0, 10.0),
        Shape::ClosedPolygon(vec![
            p(110.0, 55.0),
            p(140.0, 58.0),
            p(135.0, 80.0),
            p(112.0, 76.0),
        ]),
        Shape::OpenPolygon(vec![
            p(155.0, 58.0),
            p(170.0, 75.0),
            p(180.0, 58.0),
            p(192.0, 75.0),
        ]),
        Shape::Pencil(vec![
            p(15.0, 105.0),
            p(30.0, 100.0),
            p(42.0, 112.0),
            p(30.0, 125.0),
            p(14.0, 118.0),
        ]),
        Shape::Point(p(75.0, 110.0)),
    ]
}

/// Each value is plainly beside its own ROI, or has a line that ends at that and goes through no
/// other values. How many there are, and how many have a line.
fn check_values(p: &mut Program, what: &str) -> (usize, usize) {
    settle(p);
    p.run_steps(5);
    let labels = rois(p).labels.clone();
    let (mut lines, mut crossed) = (0, 0);
    for (i, label) in labels.iter().enumerate() {
        let canvas = rois(p).on_screen.iter().find(|c| c.0 == label.tile);
        let canvas = canvas.unwrap().1.clone();
        // All that is drawn of them, worked out again.
        let away = |roi: &Roi, from: eframe::egui::Rect| {
            let mut least = f32::INFINITY;
            let mut parts = super::paint::paths(roi);
            if let Shape::Cobb { first, second } = &roi.shape {
                let middle =
                    |l: &[Point; 2]| Point::new((l[0].x + l[1].x) / 2.0, (l[0].y + l[1].y) / 2.0);
                parts.push(super::paint::Path {
                    points: vec![middle(first), middle(second)],
                    closed: false,
                });
            }
            for part in &mut parts {
                if part.closed {
                    part.points.push(part.points[0]);
                }
                for ends in part.points.windows(2) {
                    let [a, b] = [ends[0], ends[1]].map(|p| canvas.to_screen(p));
                    for i in 0..=200_u8 {
                        let at = a.lerp(b, f32::from(i) / 200.0);
                        least = least.min(from.distance_to_pos(at));
                    }
                }
            }
            if let Shape::Point(at) = &roi.shape {
                let r = roi.thickness + 4.0;
                least = (from.distance_to_pos(canvas.to_screen(*at)) - r).max(0.0);
            }
            least
        };
        let document = &rois(p).document;
        let own = document.get(label.id.unwrap()).unwrap();
        let all = document.rois(canvas.key);
        let others = all.filter(|(id, _)| Some(*id) != label.id);
        let next = others.map(|(_, roi)| away(roi, label.rect));
        let next = next.fold(f32::INFINITY, f32::min);
        let near = away(own, label.rect);
        let what = format!("{what}, tile {}: {:?}", label.tile, label.lines);
        let Some(tie) = label.tie else {
            assert!(near < next && near < 14.0, "{what} {near} {next}");
            continue;
        };
        lines += 1;
        let [from, _, to] = tie;
        let end = eframe::egui::Rect::from_min_max(from, from);
        // A length has a short line across each end.
        assert!(away(own, end) < 7.0, "{what} {from:?}");
        assert!(label.rect.distance_to_pos(to) < 0.1, "{what} {to:?}");
        for (n, other) in labels.iter().enumerate() {
            let is_other = n != i && other.tile == label.tile;
            let through = is_other && super::places::goes_through(tie, other.rect);
            // Where there is no room for the boxes themselves, there is none for lines either.
            let all = labels.iter().filter(|l| l.tile == label.tile);
            let all: Vec<_> = all.map(|l| l.rect).collect();
            let is_full = all.iter().enumerate().any(|(i, a)| {
                let mut next = all[i + 1..].iter();
                next.any(|b| a.intersect(*b).is_positive())
            });
            crossed += usize::from(through);
            assert!(!through || is_full, "{what} goes through {:?}", other.lines);
        }
    }
    println!(
        "{what}: {} values, {lines} lines, {crossed} crossed",
        labels.len()
    );
    (labels.len(), lines)
}

#[test]
fn values_beside_another_roi_have_a_line_to_their_own() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = study(&mut p).series_ids()[0];
    let near = |i: u32| Shape::Oval {
        center: Point::new(
            60.0 + f64::from(i % 3) * 26.0,
            45.0 + f64::from(i / 3) * 26.0,
        ),
        rx: 11.0,
        ry: 11.0,
    };
    let scenes = [
        ("every kind", side_by_side()),
        ("in rows", (0..9).map(near).collect()),
        ("alone", vec![near(4)]),
    ];
    for (rows, columns) in [(1, 1), (1, 2), (2, 2)] {
        let a = app(&mut p);
        let v = view(a).unwrap().id;
        a.set_layout(v, rows, columns);
        let tiles = (rows * columns) as usize;
        for tile in 0..tiles {
            a.with_view(v, |view, services| view.show_series(tile, id, services));
        }
        settle(&mut p);
        for (what, shapes) in &scenes {
            clear(&mut p);
            let key = rois(&mut p).active_canvas().unwrap().key;
            let all = shapes.iter().cloned().map(|shape| {
                let mut roi = Roi::new(shape);
                roi.color = [0.0, 1.0, 0.0];
                roi
            });
            rois(&mut p).document.load(key, all.collect::<Vec<_>>());
            let name = format!("{what} {rows}x{columns}");
            let (all, lines) = check_values(&mut p, &name);
            let shown = rois(&mut p).on_screen.iter().filter(|c| c.1.key == key);
            let shown = shown.count();
            assert!(all >= shown * (shapes.len() - 1).max(1), "{name}: {all}");
            if *what == "alone" && rows == 2 {
                assert_eq!(lines, 0, "{name}");
            }
        }
    }
}
