//! Plug-ins with what other parts of the program do to the same images: studies of two
//! patients merged into one, sizes and values set by hand, filters and subtraction.

use super::tests::{
    FILTER, HALF, HALF_OF_ONE, IMAGES, MESSAGE, ONE, SIDE, TABLE, files, install, made, message,
    open_study, panel, plugins, run, run_on, settle, values,
};
use super::*;
use crate::roi::{Book, Calibration};
use crate::testing::make_test_data::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use crate::testing::*;
use dicom_dictionary_std::tags;
use eframe::egui;
use egui_kittest::kittest::Queryable;
use std::path::Path;
use viewer_dicom_core::{DicomFile, RawAbout, RawFormat, RawKind, raw_to_dicom};
use viewer_engine::{Kernel, ValueChange, ValuePlace, Work};
use viewer_library::{SeriesId, SeriesRow, StudyFilter, StudyQuery};
use viewer_roi_tools::Tool;
use viewer_types::Pixels;

const PATIENT: &str = r#""kind":"other","works_on":"image","gives":["message"],"patient":true"#;

/// Says "yes" when this text is in the input, or else "no".
fn asks(text: &str) -> String {
    let escaped = text.replace('"', "\\\"");
    let length = text.len();
    format!(
        r#"
  (data (i32.const 60000) "{{\"message\":\"yes\"}}{{\"message\":\"no\"}}")
  (data (i32.const 60100) "{escaped}")
  (func $is_at (param $at i32) (result i32) (local $n i32)
    (loop $letters
      (if (i32.ne (i32.load8_u (i32.add (local.get $at) (local.get $n)))
                  (i32.load8_u (i32.add (i32.const 60100) (local.get $n))))
        (then (return (i32.const 0))))
      (local.set $n (i32.add (local.get $n) (i32.const 1)))
      (br_if $letters (i32.lt_u (local.get $n) (i32.const {length}))))
    (i32.const 1))
  (func (export "run") (local $at i32)
    (call $input_read (i32.const 0))
    (loop $all
      (if (call $is_at (local.get $at))
        (then (call $output (i32.const 60000) (i32.const 17)) (return)))
      (local.set $at (i32.add (local.get $at) (i32.const 1)))
      (br_if $all (i32.lt_u (local.get $at) (call $input_length))))
    (call $output (i32.const 60017) (i32.const 16)))
"#
    )
}

/// The usual study, and one of another patient. A series of that one names both.
fn two(folder: &Path) -> Program {
    let make = |data: &Path| {
        let first = make_test_data::plugins::make(data, SIDE, IMAGES as u32)?;
        let mut files = Files::new(data);
        for i in 1..=IMAGES as u32 {
            let c = Canvas::new(SIDE, SIDE, 10.0 * i as f32);
            let title = "Compared Second with Filter EX-9100 EX-9101";
            let image = Dicom::new(9101, 1, i, CT_CLASS, "CT", title)
                .patient("Second^Person", "EX-9101", "19900102", "F")
                .study("20261102", "Of somebody else")
                .plane(
                    [0.0, 0.0, f64::from(i)],
                    "1\\0\\0\\0\\1\\0",
                    [1.0, 1.0],
                    1.0,
                )
                .signed(&c, 0.0, 1.0);
            files.write(&format!("second/{i}.dcm"), image.bytes(EXPLICIT))?;
        }
        Ok(first + files.count)
    };
    with_data(folder, 2, make)
}

fn library(p: &mut Program) -> Library {
    let library = app(p).with_features(|_, cx| cx.services.library.clone());
    library.unwrap()
}

fn study_of(library: &Library, patient: &str) -> StudyId {
    let query = StudyQuery {
        filter: StudyFilter {
            patient_id: patient.into(),
            ..StudyFilter::default()
        },
        ..StudyQuery::default()
    };
    library.studies(&query).unwrap().rows[0].id
}

fn show(p: &mut Program, series: SeriesId) {
    let id = view(app(p)).unwrap().id;
    app(p).with_view(id, |view, services| view.show_series(0, series, services));
    settle(p);
}

fn text(file: &DicomFile, tag: dicom_core::Tag) -> String {
    let element = file.data_set().get(tag).expect("the element");
    element.to_str().unwrap().trim_end().to_owned()
}

/// The files that came since then.
fn new_files(folder: &Path, before: &[(PathBuf, Vec<u8>)]) -> Vec<DicomFile> {
    let now = files(&folder.join("library/files"));
    assert!(before.iter().all(|f| now.contains(f)), "originals stay");
    let new = now.iter().filter(|f| !before.contains(f));
    new.map(|f| DicomFile::open(&f.0).unwrap()).collect()
}

fn answers(p: &mut Program, name: &str) -> String {
    run(p, name, true);
    panel(p).begin();
    settle(p);
    assert_eq!(panel(p).error(), None);
    message(p).unwrap()
}

#[test]
fn with_two_patients_in_one_study_a_plug_in_gets_the_right_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = two(folder.path());
    let study = r#""kind":"database","works_on":"study","gives":["table"]"#;
    let own = made(folder.path(), "Sizes", study, TABLE);
    install(&mut p, &own);
    for (name, more, needle) in [
        ("FirstName", PATIENT, "Example^Filter"),
        ("SecondName", PATIENT, "Second^Person"),
        ("SecondBorn", PATIENT, "19900102"),
        ("Title", MESSAGE, "Compared"),
        ("First", MESSAGE, "Filter"),
        ("Second", MESSAGE, "Second"),
        ("FirstNumber", MESSAGE, "9100"),
        ("SecondNumber", MESSAGE, "9101"),
    ] {
        let path = made(folder.path(), name, more, &asks(needle));
        plugins(&mut p).choose(path);
        plugins(&mut p).agree(true);
        settle(&mut p);
    }
    let path = made(folder.path(), "Half", FILTER, HALF);
    install(&mut p, &path);
    let library = library(&mut p);
    let (first, second) = (study_of(&library, "EX-9100"), study_of(&library, "EX-9101"));
    library.merge_studies(first, &[second]).unwrap();
    app(&mut p).request(Request::LibraryChanged);
    until(&mut p, "one study", |a| a.browser.total() == Some(1));
    open_study(&mut p);
    let of_second = |s: &&SeriesRow| s.merged_from.is_some();
    let all = library.series(first).unwrap();
    let theirs = all.iter().find(of_second).unwrap().id;
    let ours = all.iter().find(|s| !of_second(s)).unwrap().id;

    show(&mut p, ours);
    assert_eq!(answers(&mut p, "FirstName "), "yes");
    assert_eq!(answers(&mut p, "SecondName "), "no");
    run(&mut p, "Sizes", true);
    p.get_by_label("Works on the study, 11 images");
    show(&mut p, theirs);
    // The panel follows to the study that these images are from.
    p.get_by_label("Works on the study, 6 images");
    for (name, answer) in [
        ("FirstName ", "no"),
        ("SecondName ", "yes"),
        ("SecondBorn ", "yes"),
        // Without the permission no part of any name or number of them, also not in titles.
        ("Title ", "yes"),
        ("First ", "no"),
        ("Second ", "no"),
        ("FirstNumber ", "no"),
        ("SecondNumber ", "no"),
    ] {
        assert_eq!(answers(&mut p, name), answer, "{name}");
    }

    // The new series is of the patient of its images, and goes with them.
    let before = files(&folder.path().join("library/files"));
    let uid = library.separate_study(second).unwrap().unwrap();
    run(&mut p, "Half", true);
    panel(&mut p).begin();
    settle(&mut p);
    assert_eq!(panel(&mut p).error(), None);
    let new = panel(&mut p).new_series().unwrap();
    let made = new_files(folder.path(), &before);
    assert_eq!(made.len(), IMAGES);
    for file in &made {
        assert_eq!(text(file, tags::PATIENT_ID), "EX-9101");
        assert_eq!(text(file, tags::PATIENT_NAME), "Second^Person");
        let study = text(file, tags::STUDY_INSTANCE_UID);
        assert_eq!(Some(study), uid.study_instance_uid);
    }
    library.unmerge(&[second]).unwrap();
    let has = |study| library.series(study).unwrap().iter().any(|s| s.id == new);
    assert!(has(second) && !has(first));
}

/// Key images are a list of their own, without a patient.
#[test]
fn a_list_of_key_images_is_no_series_for_a_plug_in() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = two(folder.path());
    let library = library(&mut p);
    let study = study_of(&library, "EX-9100");
    let (control, done) = Default::default();
    let read = |of| work::scope(&library, study, of, &control, &done);
    assert!(read(work::Of::Study(study)).is_ok());
    let why = read(work::Of::Marked).err().unwrap();
    assert!(why.contains("several series"), "{why}");
}

/// A study that is merged while a panel is open can bring another name.
#[test]
fn a_panel_learns_that_studies_were_merged() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = two(folder.path());
    let library = library(&mut p);
    let (first, second) = (study_of(&library, "EX-9100"), study_of(&library, "EX-9101"));
    let known = |of| {
        let (control, done) = Default::default();
        let scope = work::scope(&library, of, work::Of::Study(of), &control, &done).unwrap();
        (scope.patient.id.clone(), scope.private.known.clone())
    };
    let own = |id: &str, names: &[&str]| {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        (id.to_owned(), names)
    };
    let alone = own("EX-9100", &["Example^Filter", "EX-9100"]);
    assert_eq!(known(first), alone);
    library.merge_studies(first, &[second]).unwrap();
    let all = ["Example^Filter", "EX-9100", "Second^Person", "EX-9101"];
    assert_eq!(known(first), own("EX-9100", &all));
    // Opened before it was merged.
    assert_eq!(known(second), own("EX-9101", &all));
    library.unmerge(&[second]).unwrap();
    assert_eq!(known(first), alone);

    let study = r#""kind":"database","works_on":"study","gives":["table"]"#;
    let path = made(folder.path(), "Sizes", study, TABLE);
    install(&mut p, &path);
    // From the list of studies.
    run_on(&mut p, "Sizes", first, false);
    p.get_by_label("Works on the study, 11 images");
    app(&mut p).request(Request::StudyChanged(second));
    p.step();
    assert!(panel(&mut p).settled(), "of another study");
    library.merge_studies(first, &[second]).unwrap();
    app(&mut p).request(Request::StudyChanged(first));
    assert!(panel(&mut p).is_stale());
    settle(&mut p);
    assert!(!panel(&mut p).is_stale());
    // That of the study that is shown, alone.
    p.get_by_label("Works on the study, 11 images");
}

#[test]
fn what_is_set_by_hand_is_told_to_the_plug_in_and_with_its_results() {
    let folder = tempfile::tempdir().unwrap();
    let make = |data: &Path| make_test_data::plugins::make(data, SIDE, IMAGES as u32);
    let mut p = with_data(folder.path(), 1, make);
    let table = r#""kind":"other","works_on":"series","gives":["table"]"#;
    let size = r#""size_by_hand":true"#;
    let value = r#""values_by_hand":true"#;
    for (name, more, functions) in [
        ("Half", FILTER, HALF.to_owned()),
        ("Sizes", table, TABLE.to_owned()),
        ("Size", MESSAGE, asks(size)),
        ("Value", MESSAGE, asks(value)),
    ] {
        let path = made(folder.path(), name, more, &functions);
        install(&mut p, &path);
    }
    open_study(&mut p);
    let row = view(app(&mut p)).unwrap().active().unwrap().row.id;
    let original = values(app(&mut p), row);
    let library = library(&mut p);
    let entries = library.frame_entries(row).unwrap();
    let key = |n: usize| {
        let file = DicomFile::open(&entries[n].source.path).unwrap();
        (text(&file, tags::SOP_INSTANCE_UID), 0)
    };
    let size = Arc::new(Calibration {
        spacing: [0.7, 0.7],
        at_detector: false,
        line: None,
        when: "2026-12-25 10:00".into(),
    });
    let book = Book::open(library.root());
    let every: Vec<_> = (0..IMAGES)
        .map(|n| (key(n), Some(Arc::clone(&size))))
        .collect();
    book.calibrate(every).unwrap();
    let change = ValueChange {
        place: ValuePlace::Everywhere,
        work: Work::Set {
            value: 100.0,
            limits: [None, None],
        },
    };
    book.set_values(vec![(key(1), [change].into())]);

    let before = files(&folder.path().join("library/files"));
    run(&mut p, "Half", true);
    panel(&mut p).begin();
    settle(&mut p);
    assert_eq!(panel(&mut p).error(), None);
    let note = "Pixel values changed by hand in 1 of 6 images. Size of the pixels calibrated by \
                hand in 6 of 6 images.";
    p.get_by_label(note);
    let new = panel(&mut p).new_series().unwrap();
    let after = values(app(&mut p), new);
    assert!(after[1].iter().all(|v| (v - 50.0).abs() < 0.03));
    assert!((after[2][9] - original[2][9] / 2.0).abs() < 0.03);
    let made = new_files(folder.path(), &before);
    assert_eq!(made.len(), IMAGES);
    for file in &made {
        let derivation = text(file, tags::DERIVATION_DESCRIPTION);
        assert_eq!(text(file, tags::IMAGE_COMMENTS), derivation);
        let own = derivation.contains("Pixel values changed by hand before that.");
        let other = "Pixel values changed by hand before that in other images";
        assert_eq!(own, text(file, tags::INSTANCE_NUMBER) == "2");
        assert_eq!(derivation.contains(other), !own);
        let size = "The size of the pixels is that of the original file; a calibration by hand \
                    is not in this one.";
        assert!(derivation.contains(size), "{derivation}");
        assert_eq!(
            text(file, tags::SERIES_DESCRIPTION),
            "Changed by hand: Half 1.5 (not for diagnostic use)"
        );
        // 360 mm in 64 columns, as the device has said.
        assert_eq!(text(file, tags::PIXEL_SPACING), "5.625\\5.625");
        assert!(file.data_set().get(tags::IMAGE_POSITION_PATIENT).is_some());
    }

    assert_eq!(answers(&mut p, "Size "), "yes");
    p.get_by_label("Size of the pixels calibrated by hand.");
    assert_eq!(answers(&mut p, "Value "), "no");
    run(&mut p, "Sizes", true);
    panel(&mut p).begin();
    settle(&mut p);
    let copied = copied(&mut p);
    let first = copied.lines().next().unwrap();
    assert!(first.ends_with(note), "{first}");

    // Taken back while the panel is there.
    let none: Vec<_> = (0..IMAGES).map(|n| (key(n), None)).collect();
    book.calibrate(none).unwrap();
    book.set_values(vec![(key(1), [].into())]);
    // At once: it reads the images again before it runs.
    panel(&mut p).begin();
    settle(&mut p);
    let copied = self::copied(&mut p);
    assert!(!copied.contains("by hand"), "{copied}");
    assert_eq!(answers(&mut p, "Size "), "no");
}

fn copied(p: &mut Program) -> String {
    p.get_by_label("Copy").click();
    p.step();
    let commands = &p.output().platform_output.commands;
    let text = commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    });
    text.unwrap()
}

fn on_screen(p: &mut Program) -> Vec<f32> {
    let content = view(app(p)).unwrap().active().unwrap();
    match &content.shown().unwrap().1.frame.pixels {
        Pixels::Gray(values) => values.to_vec(),
        Pixels::Rgba8(_) => panic!("in colour"),
    }
}

#[test]
fn a_preview_is_made_of_the_image_before_a_filter() {
    let folder = tempfile::tempdir().unwrap();
    let make = |data: &Path| make_test_data::plugins::make(data, SIDE, IMAGES as u32);
    let mut p = with_data(folder.path(), 1, make);
    let path = made(folder.path(), "One", ONE, HALF_OF_ONE);
    install(&mut p, &path);
    open_study(&mut p);
    let file = on_screen(&mut p);
    let half: Vec<f32> = file.iter().map(|v| v / 2.0).collect();
    let study = view(app(&mut p)).unwrap();
    let id = study.id;
    app(&mut p).with_view(id, |view, _| {
        view.rois_mut().set_tool(Some(Tool::Oval));
    });
    settle(&mut p);
    crate::roi::tests::until_described(&mut p);
    app(&mut p).with_view(id, |view, _| {
        let points = [[20.0, 20.0], [40.0, 44.0]];
        view.rois_mut().draw(0, Tool::Oval, &points, false).unwrap();
    });
    settle(&mut p);
    let measured = |p: &mut Program| {
        let labels = view(app(p)).unwrap().rois().labels();
        labels[0].lines.clone()
    };
    let of_file = measured(&mut p);
    assert!(of_file.iter().any(|l| l.contains("Mean")), "{of_file:?}");

    let kernel = Kernel {
        name: "Test".into(),
        size: 3,
        normalization: 9,
        matrix: vec![1; 9],
    };
    let change = |p: &mut Program, work: &dyn Fn(&mut crate::viewer::Content, Services)| {
        app(p).with_view(id, |view, services| {
            work(view.active_mut().unwrap(), services);
        });
        p.run_steps(1);
        settle(p);
    };
    change(&mut p, &|c, _| c.set_filter(Some(kernel.clone()), false));
    let filtered = on_screen(&mut p);
    assert_ne!(filtered, file);
    assert_eq!(measured(&mut p), of_file);

    run(&mut p, "One", true);
    p.get_by_label("It gets the unfiltered images, without: filter");
    assert_eq!(on_screen(&mut p), half);
    assert_eq!(measured(&mut p), of_file);
    p.get_by_label("Preview on this image").click();
    p.run_steps(1);
    settle(&mut p);
    assert_eq!(on_screen(&mut p), filtered);
    assert_eq!(measured(&mut p), of_file);

    // The same with a mask that is taken off.
    change(&mut p, &|c, services| c.set_mask(2, services.loader));
    let both = on_screen(&mut p);
    assert_ne!(both, filtered);
    p.get_by_label("It gets the unfiltered images, without: subtraction, filter");
    let subject = view(app(&mut p)).unwrap().subject().unwrap();
    assert!(subject.window.is_none(), "a window for differences");
    p.get_by_label("Preview on this image").click();
    p.run_steps(1);
    settle(&mut p);
    assert_eq!(on_screen(&mut p), half);
    assert_eq!(measured(&mut p), of_file);
    p.get_by_label("Close the plug-in").click();
    settle(&mut p);
    assert_eq!(on_screen(&mut p), both);
    change(&mut p, &|c, _| {
        c.end_subtraction();
        c.set_filter(None, false);
    });
    assert_eq!(on_screen(&mut p), file);
    assert_eq!(measured(&mut p), of_file);
}

/// Images made of raw data have a position, but nobody knows the sides of the body.
#[test]
fn guessed_sides_are_told_to_the_plug_in() {
    let folder = tempfile::tempdir().unwrap();
    let make = |data: &Path| {
        let usual = make_test_data::plugins::make(data, SIDE, IMAGES as u32)?;
        let format = RawFormat {
            width: 4,
            height: 4,
            frames: 3,
            kind: RawKind::I16,
            big_endian: false,
            offset: 0,
            spacing: Some([1.0, 1.0]),
            distance: Some(1.0),
        };
        let about = RawAbout {
            patient_name: "Example^Raw",
            patient_id: "EX-RAW",
            study_description: "Raw",
            date: "20261225",
            time: "100000",
            place: None,
        };
        let raw = data.join("raw");
        std::fs::create_dir_all(&raw)?;
        let mut n = 0;
        let mut uid = || {
            n += 1;
            Ok(format!("2.25.915{n}"))
        };
        let mut file = std::io::Cursor::new(vec![0; 4 * 4 * 3 * 2]);
        let no = Default::default();
        raw_to_dicom(&format, &mut file, &about, &raw, &mut uid, &no, &|_| {}).unwrap();
        Ok(usual + 3)
    };
    let mut p = with_data(folder.path(), 2, make);
    for (name, text) in [
        ("Guessed", r#""sides_unknown":true"#),
        ("Known", r#""sides_unknown":false"#),
        ("Nowhere", r#""position":null"#),
    ] {
        let path = made(folder.path(), name, MESSAGE, &asks(text));
        install(&mut p, &path);
    }
    for (patient, answers) in [
        ("EX-9100", ["no", "yes", "no"]),
        ("EX-RAW", ["yes", "no", "no"]),
    ] {
        app(&mut p).request(Request::ShowStudies);
        p.run_steps(4);
        open(&mut p, patient);
        let rows = [0, 1].map(|i| app(&mut p).browser.row(i).unwrap().clone());
        let study = rows.iter().find(|r| r.patient_id == patient).unwrap().id;
        for (name, answer) in ["Guessed", "Known", "Nowhere"].iter().zip(answers) {
            run_on(&mut p, name, study, true);
            panel(&mut p).begin();
            settle(&mut p);
            assert_eq!(panel(&mut p).error(), None, "{patient} {name}");
            assert_eq!(message(&mut p).as_deref(), Some(answer), "{patient} {name}");
        }
    }
}

/// Each batch of an import is told to an open panel. The database is asked in the background.
#[test]
fn a_panel_does_not_ask_on_the_windows_thread_during_an_import() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = two(folder.path());
    let library = library(&mut p);
    let (first, second) = (study_of(&library, "EX-9100"), study_of(&library, "EX-9101"));
    let study = r#""kind":"database","works_on":"study","gives":["table"]"#;
    let path = made(folder.path(), "Sizes", study, TABLE);
    install(&mut p, &path);
    run_on(&mut p, "Sizes", first, false);
    let imported = |p: &mut Program| {
        let before = viewer_library::questions_of_this_thread();
        app(p).with_features(|f, cx| f.get_mut(Kind::Plugins).imported(&[second], cx));
        assert_eq!(viewer_library::questions_of_this_thread(), before);
        // The questions are asked one after the other, so that one has been answered.
        let (answered, wait) = std::sync::mpsc::channel();
        let told = move |_: &_| answered.send(()).unwrap();
        app(p).with_features(|_, cx| cx.services.tasks.query(told));
        wait.recv().unwrap();
        p.step();
    };
    let runs = panel(&mut p).run_number();
    imported(&mut p);
    settle(&mut p);
    assert_eq!(panel(&mut p).run_number(), runs, "of another study");
    library.merge_studies(first, &[second]).unwrap();
    imported(&mut p);
    until(&mut p, "read again", |a| {
        let last = a.features.plugins.tabs.values().last();
        last.unwrap().run_number() > runs
    });
    settle(&mut p);
}
