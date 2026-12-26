//! Windows, imports and the start of the program. Tests of a feature are in its folder.

use crate::app::App;
use crate::browser::{self, Importing, Request};
use crate::feature::{self, Command, FeatureTab, Kind};
use crate::handover::{self, Desk, Paths, Start};
use crate::session::Session;
use crate::settings::Settings;
use crate::tasks::{Message, Tasks};
use crate::testing::*;
use crate::viewer::{SavedView, StudyView, Tile, ViewRequest};
use eframe::egui::{self, Key, ViewportCommand, ViewportId};
use egui_kittest::kittest::{NodeT, Queryable};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use viewer_library::{Library, StopReason};

#[test]
fn closing_during_an_import_loses_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::base::make(&data, 400).unwrap();
    let library = folder.path().join("library");
    let mut p = start(library.clone(), vec![data.clone()]);
    until(&mut p, "library", App::library_open);
    p.step();
    app(&mut p).close();
    drop(p);

    // The threads of the first one let go of the library a moment later.
    drop(Library::open_within(&library, Duration::from_secs(10)).unwrap());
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

#[test]
fn a_library_that_has_lost_its_log_is_repaired() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::base::make(&data, 20).unwrap();
    let root = folder.path().join("library");
    let mut p = start(root.clone(), vec![data]);
    until(&mut p, "import", |a| a.report.is_some());
    app(&mut p).close();
    drop(p);
    drop(Library::open_within(&root, Duration::from_secs(10)).unwrap());
    // As in a library of an older version.
    std::fs::remove_dir_all(root.join("backups")).unwrap();
    // What is left without the log: a database without anything.
    std::fs::write(root.join("library.sqlite"), "").unwrap();

    let mut p = start(root.clone(), Vec::new());
    until(&mut p, "error", |a| a.library_error().is_some());
    p.get_by_label("The library is not complete");
    p.get_by_label_contains("It lists 0 images");
    p.get_by_label("Look at it, changing nothing").click();
    p.step();
    until(&mut p, "library", App::library_open);
    p.get_by_label("Library: only for reading");
    until(&mut p, "list", |a| a.browser.total() == Some(0));
    drop(p);

    let mut p = start(root, Vec::new());
    until(&mut p, "error", |a| a.library_error().is_some());
    p.get_by_label("Make the database again").click();
    p.step();
    until(&mut p, "library", App::library_open);
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    p.get_by_label_contains("Images that came back from their files: 64");
}

/// The end of the program makes a copy of the database, and it brings back what no file tells.
#[test]
fn a_lost_database_comes_back_from_the_copy() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::base::make(&data, 20).unwrap();
    let root = folder.path().join("library");
    let mut p = start(root.clone(), vec![data]);
    until(&mut p, "import", |a| a.report.is_some());
    let library = app(&mut p).library().unwrap().clone();
    library.create_album("Teaching").unwrap();
    drop(library);
    app(&mut p).close();
    drop(p);
    drop(Library::open_within(&root, Duration::from_secs(10)).unwrap());
    assert_eq!(root.join("backups").read_dir().unwrap().count(), 1);
    std::fs::write(root.join("library.sqlite"), "").unwrap();

    let mut p = start(root.clone(), Vec::new());
    until(&mut p, "error", |a| a.library_error().is_some());
    p.get_by_label_contains("It has a copy of its own from ");
    p.get_by_label("Make the database again").click();
    p.step();
    until(&mut p, "library", App::library_open);
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    p.get_by_label_contains("The database was made again from the copy of ");
    let albums = app(&mut p).library().unwrap().albums().unwrap();
    assert_eq!(albums[0].name, "Teaching");
}

/// The library itself is tested where it is made. Here it is what the user sees.
#[test]
fn an_older_library_is_only_upgraded_with_a_copy_or_an_answer() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("library");
    drop(Library::open(&root).unwrap());
    // As version 4 has left it.
    let older = || {
        let db = rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
        db.execute_batch(
            "DROP INDEX study_merged_into;
             DROP INDEX study_merged_root;
             ALTER TABLE study DROP COLUMN merged_into;
             ALTER TABLE study DROP COLUMN merged_root;
             ALTER TABLE study DROP COLUMN merged_at;
             ALTER TABLE study DROP COLUMN performing;
             ALTER TABLE study DROP COLUMN study_id;
             DROP TABLE space_measure;
             DROP INDEX patient_person;
             ALTER TABLE patient DROP COLUMN person;
             ALTER TABLE study DROP COLUMN comment_by;
             ALTER TABLE series DROP COLUMN comment_by;
             PRAGMA user_version = 4;",
        )
        .unwrap();
    };
    let end = |mut p: Program| {
        app(&mut p).close();
        drop(p);
        drop(Library::open_within(&root, Duration::from_secs(10)).unwrap());
    };
    older();
    let mut p = start(root.clone(), Vec::new());
    until(&mut p, "library", App::library_open);
    p.run_steps(2);
    p.set_size(egui::vec2(480.0, 640.0));
    p.run_steps(3);
    let said =
        p.get_by_label_contains("Its database as it was before is kept until the next upgrade");
    let text = said.accesskit_node().value().unwrap_or_default();
    let copy = text.rsplit_once("upgrade: ").unwrap().1.to_owned();
    assert!(Path::new(&copy).is_file(), "{copy}");
    // All of it is in the window.
    assert!(said.rect().right() <= 480.0 && said.rect().height() > 30.0);
    p.get_by_label("Close message").click();
    p.run_steps(2);
    assert!(
        p.query_by_label_contains("Its database as it was")
            .is_none()
    );
    end(p);

    // No copy can be made where a file is in the way.
    std::fs::remove_dir_all(root.join("backups")).unwrap();
    std::fs::write(root.join("backups"), "").unwrap();
    older();
    let mut p = start(root.clone(), Vec::new());
    for button in ["Try again", "Upgrade without a copy"] {
        until(&mut p, "question", |a| a.library_error().is_some());
        p.run_steps(2);
        p.get_by_label("The library was not upgraded");
        assert!(!app(&mut p).library_open());
        p.get_by_label(button).click();
        p.step();
    }
    until(&mut p, "library", App::library_open);
    p.run_steps(2);
    p.get_by_label_contains("There is no copy of its database from before.");
}

#[test]
fn cancelling_an_import_keeps_what_was_copied() {
    const SLICES: u32 = 500;
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make_test_data::base::make(&data, SLICES).unwrap();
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
    make_test_data::base::make(&data, SLICES).unwrap();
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
    make_test_data::base::make(&data, SLICES).unwrap();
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
    make_test_data::base::make(&data, SLICES).unwrap();
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "library", App::library_open);
    app(&mut p).folder_dialog = |_: &Tasks| {
        DIALOGS.set(DIALOGS.get() + 1);
        Ok(())
    };
    let click = |p: &mut Program| {
        p.get_by_label("Import a DICOM file or folder").click();
        p.run_steps(2);
        p.get_by_label("Import Folder…").click();
        p.run_steps(2);
        DIALOGS.get()
    };
    assert_eq!(click(&mut p), 1);
    // No second dialog while one is open.
    assert_eq!(click(&mut p), 1);

    app(&mut p).send(Message::Picked(Vec::new()));
    p.step();
    assert!(app(&mut p).importing().is_none() && app(&mut p).trouble.is_none());
    assert_eq!(click(&mut p), 2);

    app(&mut p).send(Message::Picked(vec![data.join("mr")]));
    until(&mut p, "import", |a| a.report.is_some());
    assert_eq!(app(&mut p).report.take().unwrap().summary.imported, 24);
    p.step();
    assert_eq!(click(&mut p), 3);

    // A dialog that cannot be shown is explained, and may work the next time.
    app(&mut p).send(Message::Picked(Vec::new()));
    app(&mut p).folder_dialog = |_: &Tasks| Err("no dialog".into());
    p.step();
    p.get_by_label("Import a DICOM file or folder").click();
    p.run_steps(2);
    p.get_by_label("Import Folder…").click();
    p.run_steps(2);
    assert_eq!(app(&mut p).trouble.as_deref(), Some("no dialog"));
    app(&mut p).folder_dialog = |_: &Tasks| {
        DIALOGS.set(DIALOGS.get() + 1);
        Ok(())
    };
    assert_eq!(click(&mut p), 4);
}

#[test]
fn studies_close_and_are_read_again_on_request() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0003");
    choose(&mut p, "Windows", "Layout 2 x 2");
    p.step();
    until(&mut p, "tiles", |a| view(a).unwrap().settled());
    p.get_by_label("Image 1 of 5").click();
    p.key_press(Key::ArrowDown);
    p.step();
    tool(&mut p, "Invert (I)");
    p.step();
    assert_eq!(shown(&mut p).0, 2);
    let state = |a: &App| {
        let v = view(a).unwrap();
        let tiles: Vec<_> = v.tiles().iter().map(Tile::series).collect();
        let active = v.active().unwrap().viewport.state().clone();
        (tiles, active)
    };
    let (series, before) = state(app(&mut p));
    let study = view(app(&mut p)).unwrap().study;

    // Nothing has changed, so everything looks the same afterwards.
    app(&mut p).browser_request(Request::StudyChanged(study));
    assert!(!view(app(&mut p)).unwrap().settled());
    until(&mut p, "read again", |a| view(a).unwrap().settled());
    assert_eq!(state(app(&mut p)), (series.clone(), before));
    assert!(shown(&mut p).2);

    // Another series is gone: its tile is empty, and the active one stays as it was.
    let library = Library::open(folder.path().join("library"));
    assert!(library.is_err(), "the program has it");
    let library = app(&mut p).library().unwrap().clone();
    let active = view(app(&mut p)).unwrap().active().unwrap().row.id;
    let gone = *series.iter().flatten().find(|s| **s != active).unwrap();
    library.delete_series(&[gone]).unwrap();
    app(&mut p).browser_request(Request::StudyChanged(study));
    until(&mut p, "read again", |a| view(a).unwrap().settled());
    let (now, _) = state(app(&mut p));
    assert!(!now.contains(&Some(gone)));
    assert_eq!(now.iter().flatten().count(), 3);
    assert_eq!(shown(&mut p).0, 2);

    // Only the studies that were named are closed, wherever they are.
    let first = view(app(&mut p)).unwrap().id;
    app(&mut p).tear_off(first);
    p.step();
    let other = (0..3).map(|i| app(&mut p).browser.row(i).unwrap().id);
    let other = other.collect::<Vec<_>>().into_iter().find(|s| *s != study);
    let second = app(&mut p).open(other.unwrap(), None).unwrap();
    until(&mut p, "study", |a| {
        a.view(second).is_some_and(StudyView::settled)
    });
    app(&mut p).browser_request(Request::CloseStudies(vec![study]));
    p.step();
    let a = app(&mut p);
    assert!(a.view(first).is_none() && a.view(second).is_some());
    assert_eq!(a.own_windows(), 0);
}

#[test]
fn settings_are_saved_and_the_list_follows_the_library() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0002");
    tool(&mut p, "None");
    p.step();
    let root = folder.path().join("library");
    let started = Instant::now();
    while Settings::load(&root).viewer.annotations {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    app(&mut p).settings_mut().viewer.annotations = true;
    app(&mut p).browser_request(Request::SaveSettings);
    while !Settings::load(&root).viewer.annotations {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }

    let id = view(app(&mut p)).unwrap().id;
    let library = app(&mut p).library().unwrap().clone();
    let study = app(&mut p).browser.row(0).unwrap().id;
    library.set_study_comment(study, "seen").unwrap();
    app(&mut p).view_request(id, ViewRequest::LibraryChanged);
    assert!(!app(&mut p).browser.settled());
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    let comments = (0..3).map(|i| app(&mut p).browser.row(i).unwrap().comment.clone());
    assert_eq!(comments.filter(|c| c == "seen").count(), 1);
}

/// What the program asked the system to do with a window in the last frame.
fn full_screen_commands(p: &Program, window: ViewportId) -> Vec<bool> {
    let commands = &p.output().viewport_output[&window].commands;
    let wanted = commands.iter().filter_map(|c| match c {
        ViewportCommand::Fullscreen(on) => Some(*on),
        _ => None,
    });
    wanted.collect()
}

#[test]
fn one_view_can_cover_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0002");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).view_request(id, ViewRequest::FullScreen(true));
    p.step();
    assert_eq!(full_screen_commands(&p, ViewportId::ROOT), [true]);
    // No tabs, but the images and the warning.
    assert!(p.query_by_label("Local Database").is_none());
    p.get_by_label("Image 1 of 24");
    p.get_by_label("Not for diagnostic use");
    p.key_press(Key::ArrowDown);
    p.step();
    assert_eq!(shown(&mut p).0, 2);

    app(&mut p).view_request(id, ViewRequest::FullScreen(false));
    p.step();
    assert_eq!(full_screen_commands(&p, ViewportId::ROOT), [false]);

    // The user leaves with the means of the system.
    app(&mut p).view_request(id, ViewRequest::FullScreen(true));
    let system = |p: &mut Program, on| {
        let info = p.input_mut().viewports.get_mut(&ViewportId::ROOT);
        info.unwrap().fullscreen = Some(on);
        p.step();
    };
    system(&mut p, false);
    assert!(app(&mut p).covers_screen(id), "the system takes a moment");
    system(&mut p, true);
    assert!(app(&mut p).covers_screen(id));
    system(&mut p, false);
    assert!(!app(&mut p).covers_screen(id));

    // Another study is opened.
    app(&mut p).view_request(id, ViewRequest::FullScreen(true));
    p.step();
    let study = view(app(&mut p)).unwrap().study;
    let other = (0..3).map(|i| app(&mut p).browser.row(i).unwrap().id);
    let other = other.collect::<Vec<_>>().into_iter().find(|s| *s != study);
    app(&mut p).open(other.unwrap(), None).unwrap();
    assert!(!app(&mut p).covers_screen(id));
    p.step();

    // A view that goes away leaves the screen.
    app(&mut p).view_request(id, ViewRequest::FullScreen(true));
    p.step();
    app(&mut p).view_request(id, ViewRequest::Close);
    p.step();
    assert_eq!(full_screen_commands(&p, ViewportId::ROOT), [false]);
    assert!(app(&mut p).view(id).is_none() && !app(&mut p).covers_screen(id));
}

const PROBE: FeatureTab = FeatureTab(Kind::Probe, 1);

fn ask(p: &mut Program, request: feature::Request) {
    app(p).with_features(|_, cx| cx.services.ask(request));
    p.step();
}

#[test]
fn a_feature_has_tabs_windows_and_answers() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    p.step();
    p.get_by_label("Probe status");
    let mut studies: Vec<_> = (0..3)
        .map(|i| app(&mut p).browser.row(i).unwrap().id)
        .collect();
    studies.sort();
    let mut imported = app(&mut p).features.probe.imported.clone();
    imported.sort();
    imported.dedup();
    assert_eq!(imported, studies);

    // A command from anywhere, which opens a tab.
    let command = Command::SendStudies(studies.clone());
    ask(&mut p, feature::Request::To(Kind::Probe, command.clone()));
    p.step();
    p.step();
    let calls = |p: &mut Program| std::mem::take(&mut app(p).features.probe.calls);
    assert_eq!(calls(&mut p), ["start".to_owned(), format!("{command:?}")]);
    assert_eq!(app(&mut p).feature_window(PROBE), Some(false));
    p.get_by_label("Probe tab 1");
    assert_eq!(app(&mut p).features.probe.last, Some((false, true, false)));
    p.get_by_label("Work of tab 1").click();
    until(&mut p, "answer", |a| a.features.probe.answers == [1]);

    // Into a native window and back, also when the user closes the window.
    ask(&mut p, feature::Request::TearOff(PROBE));
    p.step();
    assert_eq!(app(&mut p).feature_window(PROBE), Some(true));
    assert_eq!(app(&mut p).own_windows(), 1);
    assert_eq!(app(&mut p).features.probe.last, Some((true, true, false)));
    ask(&mut p, feature::Request::Dock(PROBE));
    p.step();
    assert_eq!(app(&mut p).feature_window(PROBE), Some(false));

    // It covers the screen until something else is asked for.
    ask(&mut p, feature::Request::FullScreen(PROBE, true));
    p.step();
    assert_eq!(app(&mut p).features.probe.last, Some((false, true, true)));
    assert!(p.query_by_label("Local Database").is_none());
    ask(&mut p, feature::Request::OpenStudy(studies[0], None));
    p.step();
    p.get_by_label("Local Database");
    assert_eq!(view(app(&mut p)).unwrap().study, studies[0]);

    ask(&mut p, feature::Request::Trouble("No connection".into()));
    p.get_by_label("No connection");
    ask(&mut p, feature::Request::StudyChanged(studies[0]));
    until(&mut p, "read again", |a| view(a).unwrap().settled());

    ask(&mut p, feature::Request::Close(PROBE));
    p.step();
    assert_eq!(app(&mut p).feature_window(PROBE), None);
    assert_eq!(calls(&mut p), ["closed 1"]);
}

/// What the program asked the system to do with the main window in the last frame.
fn close_commands(p: &Program) -> (bool, bool) {
    let commands = &p.output().viewport_output[&ViewportId::ROOT].commands;
    let has = |wanted| commands.contains(&wanted);
    (
        has(ViewportCommand::CancelClose),
        has(ViewportCommand::Close),
    )
}

pub fn close_main_window(p: &mut Program) {
    let info = p.input_mut().viewports.get_mut(&ViewportId::ROOT);
    info.unwrap().events.push(egui::ViewportEvent::Close);
    p.step();
    let info = p.input_mut().viewports.get_mut(&ViewportId::ROOT);
    info.unwrap().events.clear();
}

#[test]
fn closing_waits_for_features() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    app(&mut p).features.probe.busy = Some("Stopping a transfer");
    close_main_window(&mut p);
    assert_eq!(close_commands(&p), (true, false));
    p.get_by_label_contains("Stopping a transfer");
    p.get_by_label("Not for diagnostic use");
    p.step();
    assert_eq!(close_commands(&p), (false, false));
    let calls = &app(&mut p).features.probe.calls;
    assert_eq!(calls.iter().filter(|c| *c == "begin close").count(), 1);
    app(&mut p).features.probe.busy = None;
    // The other features may still be ending, such as the transfers.
    let started = Instant::now();
    loop {
        p.step();
        match close_commands(&p) {
            (false, true) => break,
            other => assert_eq!(other, (false, false)),
        }
        assert!(started.elapsed() < Duration::from_secs(20), "never closed");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Nothing is in the way any more.
    let started = Instant::now();
    app(&mut p).close();
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// A frame can take long, so none is drawn only to look whether the work has ended.
#[test]
fn closing_needs_no_other_frame_when_nothing_runs() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0002");
    let started = Instant::now();
    for kind in Kind::ALL {
        let feature = app(&mut p).features.get_mut(*kind);
        feature.begin_close();
        while feature.closing().is_some() {
            assert!(started.elapsed() < Duration::from_secs(20), "never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    // Neither does the copy of the database, which a busy disk makes slow: there is a new one.
    until(&mut p, "copy", |a| !a.backups.is_running());
    let library = app(&mut p).library().unwrap().clone();
    let copy = library.back_up(Duration::ZERO, &AtomicBool::new(false));
    copy.expect("a copy of the database");
    close_main_window(&mut p);
    // Not cancelled, so that eframe ends after this frame.
    assert_eq!(close_commands(&p), (false, false));
}

#[test]
fn a_second_import_keeps_the_first_report() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let first = app(&mut p).report.as_ref().unwrap().summary.imported;
    app(&mut p).import(vec![folder.path().join("data")]);
    p.step();
    until(&mut p, "second import", |a| a.importing().is_none());
    assert_eq!(app(&mut p).report.as_ref().unwrap().summary.imported, first);
    p.get_by_label("Close import summary").click();
    p.step();
    p.step();
    let report = app(&mut p).report.as_ref().expect("the second one");
    assert_eq!(
        (report.summary.imported, report.summary.duplicates),
        (0, first)
    );
    // The window takes its new size first.
    p.run_steps(5);
    p.get_by_label("Close import summary").click();
    p.step();
    p.step();
    assert!(app(&mut p).report.is_none());
}

#[test]
fn a_warning_of_a_feature_is_in_every_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0003");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).tear_off(id);
    app(&mut p).features.probe.warning = Some("Anybody can send");
    p.run_steps(3);
    assert_eq!(p.query_all_by_label("Anybody can send").count(), 2);
    app(&mut p).features.probe.warning = None;
    p.run_steps(3);
    assert!(p.query_by_label("Anybody can send").is_none());
}

/// Every feature has its own name, by which its tabs are found again after a restart.
#[test]
fn features_are_told_apart() {
    let features = feature::Features::default();
    let names = feature::Kind::ALL.iter().map(|k| features.get(*k).name());
    let names: std::collections::BTreeSet<_> = names.collect();
    assert_eq!(names.len(), feature::Kind::ALL.len());
    for kind in feature::Kind::ALL {
        let tab = crate::session::OpenTab {
            feature: crate::session::name(*kind),
            number: 4,
            own_window: None,
        };
        assert_eq!(tab.tab(), Some(feature::FeatureTab(*kind, 4)));
    }
}

/// The report must cover neither the image nor what is written on it, and stay in reach.
#[test]
fn an_import_report_never_lies_over_an_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    p.get_by_label("Close import summary");
    assert_eq!(app(&mut p).report.as_ref().unwrap().summary.failed, 1);
    let study = app(&mut p).browser.row(0).unwrap().id;
    app(&mut p).open(study, None).unwrap();
    until(&mut p, "study", |a| view(a).is_some_and(StudyView::settled));
    p.run_steps(3);
    assert!(p.query_by_label("Close import summary").is_none());

    p.get_by_label("Import finished with problems").click();
    p.run_steps(5);
    let report = crate::app::report_rect(&p.ctx).unwrap();
    let images: Vec<_> = p
        .get_all_by_label_contains("Image 1 of")
        .map(|n| n.rect())
        .collect();
    assert!(!images.is_empty());
    for image in images {
        assert!(!image.intersects(report), "{image} {report}");
    }

    // Closed, but not lost.
    p.get_by_label("Close import summary").click();
    p.run_steps(3);
    assert!(app(&mut p).report.is_none());
    p.get_by_label("Import problems").click();
    p.run_steps(3);
    p.get_by_label("Close import summary");
    app(&mut p).show_studies();
    p.run_steps(3);
    p.get_by_label("Close import summary");
}

#[test]
fn a_library_that_is_still_in_use_is_waited_for() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("library");
    let other = Library::open(&root).unwrap();
    let mut p = start(root.clone(), Vec::new());
    p.run_steps(20);
    p.get_by_label_contains("Opening the library");
    drop(other);
    until(&mut p, "library", App::library_open);

    // The one before does not end.
    let mut second = start(root, Vec::new());
    until(&mut second, "refusal", |a| a.library_error().is_some());
    second.get_by_label_contains("Another copy of the viewer is running");
    drop(p);
    second.get_by_label("Try again").click();
    second.step();
    until(&mut second, "library", App::library_open);
}

#[test]
fn what_is_open_comes_back_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("library");
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0003");
    let first = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(first, 2, 2);
    until(&mut p, "tiles", |a| view(a).unwrap().settled());
    app(&mut p).tear_off(first);
    // Not by a click, as the own window is drawn above the list here.
    let study = app(&mut p).session().studies[0].view.study();
    let other = (0..3).map(|i| app(&mut p).browser.row(i).unwrap().id);
    let other = other
        .collect::<Vec<_>>()
        .into_iter()
        .find(|s| Some(*s) != study);
    let second = app(&mut p).open(other.unwrap(), None).unwrap();
    until(&mut p, "second study", |a| {
        a.view(second).is_some_and(StudyView::settled)
    });
    app(&mut p).features.probe.answers = vec![7];
    ask(&mut p, feature::Request::Show(PROBE));
    p.step();
    let mut before = app(&mut p).session();
    assert_eq!((before.studies.len(), before.tabs.len()), (2, 1));
    assert_eq!(before.front, Some(2));
    assert!(before.studies[0].own_window.is_some() && before.studies[1].own_window.is_none());
    before.import_stopped = true;
    before.save(&root).unwrap();
    let text = std::fs::read_to_string(root.join("viewer-session.json")).unwrap();
    assert!(!text.contains("EX-") && !text.contains("Example"), "{text}");
    drop(p);

    let saved = Session::take(&root).unwrap();
    assert_eq!(saved, before);
    assert!(Session::take(&root).is_none(), "it is used once");
    HOLD.set(true);
    let mut p = start(root, Vec::new());
    p.step();
    app(&mut p).restore_when_open(saved);
    HOLD.set(false);
    // The other study is behind a tab, where nothing is loaded.
    until(&mut p, "restored", |a| {
        let shown = a.first_own_window().and_then(|id| a.view(id));
        shown.is_some_and(StudyView::settled)
    });
    let now = app(&mut p).session();
    assert_eq!(now.studies.len(), 2);
    for (now, before) in now.studies.iter().zip(&before.studies) {
        // What is behind a tab has not been drawn, so its size is not known.
        let known = |view: &SavedView| view.without_measures(|_| now.own_window.is_none());
        assert_eq!(known(&now.view), known(&before.view));
        assert_eq!(now.own_window.is_some(), before.own_window.is_some());
    }
    assert_eq!((&now.tabs, now.front), (&before.tabs, before.front));
    assert_eq!(app(&mut p).own_windows(), 1);
    let calls = &app(&mut p).features.probe.calls;
    assert_eq!(calls[..2], ["start", "restore {\"answers\":[7]}"]);
    p.get_by_label_contains("the program started again. A running import was stopped");
    p.get_by_label("Close message").click();
    p.step();
    assert!(app(&mut p).copy_notice.is_none());

    // Nothing of it exists, or the file is damaged.
    let gone = r#"{ "studies": [{ "view": { "version": 1, "study": 99999 } }, 5], "front": 40 }"#;
    assert!(serde_json::from_str::<Session>(gone).is_err());
    let gone = gone
        .replace(", 5]", "]")
        .replace("99999 }", "99999 }, \"own_window\": null");
    let gone: Session = serde_json::from_str(&gone).unwrap();
    app(&mut p).restore(gone);
    p.step();
    // In both windows.
    assert_eq!(p.query_all_by_label("Not for diagnostic use").count(), 2);
}

/// A program with the made-up studies on the disk and none in the library.
fn with_nothing(folder: &Path) -> (Program, PathBuf) {
    let data = folder.join("data");
    make_test_data::base::make(&data, SLICES).unwrap();
    let mut p = start(folder.join("library"), Vec::new());
    until(&mut p, "library", App::library_open);
    (p, data)
}

fn open_paths(p: &mut Program, paths: &[PathBuf]) {
    app(p).open_paths(paths.to_vec());
    p.step();
    until(p, "the files", |a| !a.is_opening());
    p.step();
}

fn open_studies(p: &mut Program) -> Vec<String> {
    let studies: Vec<_> = app(p).views().map(|v| v.study).collect();
    let library = app(p).library().unwrap();
    let name = |s| library.study(s).unwrap().unwrap().modalities.join("+");
    studies.into_iter().map(name).collect()
}

#[test]
fn paths_open_their_study() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, data) = with_nothing(folder.path());

    // A file. All went well, so there is nothing to read.
    open_paths(&mut p, &[data.join("mr/03.dcm")]);
    assert_eq!(open_studies(&mut p), ["MR"]);
    assert!(app(&mut p).report.is_none());
    assert!(app(&mut p).shows_a_study());

    // The same again, with the rest of its folder, which is another way to the same study.
    app(&mut p).show_studies();
    open_paths(&mut p, &[data.join("mr")]);
    assert_eq!(open_studies(&mut p), ["MR"]);
    assert!(app(&mut p).shows_a_study());
    app(&mut p).show_studies();
    open_paths(&mut p, &[data.join("mr/03.dcm"), data.join("mr/04.dcm")]);
    assert!(app(&mut p).shows_a_study());
    assert!(app(&mut p).report.is_none());

    // Several studies: the list, and what was imported.
    open_paths(&mut p, std::slice::from_ref(&data));
    assert!(!app(&mut p).shows_a_study());
    assert_eq!(open_studies(&mut p), ["MR"]);
    let summary = app(&mut p).report.take().unwrap().summary;
    assert_eq!((summary.duplicates, summary.failed), (24, 1));
    // Also when all of them were there before.
    let two = [data.join("ct/0001.dcm"), data.join("mr/03.dcm")];
    let mr = app(&mut p).views().next().unwrap().study;
    app(&mut p).open(mr, None);
    open_paths(&mut p, &two);
    assert!(!app(&mut p).shows_a_study());
    app(&mut p).report = None;

    // Nothing that could be opened. The damaged file names a study that is in the library.
    for wrong in ["notes.txt", "damaged/cut-off.dcm", "not there.dcm"] {
        app(&mut p).open(mr, None);
        open_paths(&mut p, &[data.join(wrong)]);
        assert!(!app(&mut p).shows_a_study(), "{wrong}");
        assert!(app(&mut p).report.take().is_some(), "{wrong}");
    }
    assert_eq!(open_studies(&mut p), ["MR"]);
    // Next to an image that is fine, the problem is told.
    open_paths(&mut p, &[data.join("mr/03.dcm"), data.join("notes.txt")]);
    assert!(app(&mut p).shows_a_study());
    assert!(app(&mut p).report.is_some());
}

#[test]
fn another_start_opens_its_paths_here() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, data) = with_nothing(folder.path());
    let library = folder.path().join("library");
    app(&mut p).set_desk(Desk::wait(&library));
    let paths = |open: Vec<PathBuf>| Paths {
        open,
        import: Vec::new(),
        link: None,
    };
    let hand_over = |paths: Paths| {
        let began = Instant::now();
        while !matches!(handover::begin(&library, &paths), Ok(Start::HandedOver)) {
            assert!(began.elapsed() < Duration::from_secs(60));
        }
    };

    // While it asks something, is busy with an import, and does not draw.
    app(&mut p).import(vec![data.join("mixed")]);
    until(&mut p, "a study", |a| a.report.is_some());
    app(&mut p).report = None;
    until(&mut p, "list", |a| a.browser.total() == Some(1));
    let first = app(&mut p).browser.row(0).unwrap().id;
    app(&mut p).browser.select(0, first);
    app(&mut p).browser.ask_delete();
    p.step();
    assert!(app(&mut p).browser.asks());
    app(&mut p).import(vec![data.join("ct"), data.join("ct-coronal")]);
    p.step();
    hand_over(paths(vec![data.join("mr/01.dcm")]));
    hand_over(paths(vec![data.join("mr/02.dcm")]));
    until(&mut p, "both", |a| {
        a.views().count() == 1 && !a.is_opening()
    });
    assert_eq!(open_studies(&mut p), ["MR"]);
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    assert!(app(&mut p).browser.asks(), "the question is still there");

    let front = |p: &Program| {
        let output = p.output();
        let root = &output.viewport_output[&ViewportId::ROOT];
        root.commands.contains(&ViewportCommand::Focus)
            && root.commands.contains(&ViewportCommand::Minimized(false))
    };
    p.step();
    assert!(!front(&p));
    // Without paths it only comes to the front.
    hand_over(Paths::default());
    p.step();
    assert!(front(&p));

    // Nothing is taken any more when the program ends.
    app(&mut p).close();
    assert!(matches!(
        handover::begin(&library, &paths(vec![data.join("ct")])),
        Ok(Start::Alone(_))
    ));
}

#[test]
fn a_series_beside_the_images_opens_in_another_feature() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, data) = with_nothing(folder.path());
    open_paths(&mut p, &[data.join("mr")]);
    until(&mut p, "images", App::views_settled);
    p.step();
    let study = app(&mut p).views().next().unwrap().study;
    let series = app(&mut p).library().unwrap().series(study).unwrap();
    let name = browser::series_title(&series[0]);
    let card = p.query_all_by_label_contains(&name).next().unwrap();
    card.click_secondary();
    p.step();
    p.step();
    p.get_by_label("Open in MPR").click();
    p.step();
    p.step();
    assert!(app(&mut p).features.mpr.window(1).is_some());
}
