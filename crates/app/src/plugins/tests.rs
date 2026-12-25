//! The program with small plug-ins that are written as text here. The examples in `plugins/`
//! are tested in the crate `viewer-plugin`, and in the program by the part `plugins` of
//! `--flow`.

use super::*;
use crate::app::App;
use crate::testing::*;
use eframe::egui;
use egui_kittest::kittest::Queryable;
use std::path::Path;
use viewer_dicom_core::DicomFile;
use viewer_engine::{CancelToken, FrameSource};
use viewer_library::SeriesId;
use viewer_types::Pixels;

pub const SIDE: usize = 64;
pub const IMAGES: usize = 6;

const IMPORTS: &str = r#"
  (import "viewer_v1" "input_length" (func $input_length (result i32)))
  (import "viewer_v1" "input_read" (func $input_read (param i32)))
  (import "viewer_v1" "frame_read" (func $frame_read (param i32 i32 i32)))
  (import "viewer_v1" "frame_write" (func $frame_write (param i32 i32 i32)))
  (import "viewer_v1" "output" (func $output (param i32 i32)))
"#;

/// Each value is halved: -1000 becomes -500, and 45 becomes 22.5.
pub const HALF: &str = r#"
  (func (export "run") (local $image i32) (local $at i32)
    (loop $images
      (call $frame_read (local.get $image) (i32.const 0) (i32.const 4096))
      (local.set $at (i32.const 0))
      (loop $pixels
        (f32.store (local.get $at)
          (f32.mul (f32.load (local.get $at)) (f32.const 0.5)))
        (local.set $at (i32.add (local.get $at) (i32.const 4)))
        (br_if $pixels (i32.lt_u (local.get $at) (i32.const 16384))))
      (call $frame_write (local.get $image) (i32.const 0) (i32.const 4096))
      (local.set $image (i32.add (local.get $image) (i32.const 1)))
      (br_if $images (i32.lt_u (local.get $image) (i32.const 6)))))
"#;

/// The same for the image that is asked for, which is the first one here.
pub const HALF_OF_ONE: &str = r#"
  (func (export "run") (local $at i32)
    (call $frame_read (i32.const 0) (i32.const 0) (i32.const 4096))
    (loop $pixels
      (f32.store (local.get $at)
        (f32.mul (f32.load (local.get $at)) (f32.const 0.5)))
      (local.set $at (i32.add (local.get $at) (i32.const 4)))
      (br_if $pixels (i32.lt_u (local.get $at) (i32.const 16384))))
    (call $frame_write (i32.const 0) (i32.const 0) (i32.const 4096)))
"#;

const ENDLESS: &str = r#"(func (export "run") (loop br 0))"#;

/// Says "yes" when the input has a patient, or else "no".
const WHO: &str = r#"
  (data (i32.const 60000) "{\"message\":\"yes\"}{\"message\":\"no\"}")
  (data (i32.const 60100) "\"patient\":{")
  (func $is_at (param $at i32) (result i32) (local $n i32)
    (loop $letters
      (if (i32.ne (i32.load8_u (i32.add (local.get $at) (local.get $n)))
                  (i32.load8_u (i32.add (i32.const 60100) (local.get $n))))
        (then (return (i32.const 0))))
      (local.set $n (i32.add (local.get $n) (i32.const 1)))
      (br_if $letters (i32.lt_u (local.get $n) (i32.const 11))))
    (i32.const 1))
  (func (export "run") (local $at i32)
    (call $input_read (i32.const 0))
    (loop $all
      (if (call $is_at (local.get $at))
        (then (call $output (i32.const 60000) (i32.const 17)) (return)))
      (local.set $at (i32.add (local.get $at) (i32.const 1)))
      (br_if $all (i32.lt_u (local.get $at) (call $input_length))))
    (call $output (i32.const 60017) (i32.const 16)))
"#;

const ROI: &str = r#"
  (data (i32.const 0) "{\"rois\":[{\"image\":0,\"name\":\"Found\",\"shape\":{\"oval\":{\"center\":[20,30],\"radii\":[5,8]}}}]}")
  (func (export "run") (call $output (i32.const 0) (i32.const 87)))
"#;

pub const TABLE: &str = r#"
  (data (i32.const 0) "{\"table\":{\"title\":\"Sizes\",\"columns\":[{\"name\":\"What\"},{\"name\":\"Size\",\"unit\":\"mm\",\"decimals\":1}],\"rows\":[[\"=A1\",2.25]]}}")
  (func (export "run") (call $output (i32.const 0) (i32.const 118)))
"#;

/// All files below a folder, with what is in them.
pub fn files(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => out.extend(files(&path)),
            false => out.push((path.clone(), std::fs::read(&path).unwrap())),
        }
    }
    out.sort();
    out
}

/// `more` of the manifest, and the file that would be installed.
pub fn made(folder: &Path, name: &str, more: &str, functions: &str) -> PathBuf {
    let text = format!("(module {IMPORTS} (memory (export \"memory\") 1) {functions})");
    let module = wat::parse_str(text).unwrap();
    let manifest = format!(
        r#"{{"interface":1,"id":"{name}","name":"{name}","version":"1.5",
            "author":"Test",{more}}}"#
    );
    let package = viewer_plugin::pack(manifest.as_bytes(), &module, None, None).unwrap();
    let path = folder.join(format!("{name}.vplug"));
    std::fs::write(&path, package).unwrap();
    path
}

fn program(folder: &Path) -> Program {
    let make = |data: &Path| make_test_data::plugins::make(data, SIDE, IMAGES as u32);
    let mut p = with_data(folder, 1, make);
    app(&mut p).with_features(|f, _| {
        f.plugins.dialog = |_, _| Err("no dialogs in tests".into());
    });
    p
}

fn manager(p: &mut Program) {
    show_menu_bar(p);
    choose(p, "Plugins", "Plugins Manager\u{2026}");
    settle(p);
}

pub fn settle(p: &mut Program) {
    p.run_steps(4);
    until(p, "plug-ins", |a| {
        a.features.plugins.settled() && view(a).is_none_or(StudyView::settled)
    });
    p.run_steps(4);
}

/// The manager is in front of the list.
pub fn open_study(p: &mut Program) {
    app(p).request(Request::ShowStudies);
    p.run_steps(4);
    open(p, "EX-9100");
}

/// Through the page, with the button.
pub fn install(p: &mut Program, path: &Path) {
    if app(p).features.plugins.page.is_none() {
        manager(p);
    }
    app(p).features.plugins.choose(path.to_owned());
    p.run_steps(3);
    p.get_by_label("Install").click();
    settle(p);
}

pub fn plugins(p: &mut Program) -> &mut Plugins {
    &mut app(p).features.plugins
}

pub fn run(p: &mut Program, name: &str, with_view: bool) {
    let study = app(p).browser.row(0).unwrap().id;
    run_on(p, name, study, with_view);
}

pub fn run_on(p: &mut Program, name: &str, study: StudyId, with_view: bool) {
    let offers = plugins(p).offers();
    let offer = offers.iter().find(|o| o.title.starts_with(name)).unwrap();
    let view = view(app(p)).map(|v| v.id).filter(|_| with_view);
    let command = Command::RunPlugin {
        hash: offer.hash.clone(),
        study,
        view,
    };
    app(p).request(Request::To(Kind::Plugins, command));
    settle(p);
}

/// The panel of the window with images, or of the last tab.
pub fn panel(p: &mut Program) -> &mut Panel {
    let view = view(app(p)).map(|v| v.id);
    let plugins = plugins(p);
    match plugins.floating.is_empty() {
        true => plugins.at_work(None).unwrap(),
        false => plugins.at_work(view).unwrap(),
    }
}

pub fn message(p: &mut Program) -> Option<String> {
    panel(p).message().map(str::to_owned)
}

pub fn values(a: &mut App, series: SeriesId) -> Vec<Vec<f32>> {
    let entries = a.with_features(|_, cx| cx.services.library.frame_entries(series));
    let entries = entries.unwrap().unwrap();
    let read = |e: &viewer_library::FrameEntry| {
        let frame = crate::films::source().decode(&e.source, &CancelToken::default());
        match frame.unwrap().frame.pixels {
            Pixels::Gray(values) => values.to_vec(),
            Pixels::Rgba8(_) => panic!("in colour"),
        }
    };
    entries.iter().map(read).collect()
}

pub const FILTER: &str = r#""kind":"imageFilter","works_on":"series","gives":["images"]"#;
pub const ONE: &str = r#""kind":"imageFilter","works_on":"image","gives":["images"]"#;
pub const MESSAGE: &str = r#""kind":"other","works_on":"image","gives":["message"],"seconds":1"#;

#[test]
fn the_manager_installs_after_a_question_and_keeps_decisions() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    manager(&mut p);
    p.get_by_label("No plug-in is installed.");
    p.get_by_label_contains("cannot run on Windows");
    p.get_by_label_contains("never downloads one");

    // A question first, with who made it and what it may do.
    let path = made(folder.path(), "Half", FILTER, HALF);
    plugins(&mut p).choose(path.clone());
    p.run_steps(3);
    p.get_by_label("by Test");
    p.get_by_label("Version 1.5");
    p.get_by_label_contains("have not checked this plug-in");
    let hash = viewer_plugin::Package::read(&std::fs::read(&path).unwrap());
    let hash = hash.unwrap().hash;
    p.get_by_label_contains(&hash[..32]);
    assert!(plugins(&mut p).installed().is_empty());
    p.get_by_label("Cancel").click();
    settle(&mut p);
    assert!(plugins(&mut p).installed().is_empty());
    assert!(!folder.path().join("library/plugins").exists());

    install(&mut p, &path);
    assert_eq!(plugins(&mut p).offers().len(), 1);
    p.get_by_label_contains("Half 1.5 is installed");
    p.get_by_label("Not checked by the makers of this program");

    // Off means that it is in no menu, also after a new start.
    p.get_by_label("Switched on").click();
    settle(&mut p);
    assert!(plugins(&mut p).offers().is_empty());
    drop(p);
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "start", |a| a.library_open());
    settle(&mut p);
    assert_eq!(plugins(&mut p).installed().len(), 1);
    assert!(plugins(&mut p).offers().is_empty());

    manager(&mut p);
    p.get_by_label("Remove\u{2026}").click();
    p.run_steps(3);
    p.get_by_label("Remove").click();
    settle(&mut p);
    assert!(plugins(&mut p).installed().is_empty());

    // Something else than a plug-in.
    let other = folder.path().join("other.zip");
    std::fs::write(&other, b"PK\x03\x04 nothing").unwrap();
    plugins(&mut p).choose(other);
    p.run_steps(3);
    p.get_by_label_contains("The file was not installed");
}

#[test]
fn a_filter_has_a_preview_and_makes_a_new_series() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    for (name, kind, functions) in [("Half", FILTER, HALF), ("One", ONE, HALF_OF_ONE)] {
        let path = made(folder.path(), name, kind, functions);
        install(&mut p, &path);
    }
    open_study(&mut p);
    let before = files(&folder.path().join("library/files"));
    let study = view(app(&mut p)).unwrap();
    let old = study.active().unwrap().row.id;
    let frame = study.subject().unwrap().frame.unwrap();
    let original = values(app(&mut p), old);
    assert_eq!(original.len(), IMAGES);

    // One image: the preview is in sight, and the tools still have the original.
    run(&mut p, "One", true);
    let study = view(app(&mut p)).unwrap();
    assert!(study.shows_preview());
    let (_, shown) = study.active().unwrap().shown().unwrap();
    let Pixels::Gray(shown) = &shown.frame.pixels else {
        panic!("in colour");
    };
    let half: Vec<f32> = original[0].iter().map(|v| v / 2.0).collect();
    assert_eq!(**shown, *half);
    let subject = study.subject().unwrap().frame.unwrap();
    assert!(Arc::ptr_eq(&subject, &frame), "the original");
    let marks = study.active().unwrap().cells()[0].preview_text();
    assert_eq!(marks.unwrap(), "PREVIEW: One 1.5, not saved");
    // Another image has its own one.
    p.key_press(egui::Key::ArrowDown);
    settle(&mut p);
    let study = view(app(&mut p)).unwrap();
    assert!(study.shows_preview());
    let (n, shown) = study.active().unwrap().shown().unwrap();
    let Pixels::Gray(shown) = &shown.frame.pixels else {
        panic!("in colour");
    };
    assert_eq!((n, shown[7]), (1, original[1][7] / 2.0));
    // Away and back before the other one is made, and after something has taken it away.
    p.key_press(egui::Key::ArrowUp);
    p.run_steps(1);
    p.key_press(egui::Key::ArrowDown);
    settle(&mut p);
    let study = view(app(&mut p)).unwrap();
    assert!(study.shows_preview());
    let id = study.id;
    app(&mut p).with_view(id, |view, _| view.set_preview(None));
    p.run_steps(1);
    settle(&mut p);
    let study = view(app(&mut p)).unwrap();
    assert!(study.shows_preview());
    p.get_by_label("Close the plug-in").click();
    settle(&mut p);
    let study = view(app(&mut p)).unwrap();
    assert!(!study.has_preview() && !study.shows_preview());

    run(&mut p, "Half", true);
    p.get_by_label("Make series").click();
    settle(&mut p);
    assert_eq!(panel(&mut p).error(), None);
    let new = panel(&mut p).new_series().expect("a new series");
    let after = values(app(&mut p), new);
    assert_eq!(after.len(), IMAGES);
    for (a, b) in after.iter().flatten().zip(original.iter().flatten()) {
        assert!((a - b / 2.0).abs() < 0.03, "{a} is not half of {b}");
    }
    // What was there is still there, byte by byte, and only the new images came.
    let now = files(&folder.path().join("library/files"));
    assert_eq!(now.len(), before.len() + IMAGES);
    assert!(before.iter().all(|f| now.contains(f)));
    let old_uid = |f: &DicomFile| f.metadata().series_instance_uid.clone();
    let first = DicomFile::open(&before[0].0).unwrap();
    for (path, _) in now.iter().filter(|f| !before.contains(f)) {
        let file = DicomFile::open(path).unwrap();
        let text = |tag| {
            let element = file.data_set().get(tag).expect("the element");
            element.to_str().unwrap().trim_end().to_owned()
        };
        use dicom_dictionary_std::tags;
        assert_eq!(text(tags::IMAGE_TYPE), "DERIVED\\SECONDARY");
        assert!(text(tags::SERIES_DESCRIPTION).contains("Half 1.5 (not for diagnostic use)"));
        assert!(text(tags::DERIVATION_DESCRIPTION).contains("plug-in Half 1.5"));
        assert_ne!(old_uid(&file), old_uid(&first));
        assert!(file.data_set().get(tags::SOURCE_IMAGE_SEQUENCE).is_some());
    }
    assert!(
        !folder
            .path()
            .join("library/plugin-saving")
            .join("x")
            .exists()
    );
    let left = std::fs::read_dir(folder.path().join("library/plugin-saving"));
    assert_eq!(left.map_or(0, Iterator::count), 0, "work files are gone");
}

#[test]
fn an_endless_plug_in_is_ended_and_the_manager_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let path = made(folder.path(), "Endless", MESSAGE, ENDLESS);
    install(&mut p, &path);
    open_study(&mut p);
    run(&mut p, "Endless", true);
    p.get_by_label("Run").click();
    settle(&mut p);
    let error = panel(&mut p).error().unwrap().to_owned();
    assert_eq!(error, "The plug-in took longer than 1 s and was ended.");
    let noted = plugins(&mut p).installed()[0].entry.error.clone();
    assert_eq!(noted.as_deref(), Some(error.as_str()));
    // Stopped by the user is no fault of it.
    panel(&mut p).begin();
    until(&mut p, "running", |a| {
        a.features
            .plugins
            .floating
            .values()
            .any(|p| p.running().is_some())
    });
    let running = panel(&mut p).running().cloned().unwrap();
    running.stop();
    settle(&mut p);
    assert_eq!(panel(&mut p).error(), Some("Stopped."));
    // And the program goes on.
    p.key_press(egui::Key::ArrowDown);
    p.step();
    assert_eq!(shown(&mut p).0, 2);
}

#[test]
fn the_patient_is_only_told_when_the_user_allowed_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let asks = format!("{MESSAGE},\"patient\":true");
    for (name, more, allowed) in [
        ("NotAsked", MESSAGE, true),
        ("NotAllowed", asks.as_str(), false),
        ("Allowed", asks.as_str(), true),
    ] {
        let path = made(folder.path(), name, more, WHO);
        if plugins(&mut p).page.is_none() {
            manager(&mut p);
        }
        plugins(&mut p).choose(path);
        plugins(&mut p).agree(allowed);
        settle(&mut p);
    }
    open_study(&mut p);
    for (name, answer) in [("NotAsked", "no"), ("NotAllowed", "no"), ("Allowed", "yes")] {
        run(&mut p, name, true);
        panel(&mut p).begin();
        settle(&mut p);
        assert_eq!(message(&mut p).as_deref(), Some(answer), "{name}");
    }
}

#[test]
fn of_merged_studies_the_patient_of_the_images_is_told() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let rows = [0, 1].map(|i| app(&mut p).browser.row(i).unwrap().clone());
    let [into, other] = &rows;
    assert_ne!(into.patient_id, other.patient_id);
    let theirs = library.series(other.id).unwrap();
    let theirs = theirs.iter().find(|s| s.frame_count > 0).unwrap().id;
    library.merge_studies(into.id, &[other.id]).unwrap();
    let id = |of| {
        let scope = work::scope(
            &library,
            into.id,
            of,
            &Default::default(),
            &Default::default(),
        );
        scope.unwrap().patient.id
    };
    assert_eq!(id(work::Of::Series(theirs)), other.patient_id);
    // Each study without the images of the other one.
    assert_eq!(id(work::Of::Study(into.id)), into.patient_id);
    assert_eq!(id(work::Of::Study(other.id)), other.patient_id);
}

#[test]
fn rois_are_added_with_the_name_of_the_plug_in_and_can_be_undone() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let more = r#""kind":"roiTool","works_on":"image","gives":["rois"]"#;
    let path = made(folder.path(), "Finder", more, ROI);
    install(&mut p, &path);
    open_study(&mut p);
    run(&mut p, "Finder", true);
    panel(&mut p).begin();
    settle(&mut p);
    assert_eq!(panel(&mut p).error(), None);
    let rois = view(app(&mut p)).unwrap().rois().on_image(0);
    assert_eq!(rois.len(), 1);
    assert_eq!(rois[0].name, "Found [Finder 1.5]");
    assert!(rois[0].comments.contains("Not for diagnostic use"));
    let viewer_roi::Shape::Oval { center, rx, ry } = rois[0].shape else {
        panic!("another shape");
    };
    assert_eq!((center.x, center.y, rx, ry), (20.0, 30.0, 5.0, 8.0));
    p.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    p.run_steps(3);
    assert!(view(app(&mut p)).unwrap().rois().on_image(0).is_empty());
}

#[test]
fn a_table_over_a_study_needs_no_window_with_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let more = r#""kind":"database","works_on":"study","gives":["table"]"#;
    let path = made(folder.path(), "Sizes", more, TABLE);
    install(&mut p, &path);
    run(&mut p, "Sizes", false);
    p.get_by_label("Works on the study, 11 images");
    panel(&mut p).begin();
    settle(&mut p);
    p.get_by_label("Size (mm)");
    p.get_by_label("Copy").click();
    p.step();
    let copied = p
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
    let expected = "Made by the plug-in Sizes 1.5. Not for diagnostic use.\r\n\
         What,Size (mm)\r\n'=A1,2.2\r\n";
    assert_eq!(copied.as_deref(), Some(expected));
}

/// Of 8000 rows only those in sight are drawn.
#[test]
fn a_long_table_does_not_slow_the_window_down() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let rows = vec!["[7]"; 8000].join(",");
    let json =
        format!(r#"{{"table":{{"title":"Long","columns":[{{"name":"N"}}],"rows":[{rows}]}}}}"#);
    let path = made(folder.path(), "Long", TABLES, &gives(&json));
    install(&mut p, &path);
    run(&mut p, "Long", false);
    panel(&mut p).begin();
    settle(&mut p);
    assert_eq!(panel(&mut p).table().unwrap().rows.len(), 8000);
    let drawn = p.query_all_by_label("7").count();
    assert!((5..60).contains(&drawn), "{drawn} rows are drawn");
}

/// A module whose only work is to give this result.
fn gives(json: &str) -> String {
    let data = json.replace('"', "\\\"");
    let length = json.len();
    format!(
        r#"(data (i32.const 0) "{data}")
           (func (export "run") (call $output (i32.const 0) (i32.const {length})))"#
    )
}

const TABLES: &str = r#""kind":"database","works_on":"study","gives":["table"]"#;

#[test]
fn an_image_does_not_get_more_rois_with_each_run() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let one = r#"{"image":0,"shape":{"point":[9,9]}}"#;
    let json = format!(r#"{{"rois":[{}]}}"#, vec![one; 120].join(","));
    let more = r#""kind":"roiTool","works_on":"image","gives":["rois"]"#;
    let path = made(folder.path(), "Many", more, &gives(&json));
    install(&mut p, &path);
    open_study(&mut p);
    run(&mut p, "Many", true);
    panel(&mut p).begin();
    settle(&mut p);
    assert_eq!(panel(&mut p).error(), None);
    panel(&mut p).begin();
    settle(&mut p);
    let why = panel(&mut p).error().unwrap().to_owned();
    let expected = "The result of the plug-in is not used: image 1 would have more than 200 ROIs.";
    assert_eq!(why, expected);
    assert_eq!(view(app(&mut p)).unwrap().rois().on_image(0).len(), 120);
}

/// The library is opened on another computer, which has no decisions about it.
#[test]
fn a_library_from_elsewhere_asks_again() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let asks = format!("{MESSAGE},\"patient\":true");
    let path = made(folder.path(), "Who", &asks, WHO);
    manager(&mut p);
    plugins(&mut p).choose(path);
    plugins(&mut p).agree(true);
    settle(&mut p);
    assert_eq!(plugins(&mut p).offers().len(), 1);
    drop(p);
    let decisions = folder
        .path()
        .join("library/viewer-plugins-of-a-script.json");
    std::fs::remove_file(decisions).unwrap();

    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "start", |a| a.library_open());
    settle(&mut p);
    assert!(plugins(&mut p).offers().is_empty());
    manager(&mut p);
    p.get_by_label_contains("It was installed on another computer");
    p.get_by_label("Look at it\u{2026}").click();
    until(&mut p, "file", |a| {
        a.features
            .plugins
            .page
            .as_ref()
            .is_some_and(page::Page::asks)
    });
    p.run_steps(3);
    assert!(plugins(&mut p).offers().is_empty(), "only asked");
    p.get_by_label_contains("It asks for the name, ID");
    p.get_by_label("Install").click();
    settle(&mut p);
    assert_eq!(plugins(&mut p).offers().len(), 1);
    let one = &plugins(&mut p).installed()[0];
    assert!(one.agreed && !one.entry.patient, "not allowed this time");
}

#[test]
fn another_plug_in_with_the_same_name_is_told() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let path = made(folder.path(), "Half", FILTER, HALF);
    install(&mut p, &path);
    let text = format!("(module {IMPORTS} (memory (export \"memory\") 1) {HALF})");
    let module = wat::parse_str(text).unwrap();
    let manifest = format!(
        r#"{{"interface":1,"id":"other","name":"HAL-F","version":"2","author":"Else",{FILTER}}}"#
    );
    let package = viewer_plugin::pack(manifest.as_bytes(), &module, None, None).unwrap();
    let path = folder.path().join("other.vplug");
    std::fs::write(&path, package).unwrap();
    plugins(&mut p).choose(path);
    p.run_steps(3);
    p.get_by_label_contains("Half 1.5 by Test has the same name and is another plug-in");
}

#[test]
fn the_menus_have_the_groups_of_horos_and_the_search_finds_a_plug_in() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let path = made(folder.path(), "Half", FILTER, HALF);
    install(&mut p, &path);
    open_study(&mut p);
    open_menu(&mut p, "Plugins");
    for group in ["Image Filters", "ROI Tools", "Database", "Others"] {
        assert!(
            p.query_all_by_label_contains(group).next().is_some(),
            "{group}"
        );
    }
    p.key_press(egui::Key::Escape);
    p.run_steps(3);
    p.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    p.run_steps(3);
    p.event(egui::Event::Text("half".into()));
    p.run_steps(3);
    p.key_press(egui::Key::Enter);
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(panel(&mut p).title(), "Half 1.5");
}

/// Nothing lies over another control, and the panel stays in the window.
#[test]
fn the_panel_covers_no_other_control() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let path = made(folder.path(), "Half", FILTER, HALF);
    install(&mut p, &path);
    open_study(&mut p);
    run(&mut p, "Half", true);
    // In the low one the panel takes all the height that there is.
    for (wide, high) in [
        (1000.0, 560.0),
        (1000.0, 600.0),
        (1600.0, 960.0),
        (2752.0, 1650.0),
    ] {
        p.set_size(egui::vec2(wide, high));
        p.run_steps(6);
        settle(&mut p);
        let card = panel(&mut p).card().unwrap();
        assert!(p.ctx.content_rect().contains_rect(card), "{wide}: {card}");
        let button = p.get_by_label("Make series").rect();
        assert!(card.contains_rect(button), "{wide}: {button} is cut off");
        let study = view(app(&mut p)).unwrap();
        let texts: Vec<egui::Rect> = study.written().map(|w| w.1).collect();
        assert!(study.written().any(|w| w.0 == "L"), "{wide}: no sides");
        let mut others = crate::viewer::places_taken(&p.ctx);
        assert!(texts.len() > 3, "{texts:?}");
        others.extend(texts);
        for other in others.iter().filter(|r| **r != card) {
            let over = other.intersect(card);
            let covers = over.width() > 1.0 && over.height() > 1.0;
            assert!(!covers, "{wide}: {card} lies over {other}");
        }
    }
}
