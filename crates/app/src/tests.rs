//! The program without a GPU: clicks, keys and drags against a library of made-up images.

use crate::app::App;
use crate::viewer::{State, StudyView, Tile, ViewId};
use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use viewer_library::Library;

#[path = "../examples/make_test_data.rs"]
#[allow(dead_code)]
mod make_test_data;

const SLICES: u32 = 20;

type Program = Harness<'static, Option<App>>;

fn start(library: PathBuf, import: Vec<PathBuf>) -> Program {
    Harness::builder()
        .with_size([1200.0, 800.0])
        .build_ui_state(
            move |ui, app: &mut Option<App>| {
                let app = app.get_or_insert_with(|| {
                    App::new(ui.ctx(), library.clone(), import.clone()).expect("threads start")
                });
                app.logic(ui.ctx());
                app.ui(ui);
            },
            None,
        )
}

/// A program with the made-up studies.
fn with_studies(folder: &Path) -> Program {
    let data = folder.join("data");
    make_test_data::make(&data, SLICES).unwrap();
    let mut p = start(folder.join("library"), vec![data]);
    until(&mut p, "import", |a| a.report.is_some());
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    p
}

fn app(p: &mut Program) -> &mut App {
    p.state_mut().as_mut().expect("the app has started")
}

fn until(p: &mut Program, what: &str, done: impl Fn(&App) -> bool) {
    let started = Instant::now();
    loop {
        p.step();
        let a = app(p);
        if done(a) && (a.browser.settled() || !a.library_open()) {
            p.step();
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn view(a: &App) -> Option<&StudyView> {
    (1..100).rev().find_map(|n| a.view(ViewId(n)))
}

/// Opens a study by clicking its row and pressing Enter.
fn open(p: &mut Program, name: &str) {
    p.get_by_label_contains(name).click();
    p.step();
    p.key_press(Key::Enter);
    until(p, "study", |a| view(a).is_some_and(StudyView::settled));
}

/// Image number from 1, width of the window, and whether that image is really shown.
fn shown(p: &mut Program) -> (usize, f64, bool) {
    until(p, "image", |a| view(a).is_some_and(StudyView::settled));
    let content = view(app(p)).unwrap().active().expect("an open series");
    let number = content.viewport.state().frame + 1;
    let width = content.viewport.windowing().map_or(0.0, |w| w.window.width);
    let is_shown = content.shown().map(|(i, _)| i + 1) == Some(number);
    (number, width, is_shown)
}

fn wheel(p: &mut Program, lines: f32, modifiers: Modifiers) {
    p.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, lines),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers,
    });
    p.step();
}

fn drag(p: &mut Program, button: PointerButton, from: Pos2, by: egui::Vec2) {
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    p.hover_at(from);
    p.step();
    p.event(press(from, true));
    p.step();
    for part in [0.5, 1.0] {
        p.hover_at(from + by * part);
        p.step();
    }
    p.event(press(from + by, false));
    p.step();
}

#[test]
fn import_search_and_filter() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let report = app(&mut p).report.take().unwrap();
    assert_eq!(report.title(), "Import finished with problems");
    // The file that was cut off, and the text file.
    assert_eq!((report.summary.failed, report.summary.not_dicom), (1, 1));
    p.step();

    p.get_by_role(egui::accesskit::Role::TextInput).focus();
    p.step();
    p.get_by_role(egui::accesskit::Role::TextInput)
        .type_text("bruno");
    p.step();
    until(&mut p, "name", |a| a.browser.total() == Some(1));
    assert_eq!(app(&mut p).browser.row(0).unwrap().patient_id, "EX-0002");
    p.get_by_label("Clear search").click();
    p.step();
    until(&mut p, "all", |a| a.browser.total() == Some(3));
    app(&mut p).browser.search("EX-0003");
    until(&mut p, "id", |a| a.browser.total() == Some(1));
    app(&mut p).browser.search("nobody");
    until(&mut p, "none", |a| a.browser.total() == Some(0));
    p.get_by_label_contains("No study matches");
    app(&mut p).browser.search("");
    app(&mut p).browser.filter_modality(Some("MR".into()));
    until(&mut p, "modality", |a| a.browser.total() == Some(1));
    app(&mut p).browser.filter_modality(None);

    // By number of images, both ways.
    p.get_by_label("Sort by Images").click();
    p.step();
    until(&mut p, "sorted", |a| a.browser.row(0).is_some());
    let first = app(&mut p).browser.row(0).unwrap().patient_id.clone();
    p.get_by_label("Sort by Images").click();
    p.step();
    until(&mut p, "sorted", |a| a.browser.row(0).is_some());
    assert_ne!(first, app(&mut p).browser.row(0).unwrap().patient_id);
}

#[test]
fn open_scroll_and_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0001");
    assert_eq!(shown(&mut p), (1, 400.0, true));

    for (key, number) in [
        (Key::End, 20),
        (Key::ArrowDown, 20),
        (Key::ArrowUp, 19),
        (Key::PageUp, 9),
        (Key::Home, 1),
        (Key::ArrowUp, 1),
    ] {
        p.key_press(key);
        p.step();
        assert_eq!(shown(&mut p), (number, 400.0, true), "{key:?}");
    }

    let image = p.get_by_label("Image 1 of 20").rect();
    p.hover_at(image.center());
    p.step();
    wheel(&mut p, -3.0, Modifiers::NONE);
    assert_eq!(shown(&mut p).0, 4);
    wheel(&mut p, 1.0, Modifiers::NONE);
    assert_eq!(shown(&mut p).0, 3);

    // Zooming keeps the slice, and the point under the pointer.
    let at = image.center() + vec2(60.0, -40.0);
    p.hover_at(at);
    p.step();
    let under = |p: &mut Program| {
        let v = &view(app(p)).unwrap().active().unwrap().viewport;
        let at = at - image.min;
        let map = v.view().unwrap().screen_to_pixel(v.size());
        (
            map.apply([at.x, at.y].map(f64::from)),
            v.view().unwrap().zoom,
        )
    };
    let (before, zoom) = under(&mut p);
    for _ in 0..5 {
        wheel(&mut p, 2.0, Modifiers::COMMAND);
    }
    // egui spreads zooming over several passes.
    p.run_steps(60);
    let (after, larger) = under(&mut p);
    assert!(larger > zoom * 1.05, "{zoom} {larger}");
    assert!((before[0] - after[0]).abs() < 0.01 && (before[1] - after[1]).abs() < 0.01);
    assert_eq!(shown(&mut p).0, 3);

    let center = image.center();
    drag(&mut p, PointerButton::Primary, center, vec2(80.0, 0.0));
    let (number, width, _) = shown(&mut p);
    assert!(number == 3 && width > 400.0, "{number} {width}");
    drag(&mut p, PointerButton::Secondary, center, vec2(50.0, 30.0));
    let (moved, same) = under(&mut p);
    assert_eq!(same, larger);
    assert!(moved[0] < after[0] && moved[1] < after[1]);

    p.get_by_label("Invert (I)").click();
    p.step();
    let state = |p: &mut Program| {
        let v = &view(app(p)).unwrap().active().unwrap().viewport;
        v.state().clone()
    };
    assert!(state(&mut p).invert);
    p.get_by_label("Reset (R)").click();
    p.step();
    assert!(!state(&mut p).invert);
    assert_eq!(shown(&mut p).1, 400.0);
    assert!((under(&mut p).1 - zoom).abs() < 1e-9);
}

#[test]
fn layouts_windows_and_a_broken_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0003");
    p.get_by_label("Layout 2 x 2").click();
    p.step();
    until(&mut p, "tiles", |a| {
        let v = view(a).unwrap();
        v.tiles().len() == 4 && v.settled()
    });
    let four = |a: &App| {
        let v = view(a).unwrap();
        let series: Vec<_> = v.tiles().iter().filter_map(Tile::series).collect();
        let shown = v.tiles().iter().filter_map(Tile::content);
        (series, shown.filter(|c| c.shown().is_some()).count())
    };
    let (mut series, images) = four(app(&mut p));
    series.sort_by_key(|s| s.0);
    series.dedup();
    assert_eq!((series.len(), images), (4, 4));

    // The keys act on the tile that was clicked. Its third image is damaged.
    p.get_by_label("Image 1 of 5").click();
    p.step();
    for (number, good) in [(2, true), (3, false), (4, true)] {
        p.key_press(Key::ArrowDown);
        p.step();
        let (now, _, is_shown) = shown(&mut p);
        assert_eq!((now, is_shown), (number, good));
        let v = view(app(&mut p)).unwrap();
        let failed = matches!(v.active().unwrap().state(), State::Failed(_));
        assert_eq!(failed, !good);
        let others = v.tiles().iter().filter_map(Tile::content);
        assert!(others.filter(|c| c.state() == State::Shown).count() >= 3);
        if !good {
            p.get_by_label_contains("Image 3 of 5 cannot be shown");
        }
    }

    // A series from the list onto the first tile.
    let onto = p.get_by_label("Image 4 of 5").rect().center();
    let from = p.get_by_label_contains("Multi-frame").rect().center();
    drag(&mut p, PointerButton::Primary, from, onto - from);
    until(&mut p, "dropped", |a| view(a).unwrap().settled());
    assert_eq!(p.query_all_by_label("Image 1 of 10").count(), 2);

    // Its own window and back keep what is shown.
    let id = view(app(&mut p)).unwrap().id;
    for _ in 0..3 {
        app(&mut p).tear_off(id);
        p.step();
        assert!(app(&mut p).is_torn_off(id));
        app(&mut p).dock(id);
        p.step();
        assert_eq!(view(app(&mut p)).unwrap().tiles().len(), 4);
    }
    assert_eq!(p.query_all_by_label("Image 1 of 10").count(), 2);
    app(&mut p).close_view(id);
    p.step();
    assert!(view(app(&mut p)).is_none());
}

#[test]
fn closing_during_an_import_loses_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::make(&data, 400).unwrap();
    let library = folder.path().join("library");
    let mut p = start(library.clone(), vec![data.clone()]);
    until(&mut p, "library", App::library_open);
    p.step();
    app(&mut p).close();
    drop(p);

    // The threads of the first one let go of the library a moment later.
    let stopped = Instant::now();
    while let Err(e) = Library::open(&library) {
        assert!(stopped.elapsed() < Duration::from_secs(10), "{e}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut p = start(library, vec![data]);
    until(&mut p, "import", |a| a.report.is_some());
    let s = app(&mut p).report.take().unwrap().summary;
    assert_eq!((s.stopped, s.failed), (None, 1));
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    let files: u32 = (0..3)
        .map(|i| app(&mut p).browser.row(i).unwrap().image_count)
        .sum();
    assert_eq!(files, 400 + 12 + 24 + 3 + 5);
}

#[test]
fn a_library_that_cannot_be_opened_is_explained() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("file");
    std::fs::write(&file, "in the way").unwrap();
    let mut p = start(file, Vec::new());
    until(&mut p, "error", |a| a.library_error().is_some());
    p.get_by_label_contains("The library cannot be opened");
    p.get_by_label("Try again");
    p.get_by_label("Not for diagnostic use");
}
