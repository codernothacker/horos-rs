//! Saving and reopening, with a real library.

use super::store::{ImageSnapshot, RoiSnapshot, SaveFailure, Snapshot, Stop, Store};
use super::tests::{at, button, lines, program, pull, pull_with, rois, settle, study, take};
use super::value_of;
use crate::app::App;
use crate::films;
use crate::testing::{Program, app, open, until, view};
use eframe::egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use viewer_engine::CancelToken;
use viewer_library::Library;
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_store::is_roi_file;
use viewer_roi_tools::ImageKey;

fn saved(p: &mut Program) {
    until(p, "saved", |a| {
        view(a).is_some_and(|v| !v.rois().is_unsaved())
    });
}

fn library(p: &mut Program) -> Library {
    app(p).library().unwrap().clone()
}

/// The reports with ROIs, which are the versions.
fn versions(p: &mut Program) -> usize {
    let store = store(p);
    let files = store.library.study_files(store.study).unwrap();
    let reports = files.iter().filter(|f| {
        let class = f.sop_class_uid.as_deref().unwrap_or_default();
        is_roi_file(class) && !f.has_pixels
    });
    reports.count()
}

fn store(p: &mut Program) -> Store {
    let study = study(p).study;
    let library = library(p);
    Store { library, study }
}

fn close(p: &mut Program) {
    crate::testing::tool(p, "Close study");
    p.step();
    until(p, "closed", |a| view(a).is_none());
}

/// Those that are printed with nothing left out.
pub fn printed_kinds() -> Vec<Roi> {
    let mut all = all_kinds();
    all.retain(|r| !matches!(r.shape, Shape::Layer(_)));
    all
}

pub fn all_kinds() -> Vec<Roi> {
    let p = Point::new;
    let shapes = [
        Shape::Length {
            a: p(10.0, 10.25),
            b: p(60.0, 40.0),
        },
        Shape::Arrow {
            head: p(20.0, 20.0),
            tail: p(50.0, 60.0),
        },
        Shape::Angle {
            a: p(10.0, 10.0),
            vertex: p(40.0, 10.0),
            b: p(40.0, 50.0),
        },
        Shape::Cobb {
            first: [p(10.0, 10.0), p(50.0, 12.0)],
            second: [p(10.0, 50.0), p(50.0, 40.0)],
        },
        Shape::Rect {
            a: p(9.5, 9.5),
            b: p(29.5, 19.5),
        },
        Shape::Oval {
            center: p(80.0, 60.0),
            rx: 20.0,
            ry: 10.0,
        },
        Shape::ClosedPolygon(vec![p(70.0, 70.0), p(110.0, 75.0), p(90.0, 110.0)]),
        Shape::OpenPolygon(vec![p(70.0, 30.0), p(110.0, 35.0), p(90.0, 50.0)]),
        Shape::Pencil(vec![
            p(120.0, 70.0),
            p(150.0, 75.0),
            p(130.0, 110.0),
            p(121.0, 90.0),
        ]),
        Shape::Point(p(33.0, 44.0)),
        Shape::Text {
            at: p(90.0, 20.0),
            text: "Gr\u{f6}\u{df}e & Ort".into(),
        },
        Shape::Layer(viewer_roi::Layer::on_pixels(
            viewer_roi::Picture::new(8, 5, (0..160).collect())
                .unwrap()
                .into(),
            130,
            20,
        )),
        Shape::Brush(Mask::new(30, 100, 4, 2, vec![0, 1, 1, 0, 1, 1, 1, 1]).unwrap()),
        Shape::Axis([p(10.0, 10.0), p(20.0, 11.0), p(24.0, 50.0), p(12.0, 52.0)]),
        Shape::Perpendicular {
            line: [p(10.0, 20.0), p(60.0, 25.0)],
            ends: [p(20.0, 50.0), p(40.0, 40.0)],
            aspect: 1.0,
        },
    ];
    let shapes = shapes.into_iter().enumerate();
    shapes
        .map(|(i, shape)| {
            let mut roi = Roi::new(shape);
            roi.name = format!("Region {i}");
            roi.comments = "Seen again".into();
            roi.color = [1.0, i as f32 / 14.0, 0.25];
            roi.thickness = 1.5;
            roi.opacity = 0.75;
            roi.smooth = Some(i % 2 == 0);
            roi
        })
        .collect()
}

/// What somebody else would save on the image of the first tile.
fn elsewhere(p: &mut Program, rois_there: Vec<Roi>, before: bool) -> Snapshot {
    let store = store(p);
    let loaded = store.load().unwrap();
    let place = rois(p).on_screen[0].1.place.clone();
    // Only to have ids.
    let mut document = viewer_roi_tools::Document::new(Default::default());
    let ids = document.load(ImageKey(0), rois_there.clone());
    let entries = ids.into_iter().zip(rois_there);
    Snapshot {
        images: vec![ImageSnapshot {
            key: ImageKey(0),
            place: place.clone(),
            facts: None,
            rois: entries
                .map(|(id, roi)| RoiSnapshot {
                    id,
                    roi: Arc::new(roi),
                    uid: None,
                    stats: None,
                })
                .collect(),
        }],
        any: Some(place),
        before: if before { loaded.before } else { Vec::new() },
        known: None,
    }
}

fn add(p: &mut Program, new: Vec<Roi>) {
    let rois = rois(p);
    let key = rois.on_screen[0].1.key;
    let new = new.into_iter();
    let changes = new.map(|roi| viewer_roi_tools::Change::Add { image: key, roi });
    rois.document.apply(changes).unwrap();
}

fn line(p: &mut Program, y: f64) {
    take(p, Key::L);
    // Shift, as the values of others may be there.
    pull_with(p, &[(30.0, y), (70.0, y)], Modifiers::SHIFT);
}

fn drawn(p: &mut Program) -> Vec<Arc<Roi>> {
    p.step();
    rois(p).on_image(0)
}

#[test]
fn every_kind_comes_back_as_it_was() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    add(&mut p, all_kinds());
    let text = lines(&mut p);
    assert!(rois(&mut p).is_unsaved());
    assert!(study(&mut p).title().starts_with("* "));
    // By itself, after two seconds.
    saved(&mut p);
    assert_eq!(versions(&mut p), 1);
    let before = drawn(&mut p);
    let uids = rois(&mut p).uids.len();
    assert_eq!((before.len(), uids), (15, 15));
    close(&mut p);
    open(&mut p, "Regions");
    assert_eq!(drawn(&mut p), before);
    assert_eq!(lines(&mut p), text);
    assert!(!rois(&mut p).is_unsaved());
    assert!(!rois(&mut p).has_notices());
    assert_eq!(versions(&mut p), 1);

    // Strokes that follow each other are one version, and closing does not lose the last.
    line(&mut p, 120.0);
    line(&mut p, 130.0);
    close(&mut p);
    open(&mut p, "Regions");
    assert_eq!(drawn(&mut p).len(), 17);
    assert_eq!(versions(&mut p), 2);

    // All deleted is a version, too.
    take(&mut p, Key::M);
    // Keys are given in the order in which the images arrive.
    let key = rois(&mut p).on_screen[0].1.key;
    let ids: Vec<_> = rois(&mut p).document.rois(key).map(|r| r.0).collect();
    rois(&mut p).editor.select(ids);
    p.key_press(Key::Delete);
    p.step();
    let left = drawn(&mut p).len();
    let r = rois(&mut p);
    let tiles: Vec<_> = r.on_screen.iter().map(|c| (c.0, c.1.key)).collect();
    let state = (
        r.tool(),
        r.refusal(),
        r.editor.selection().len(),
        tiles,
        key,
    );
    assert_eq!(left, 0, "{state:?}");
    close(&mut p);
    open(&mut p, "Regions");
    assert!(drawn(&mut p).is_empty());
    assert_eq!(versions(&mut p), 3);
}

#[test]
fn a_save_that_is_cut_off_is_whole_or_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    saved(&mut p);
    let old = drawn(&mut p);
    let store = store(&mut p);
    let brushes = all_kinds();
    // The files are a brush file and the report.
    for stop in [Stop::Writing(0), Stop::Writing(1), Stop::Written] {
        let snapshot = elsewhere(&mut p, brushes.clone(), true);
        assert!(store.save_until(&snapshot, stop).is_err());
        let loaded = store.load().unwrap();
        let rois: Vec<_> = loaded
            .rois
            .iter()
            .map(|f| Arc::new(f.roi.clone()))
            .collect();
        assert_eq!(rois, old);
        assert!(loaded.choices.is_empty() && loaded.notes.is_empty());
    }
    for n in 0..=2 {
        let mut wanted = brushes.clone();
        wanted[0].name = format!("After {n}");
        let snapshot = elsewhere(&mut p, wanted.clone(), true);
        assert!(store.save_until(&snapshot, Stop::Imported(n)).is_err());
        let loaded = store.load().unwrap();
        let rois: Vec<_> = loaded.rois.iter().map(|f| f.roi.clone()).collect();
        assert_eq!(rois, wanted, "after {n} files");
        assert!(
            loaded.choices.is_empty() && loaded.notes.is_empty(),
            "{:?}",
            loaded.notes
        );
        let left = std::fs::read_dir(library(&mut p).root().join("roi-saving"));
        assert_eq!(left.unwrap().count(), 0);
    }
}

#[test]
fn a_change_elsewhere_is_shown_or_asked_about() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    saved(&mut p);
    let mine = drawn(&mut p);
    let store = store(&mut p);

    // Nothing was changed here, so the newer version is simply shown.
    let theirs = vec![all_kinds().swap_remove(4)];
    let snapshot = elsewhere(&mut p, theirs.clone(), true);
    store.save(&snapshot).unwrap();
    let study_id = study(&mut p).study;
    app(&mut p).request(crate::feature::Request::StudyChanged(study_id));
    let shows = |a: &App, n: usize| {
        let v = view(a).unwrap();
        v.settled() && v.rois().on_image(0).len() == n && !v.rois().labels.is_empty()
    };
    until(&mut p, "their version", |a| {
        shows(a, 1) && *view(a).unwrap().rois().on_image(0)[0] == theirs[0]
    });
    assert!(rois(&mut p).conflict.is_none());

    // Both changed it.
    line(&mut p, 90.0);
    let both = drawn(&mut p);
    let newer = vec![all_kinds().swap_remove(9)];
    let snapshot = elsewhere(&mut p, newer.clone(), true);
    store.save(&snapshot).unwrap();
    until(&mut p, "question", |a| {
        view(a).unwrap().rois().conflict.is_some()
    });
    assert_eq!(drawn(&mut p), both);
    assert!(rois(&mut p).is_unsaved());
    let before = versions(&mut p);
    // Nothing can be drawn until it is answered.
    line(&mut p, 110.0);
    assert_eq!(drawn(&mut p), both);
    p.get_by_label_contains("As somebody else saved it").click();
    p.step();
    assert_eq!(*drawn(&mut p)[0], newer[0]);
    p.get_by_label("All ROIs together").click();
    p.step();
    assert_eq!(drawn(&mut p).len(), 3);
    p.get_by_label("Keep the version on the screen").click();
    p.step();
    saved(&mut p);
    assert_eq!(versions(&mut p), before + 1);
    let loaded = store.load().unwrap();
    assert_eq!((loaded.rois.len(), loaded.choices.len()), (3, 0));
    assert_ne!(mine, both);
}

#[test]
fn versions_that_split_are_both_offered() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    saved(&mut p);
    // Two others go on from the same version.
    let (one, two) = (all_kinds().swap_remove(4), all_kinds().swap_remove(5));
    let first = elsewhere(&mut p, vec![one.clone()], true);
    let second = elsewhere(&mut p, vec![two.clone()], true);
    let store = store(&mut p);
    close(&mut p);
    store.save(&first).unwrap();
    store.save(&second).unwrap();
    open(&mut p, "Regions");
    let conflict = rois(&mut p).conflict.as_ref().expect("a question");
    assert_eq!(conflict.choices.len(), 2);
    let on_screen = drawn(&mut p);
    assert!(*on_screen[0] == one || *on_screen[0] == two);
    // Closing without an answer changes nothing.
    let before = versions(&mut p);
    close(&mut p);
    open(&mut p, "Regions");
    assert_eq!(versions(&mut p), before);
    p.get_by_label("Keep the version on the screen").click();
    p.step();
    saved(&mut p);
    let kept = drawn(&mut p);
    close(&mut p);
    open(&mut p, "Regions");
    assert!(rois(&mut p).conflict.is_none());
    assert_eq!(drawn(&mut p), kept);
}

#[test]
fn a_locked_study_is_not_changed() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    saved(&mut p);
    settle(&mut p);
    let (store, study_id) = (store(&mut p), study(&mut p).study);
    store.library.set_locked(study_id, true).unwrap();
    app(&mut p).request(crate::feature::Request::StudyChanged(study_id));
    until(&mut p, "locked", |a| {
        let v = view(a).unwrap();
        v.settled() && v.rois().locked
    });
    let (before, n) = (drawn(&mut p), versions(&mut p));
    line(&mut p, 90.0);
    assert!(
        rois(&mut p)
            .message
            .as_ref()
            .unwrap()
            .text
            .contains("locked")
    );
    // It can be selected, and not deleted or moved.
    take(&mut p, Key::M);
    pull(&mut p, &[(50.0, 50.0), (50.0, 90.0)]);
    assert_eq!(rois(&mut p).editor.selection().len(), 1);
    p.key_press(Key::Delete);
    p.step();
    assert_eq!(drawn(&mut p), before);
    let snapshot = elsewhere(&mut p, all_kinds(), true);
    assert!(matches!(store.save(&snapshot), Err(SaveFailure::Locked)));
    close(&mut p);
    open(&mut p, "Regions");
    assert_eq!((drawn(&mut p), versions(&mut p)), (before, n));
}

#[test]
fn a_tab_does_not_close_when_saving_fails() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    // A file where the folder should be.
    let place = library(&mut p).root().join("roi-saving");
    std::fs::write(&place, b"in the way").unwrap();
    crate::testing::tool(&mut p, "Close study");
    p.step();
    until(&mut p, "question", |a| view(a).unwrap().rois().asks());
    p.get_by_label("Do not close").click();
    p.step();
    p.step();
    assert_eq!(drawn(&mut p).len(), 1);
    crate::testing::tool(&mut p, "Close study");
    p.step();
    until(&mut p, "question", |a| view(a).unwrap().rois().asks());
    std::fs::remove_file(&place).unwrap();
    p.step();
    p.get_by_label("Try again").click();
    p.step();
    until(&mut p, "closed", |a| view(a).is_none());
    open(&mut p, "Regions");
    assert_eq!(drawn(&mut p).len(), 1);
}

#[test]
fn the_end_of_the_program_saves_first() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    // As after a lost device: nobody waits for the next frame.
    app(&mut p).close();
    let saved_files = |folder: &Path| {
        let library = {
            // The thread of the ROIs may still let go of it.
            let limit = std::time::Duration::from_secs(20);
            Library::open_within(folder.join("library"), limit).unwrap()
        };
        let study = library.studies(&Default::default()).unwrap().rows[0].id;
        Store { library, study }.load().unwrap().rois
    };
    drop(p);
    assert_eq!(saved_files(folder.path()).len(), 1);

    // In the middle of a drag, what was drawn before is kept.
    let mut p = crate::testing::start(folder.path().join("library"), Vec::new());
    until(&mut p, "list", |a| a.browser.total() == Some(1));
    open(&mut p, "Regions");
    line(&mut p, 70.0);
    let from = at(&mut p, 100.0, 100.0);
    p.hover_at(from);
    button(&mut p, from, true, Modifiers::NONE);
    drop(p);
    assert_eq!(saved_files(folder.path()).len(), 2);
}

#[test]
fn the_program_asks_when_saving_fails() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    let place = library(&mut p).root().join("roi-saving");
    std::fs::write(&place, b"in the way").unwrap();
    crate::tests::close_main_window(&mut p);
    until(&mut p, "question", |a| view(a).unwrap().rois().asks());
    p.run_steps(2);
    p.get_by_label("Close without saving");
    std::fs::remove_file(&place).unwrap();
    p.get_by_label("Try again").click();
    p.step();
    until(&mut p, "saved", |a| !view(a).unwrap().rois().is_leaving());
    assert_eq!(versions(&mut p), 1);
}

#[test]
fn the_window_closes_when_all_is_saved() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    line(&mut p, 50.0);
    crate::tests::close_main_window(&mut p);
    until(&mut p, "saved", |a| !view(a).unwrap().rois().is_leaving());
    assert!(!rois(&mut p).is_unsaved());
    assert_eq!(versions(&mut p), 1);
    // The copy of the database is made after that, so it knows them too.
    let store = store(&mut p);
    let files = store.library.study_files(store.study).unwrap();
    let report = files.iter().find(|f| !f.has_pixels).unwrap();
    let uid = report.sop_instance_uid.clone().unwrap();
    drop(store);
    p.step();
    app(&mut p).close();
    let copies = folder.path().join("library/backups").read_dir().unwrap();
    let copies: Vec<_> = copies.map(|c| c.unwrap().path()).collect();
    assert_eq!(copies.len(), 1);
    let copy = std::fs::read(&copies[0]).unwrap();
    assert!(copy.windows(uid.len()).any(|w| w == uid.as_bytes()));
}

/// Its number is another one afterwards.
#[test]
fn a_roi_stays_on_its_image_when_others_arrive() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    crate::testing::make_test_data::roi::make(&data).unwrap();
    let mut p = crate::testing::start(folder.path().join("library"), Vec::new());
    until(&mut p, "library", App::library_open);
    app(&mut p).open_paths(vec![data.join("ct/03.dcm")]);
    until(&mut p, "study", |a| {
        view(a).is_some_and(|v| v.active().is_some() && v.settled())
    });
    p.step();
    line(&mut p, 50.0);
    let at_first = lines(&mut p);
    assert_eq!(drawn(&mut p).len(), 1);

    app(&mut p).request(crate::feature::Request::Import(vec![data]));
    let images = |a: &App| {
        let v = view(a).unwrap();
        v.active().unwrap().viewport.frame_count()
    };
    let started = std::time::Instant::now();
    while images(app(&mut p)) != 5 {
        assert_eq!(drawn(&mut p).len(), 1);
        assert!(started.elapsed().as_secs() < 20, "not followed");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(drawn(&mut p).len(), 1);
    assert_eq!(lines(&mut p), at_first);
    // No tool, so that the keys move.
    p.key_press(Key::Escape);
    p.step();
    for (key, count) in [(Key::ArrowDown, 0), (Key::ArrowUp, 1), (Key::ArrowUp, 0)] {
        p.key_press(key);
        settle(&mut p);
        assert_eq!(drawn(&mut p).len(), count);
    }
}

#[test]
fn rois_of_all_kinds_make_a_table_with_units() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    settle(&mut p);
    let store = store(&mut p);
    let none = super::measured(&store.library, store.study, true, None).unwrap();
    assert!(none.set.is_none() && none.notes.is_empty() && none.sheet.len() == 0);
    let snapshot = elsewhere(&mut p, all_kinds(), false);
    store.save(&snapshot).unwrap();
    let measured = super::measured(&store.library, store.study, true, None).unwrap();
    assert_eq!(measured.notes, [""; 0]);
    let table = viewer_report::measurement_table(
        &measured.set.unwrap(),
        |i| {
            assert!(!i.image.sop_instance_uid.is_empty());
            "Image 1".into()
        },
        value_of,
    );
    let rows: Vec<String> = table.rows.iter().map(|r| r.join("|")).collect();
    for wanted in [
        "Region 0|Image 1|Length|3.452 cm",
        "Region 2|Image 1|Angle|90.0°",
        "Region 3|Image 1|Cobb angle|26.4°",
        "Region 4|Image 1|Area|80.000 mm²",
        "Region 4|Image 1|Perimeter|3.600 cm",
        "Region 5|Image 1|Area|2.513 cm²",
        "Region 5|Image 1|Maximum|151 HU",
        // Between the middles (15, 10.5) and (18, 51), and from (10, 20) to (60, 25), with
        // columns of 0.5 mm and rows of 0.8 mm.
        "Region 13|Image 1|Length of axis 1|3.243 cm",
        "Region 14|Image 1|Length of line A|2.532 cm",
    ] {
        assert!(rows.iter().any(|r| r == wanted), "{wanted}: {rows:#?}");
    }
    assert!(
        rows.iter()
            .any(|r| r.contains("Region 7|Image 1|Path length"))
    );
    let any = |text: &str| rows.iter().any(|r| r.contains(text));
    assert!(any("Region 5|Image 1|Mean|110") && any("Region 6|Image 1|Area|5.83"));
    assert!(any("Region 8|Image 1|Area") && any("Region 12|Image 1|Mean"));
    assert!(!any("pixels") && !any("Total") && !any("NaN"), "{rows:#?}");

    // The picture says the same.
    let sheet = measured.sheet;
    assert_eq!((sheet.len(), sheet.left_out), (15, 0));
    let place = &snapshot.images[0].place;
    let cancel = CancelToken::default();
    let images = films::source();
    let (image, frame) = (place.image, place.source.frame);
    let drawings = sheet.drawings(image, frame, &images, &cancel, &|_| None);
    let mut beside = HashMap::new();
    for drawing in &drawings {
        for mark in drawing.marks(true).unwrap() {
            if let viewer_film::Mark::Label { lines, .. } = mark {
                beside.insert(lines[0].clone(), lines[1..].join("  "));
            }
        }
    }
    let mut compared = 0;
    for row in &table.rows {
        let [name, _, what, value] = &row[..] else {
            panic!("{row:?}")
        };
        let on_picture = &beside[name];
        let is_point = name == "Region 9";
        let wanted = match (&**what, value.trim_end_matches(" HU")) {
            // Of one pixel there is only its value.
            ("Mean", _) if is_point => format!("Value {value}"),
            _ if is_point => continue,
            ("Median", _) => continue,
            ("Mean", _) => format!("Mean {value}"),
            ("Standard Deviation", number) => format!("SD {number}"),
            ("Minimum", number) => format!("Min {number}"),
            ("Maximum", _) => format!("Max {value}"),
            ("Path length", _) => format!("Length {value}"),
            ("Length of axis 1", _) => format!("Axis 1 {value}"),
            ("Length of axis 2", _) => format!("Axis 2 {value}"),
            ("Length of line A", _) => format!("A {value}"),
            ("Length of line B, perpendicular to A", _) => format!("B {value}"),
            ("Length of line C, perpendicular to A", _) => format!("C {value}"),
            ("Distance", _) => format!("B-C {value}"),
            _ => format!("{what} {value}"),
        };
        // Whole, and not the beginning of a longer number.
        let whole = format!("{on_picture}  ");
        assert!(whole.contains(&format!("{wanted}  ")), "{wanted}: {whole}");
        compared += 1;
    }
    assert!(compared > 25, "{compared}");
}

/// One region on the first frame of every file with images, saved at once. Returns how many.
pub fn save_one_on_every_image(library: &Library, study: viewer_library::StudyId) -> usize {
    save_on_images(library, study, |_| vec![all_kinds().swap_remove(4)])
}

/// Regions on the first frame of files with images, saved at once. Returns how many.
pub fn save_on_images(
    library: &Library,
    study: viewer_library::StudyId,
    on: impl Fn(&viewer_library::StoredFile) -> Vec<Roi>,
) -> usize {
    let store = Store {
        library: library.clone(),
        study,
    };
    let mut document = viewer_roi_tools::Document::new(Default::default());
    let files = library.study_files(study).unwrap();
    let images = files.iter().filter(|f| f.has_pixels).enumerate();
    let images: Vec<_> = images
        .map(|(i, f)| {
            let key = ImageKey(i as _);
            let its = on(f);
            let ids = document.load(key, its.iter().cloned());
            let rois = ids.into_iter().zip(its);
            let rois = rois.map(|(id, roi)| RoiSnapshot {
                id,
                roi: Arc::new(roi),
                uid: None,
                stats: None,
            });
            ImageSnapshot {
                key,
                place: super::Place {
                    image: f.image,
                    source: viewer_types::FrameRef {
                        path: f.path.clone(),
                        frame: 0,
                    },
                },
                facts: None,
                rois: rois.collect(),
            }
        })
        .collect();
    let snapshot = Snapshot {
        any: images.first().map(|i| i.place.clone()),
        images,
        before: Vec::new(),
        known: None,
    };
    let n = snapshot.images.iter().map(|i| i.rois.len()).sum();
    assert_eq!(store.save(&snapshot).unwrap().uids.len(), n);
    n
}

/// All that can be drawn on the images of the study.
pub fn saved_regions(library: &Library, study: viewer_library::StudyId) -> usize {
    let store = Store {
        library: library.clone(),
        study,
    };
    let loaded = store.load().unwrap();
    assert!(loaded.choices.is_empty() && loaded.notes.is_empty());
    loaded.rois.len()
}
