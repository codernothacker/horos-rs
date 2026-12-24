//! The study list, with clicks and keys.

use crate::testing::*;
use eframe::egui;
use egui_kittest::kittest::Queryable;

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
fn the_end_of_a_long_list_is_read_when_it_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 120, make_test_data::browser::make);
    app(&mut p).report = None;
    p.step();
    assert!(app(&mut p).browser.row(119).is_none());
    app(&mut p).browser.reveal(119);
    until(&mut p, "last study", |a| a.browser.row(119).is_some());
    let last = app(&mut p).browser.row(119).unwrap().patient_id.clone();
    p.get_by_label_contains(&last);
}
