//! The program without a GPU: clicks, keys and drags against a library of made-up images.

use crate::app::App;
use crate::browser::Importing;
use crate::tasks::{Message, Tasks};
use crate::viewer::{State, StudyView, Tile, ViewId};
use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_library::{Library, StopReason};

#[path = "../examples/make_test_data.rs"]
#[allow(dead_code)]
mod make_test_data;

const SLICES: u32 = 20;

thread_local! {
    /// Results wait in the queue while this is set, and frames are drawn all the same.
    static HOLD: Cell<bool> = const { Cell::new(false) };
}

type Program = Harness<'static, Option<App>>;

fn start(library: PathBuf, import: Vec<PathBuf>) -> Program {
    Harness::builder()
        .with_size([1200.0, 800.0])
        .build_ui_state(
            move |ui, app: &mut Option<App>| {
                let app = app.get_or_insert_with(|| {
                    App::new(ui.ctx(), library.clone(), import.clone()).expect("threads start")
                });
                if !HOLD.get() {
                    app.logic(ui.ctx());
                }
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

/// Files of the made-up studies that can be imported, with this many CT slices.
fn good_files(slices: u32) -> u64 {
    u64::from(slices) + 12 + 24 + 3 + 5
}

fn images_in_list(p: &mut Program) -> u64 {
    let total = app(p).browser.total().unwrap();
    let rows = (0..total).map(|i| u64::from(app(p).browser.row(i).unwrap().image_count));
    rows.sum()
}

#[test]
fn cancelling_an_import_keeps_what_was_copied() {
    const SLICES: u32 = 1500;
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::make(&data, SLICES).unwrap();
    let mut p = start(folder.path().join("library"), vec![data.clone()]);
    let copied = |a: &App| a.importing().is_some_and(|i| Importing::done(i) > 0);
    until(&mut p, "first files", copied);
    let button = p.get_by_label("Cancel import");
    assert!(!button.accesskit_node().is_disabled());
    button.click();
    p.step();
    // Drawn without new results, so that the import cannot have ended yet.
    HOLD.set(true);
    p.step();
    assert!(
        p.get_by_label("Cancel import")
            .accesskit_node()
            .is_disabled()
    );
    p.get_by_label_contains("Stopping the import");
    HOLD.set(false);

    until(&mut p, "end", |a| a.report.is_some());
    p.get_by_label("Import cancelled");
    assert!(p.query_by_label("Cancel import").is_none());
    let summary = app(&mut p).report.take().unwrap().summary;
    assert_eq!(summary.stopped, Some(StopReason::Cancelled));
    let kept = summary.imported;
    assert!(0 < kept && kept < good_files(SLICES), "{kept}");
    until(&mut p, "list", |a| a.browser.total().is_some_and(|n| n > 0));
    assert_eq!(images_in_list(&mut p), kept);

    app(&mut p).import(vec![data]);
    until(&mut p, "the rest", |a| a.report.is_some());
    let summary = app(&mut p).report.take().unwrap().summary;
    assert_eq!((summary.stopped, summary.failed), (None, 1));
    assert_eq!(summary.imported + kept, good_files(SLICES));
    assert_eq!(summary.duplicates, kept);
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    assert_eq!(images_in_list(&mut p), good_files(SLICES));
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        unreachable!("only the path is used")
    }
}

/// The user lets go of files over the window.
fn drop_files(p: &mut Program, paths: &[PathBuf]) {
    for path in paths {
        let file: egui::DroppedFileHandle = Arc::new(Dropped(path.clone()));
        p.input_mut().dropped_files.push(file);
    }
    p.step();
}

#[test]
fn dropped_files_and_folders_are_imported() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::make(&data, SLICES).unwrap();
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "library", App::library_open);
    drop_files(&mut p, &[data.join("mixed/colour.dcm"), data.join("mr")]);
    until(&mut p, "import", |a| a.report.is_some());
    let summary = app(&mut p).report.take().unwrap().summary;
    assert_eq!((summary.imported, summary.failed), (1 + 24, 0));
    until(&mut p, "list", |a| a.browser.total() == Some(2));

    // Nothing is imported twice, because the drop lasts one frame only.
    p.run_steps(5);
    assert!(app(&mut p).importing().is_none() && app(&mut p).report.is_none());
}

#[test]
fn files_dropped_too_early_are_not_lost() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::make(&data, SLICES).unwrap();
    // The answer that the library is open stays in the queue.
    HOLD.set(true);
    let mut p = start(folder.path().join("library"), Vec::new());
    p.step();
    p.get_by_label_contains("Opening the library");
    drop_files(&mut p, &[data.join("mr")]);
    assert!(!app(&mut p).library_open());
    HOLD.set(false);
    until(&mut p, "import", |a| a.report.is_some());
    let summary = app(&mut p).report.take().unwrap().summary;
    assert_eq!(summary.imported, 24);

    let file = folder.path().join("file");
    std::fs::write(&file, "in the way").unwrap();
    let mut p = start(file, Vec::new());
    until(&mut p, "error", |a| a.library_error().is_some());
    drop_files(&mut p, &[data.join("mr")]);
    assert!(app(&mut p).trouble.is_some());
    p.step();
    p.get_by_label_contains("Nothing was imported");
}

thread_local! {
    static DIALOGS: Cell<u32> = const { Cell::new(0) };
}

#[test]
fn the_folder_dialog_can_be_used_again() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::make(&data, SLICES).unwrap();
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "library", App::library_open);
    app(&mut p).folder_dialog = |_: &Tasks| {
        DIALOGS.set(DIALOGS.get() + 1);
        Ok(())
    };
    let click = |p: &mut Program| {
        p.get_by_label("Import folder").click();
        p.run_steps(2);
        DIALOGS.get()
    };
    assert_eq!(click(&mut p), 1);
    // No second dialog while one is open.
    assert_eq!(click(&mut p), 1);

    app(&mut p).send(Message::Picked(None));
    p.step();
    assert!(app(&mut p).importing().is_none() && app(&mut p).trouble.is_none());
    assert_eq!(click(&mut p), 2);

    app(&mut p).send(Message::Picked(Some(data.join("mr"))));
    until(&mut p, "import", |a| a.report.is_some());
    assert_eq!(app(&mut p).report.take().unwrap().summary.imported, 24);
    p.step();
    assert_eq!(click(&mut p), 3);

    // A dialog that cannot be shown is explained, and may work the next time.
    app(&mut p).send(Message::Picked(None));
    app(&mut p).folder_dialog = |_: &Tasks| Err("no dialog".into());
    p.step();
    p.get_by_label("Import folder").click();
    p.run_steps(2);
    assert_eq!(app(&mut p).trouble.as_deref(), Some("no dialog"));
    app(&mut p).folder_dialog = |_: &Tasks| {
        DIALOGS.set(DIALOGS.get() + 1);
        Ok(())
    };
    assert_eq!(click(&mut p), 4);
}
