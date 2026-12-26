//! Contours of an RT Structure Set over the images, and copies of them. The expected areas are
//! those of polygons in ellipses, by formula.

use super::commands_tests::{by_image, command, go_to};
use super::tests::{pull, rois, settle, study, take};
use super::{Names, Settings};
use crate::testing::make_test_data::contours as data;
use crate::testing::{Program, app, open, until, view, with_data};
use eframe::egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use viewer_engine::Command;
use viewer_roi::Shape;

fn program(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, 1, data::make);
    open(&mut p, "Regions");
    p
}

fn names(p: &mut Program) -> Vec<String> {
    let there = rois(p).structures_on(0).into_iter();
    there.map(|s| s.0).collect()
}

fn copy(p: &mut Program, everywhere: bool, brushes: bool) {
    command(p, |r, ui| {
        r.show_structures(true, everywhere);
        r.copy_contours(ui, &Settings::default(), brushes);
    });
    settle(p);
}

#[test]
fn they_are_on_their_images_and_are_no_rois() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    settle(&mut p);
    assert_eq!(names(&mut p), ["Body", "Table"]);
    study(&mut p).apply(Command::GoTo(2));
    p.step();
    settle(&mut p);
    let there = rois(&mut p).structures_on(0);
    let area = |n: f64, rx: f64, ry: f64| n / 2.0 * (std::f64::consts::TAU / n).sin() * rx * ry;
    let areas = [
        Some(area(180.0, 40.0, 50.0) - area(90.0, 8.0, 8.0)),
        Some(area(120.0, 10.0, 10.0) + area(60.0, 6.0, 6.0)),
        Some(area(120.0, 12.0, 12.0)),
        None,
        None,
    ];
    let areas = areas.map(|a| a.map(|a| format!("{:.3} cm\u{b2}", a / 100.0)));
    let wanted = ["Body", "Tumour", "Heart", "Isocentre", "Table"].map(String::from);
    assert_eq!(there, wanted.into_iter().zip(areas).collect::<Vec<_>>());
    // One lies where no slice is, and that is said.
    let notes = rois(&mut p).notes_on_contours().join("\n");
    assert!(
        notes.contains("1 contour that is not shown: 1 on no image"),
        "{notes}"
    );
    p.get_by_label("About the ROIs of this study");

    // Nothing of them is an ROI, can be selected, or has to be saved.
    take(&mut p, Key::M);
    pull(&mut p, &[(2.0, 2.0), (198.0, 158.0)]);
    p.key_press(Key::Delete);
    p.step();
    settle(&mut p);
    let r = rois(&mut p);
    assert!(r.editor.selection().is_empty() && r.document.images().next().is_none());
    assert!(!r.is_unsaved());
    assert_eq!(names(&mut p).len(), 5);
}

#[test]
fn copies_can_be_changed_and_the_file_stays() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 2);
    let library = app(&mut p).library().unwrap().clone();
    let file = |p: &mut Program| {
        let study = view(app(p)).unwrap().study;
        let files = library.study_files(study).unwrap();
        let class = viewer_roi_store::rtstruct::STRUCTURE_SET;
        let sets: Vec<_> = files
            .into_iter()
            .filter(|f| f.sop_class_uid.as_deref() == Some(class))
            .collect();
        assert_eq!(sets.len(), 1);
        std::fs::read(&sets[0].path).unwrap()
    };
    let before = file(&mut p);
    copy(&mut p, false, false);
    assert_eq!(by_image(&mut p), [0, 0, 6, 0, 0]);
    let all = rois(&mut p).on_image(0);
    let copied: Vec<&str> = all.iter().map(|r| &*r.name).collect();
    let wanted = ["Body", "Tumour", "Tumour", "Heart", "Isocentre", "Table"];
    assert_eq!(copied, wanted);
    // The hole of the body is around row 48.75, as its rows are 0.8 mm high.
    let body = &all[0];
    let inside = |x, y| body.contains(viewer_roi::Point::new(x, y));
    assert!(!inside(100.0, 48.0) && !inside(114.0, 48.0));
    assert!(inside(118.0, 48.0) && inside(100.0, 60.0) && inside(100.0, 37.0));
    assert_eq!(body.color, [0.0, 220.0 / 255.0, 120.0 / 255.0]);
    assert!(rois(&mut p).is_unsaved());
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.step();
    assert_eq!(by_image(&mut p), [0; 5]);

    // Without the body, on all images, as brushes.
    rois(&mut p).show_structures(true, false);
    p.run_steps(3);
    p.get_by_label("Show Body").click();
    p.step();
    p.step();
    copy(&mut p, true, true);
    // Table 5 times, the tumour 3 times, the heart 3 times, and the point.
    assert_eq!(by_image(&mut p), [1, 2, 4, 3, 2]);
    let all = rois(&mut p).on_image(0);
    let Shape::Brush(tumour) = &all[0].shape else {
        panic!()
    };
    // Two discs; pixels of 0.4 square mm.
    let disc = std::f64::consts::PI * (100.0 + 36.0) / 0.4;
    let count = tumour.count() as f64;
    assert!((count - disc).abs() < 0.02 * disc, "{count} {disc}");
    assert_eq!(file(&mut p), before);
    // They are saved as ROIs, and the contours are still those of the file.
    until(&mut p, "saved", |a| !view(a).unwrap().rois().is_unsaved());
    settle(&mut p);
    assert_eq!(names(&mut p).len(), 5);
    assert_eq!(file(&mut p), before);
}

#[test]
fn a_set_of_another_patient_is_not_shown() {
    let folder = tempfile::tempdir().unwrap();
    // The library makes a study of its own for it.
    let make = |folder: &std::path::Path| {
        let count = data::make(folder)?;
        let path = folder.join("structures.dcm");
        let mut bytes = std::fs::read(&path)?;
        for (from, to) in [(b"EX-9000 ", b"EX-9007 "), (b"Regions ", b"Another ")] {
            while let Some(at) = bytes.windows(8).position(|w| w == from) {
                bytes[at..at + 8].copy_from_slice(to);
            }
        }
        std::fs::write(&path, bytes)?;
        Ok(count)
    };
    let mut p = with_data(folder.path(), 2, make);
    open(&mut p, "Regions");
    settle(&mut p);
    let r = rois(&mut p);
    assert_eq!(r.structures_on(0), []);
    assert!(r.notes_on_contours().is_empty());
}

#[test]
fn names_of_new_rois_and_texts_beside_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    settle(&mut p);
    let settings = &mut app(&mut p).settings_mut().viewer.rois;
    settings.names = Names::Numbered;
    take(&mut p, Key::Q);
    pull(&mut p, &[(20.0, 20.0), (40.0, 40.0)]);
    pull(&mut p, &[(120.0, 100.0), (150.0, 120.0)]);
    settle(&mut p);
    let all = rois(&mut p).on_image(0);
    let named: Vec<&str> = all.iter().map(|r| &*r.name).collect();
    assert_eq!(named, ["Rectangle 1", "Rectangle 2"]);
    assert_eq!(rois(&mut p).labels().len(), 2);
    let small = rois(&mut p).labels()[1].rect.size();
    let settings = &mut app(&mut p).settings_mut().viewer.rois;
    settings.only_selected = true;
    settings.letters = 26.0;
    // The pointer is away from both.
    let away = super::tests::at(&mut p, 180.0, 20.0);
    p.hover_at(away);
    p.step();
    settle(&mut p);
    let labels = rois(&mut p).labels().to_vec();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].lines[0], "Rectangle 2");
    let large = labels[0].rect.size();
    assert!(large.y > 1.4 * small.y, "{large} {small}");
}

#[test]
fn originals_are_hidden_below_their_copies() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 2);
    copy(&mut p, false, false);
    let below = |p: &mut Program| rois(p).below_copies();
    assert_eq!(below(&mut p), 5);
    // A note covers no value, also with the pointer there.
    let on = rois(&mut p).labels[2].rect.center();
    let now = p.ctx.input(|i| i.time);
    rois(&mut p).say("Six ROIs copied. The originals are hidden there.", on, now);
    p.step();
    let note = rois(&mut p).said_at.unwrap();
    for label in &rois(&mut p).labels {
        assert!(!label.rect.intersects(note), "{:?} {note:?}", label.rect);
    }
    // A second time there is nothing to copy here.
    copy(&mut p, false, false);
    assert_eq!(by_image(&mut p), [0, 0, 6, 0, 0]);
    // No copy, no reason to hide it.
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.step();
    assert_eq!((below(&mut p), by_image(&mut p)), (0, vec![0; 5]));
    p.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    p.step();
    assert_eq!((below(&mut p), by_image(&mut p)), (5, vec![0, 0, 6, 0, 0]));
    // Other images show theirs.
    study(&mut p).apply(Command::GoTo(3));
    p.step();
    settle(&mut p);
    assert_eq!(below(&mut p), 0);
    study(&mut p).apply(Command::GoTo(2));
    p.step();
    settle(&mut p);
    rois(&mut p).show_structures(true, false);
    p.run_steps(3);
    p.get_by_label("5 structures are hidden on this image, as copies lie there.");
    p.get_by_label("Show the originals again").click();
    p.run_steps(3);
    assert_eq!(below(&mut p), 0);
    assert_eq!(by_image(&mut p), [0, 0, 6, 0, 0]);
}
