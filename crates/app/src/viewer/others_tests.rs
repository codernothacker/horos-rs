//! The other studies of the patient in the list of the series. The studies are those of
//! `examples/make_test_data/compare.rs`.

use super::{StudyView, Tile, ViewId, ViewRequest};
use crate::app::App;
use crate::testing::make_test_data::compare;
use crate::testing::*;
use eframe::egui::{Key, PointerButton, Rect, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use viewer_library::{SeriesId, StudyId};

const SAME: &str = "Compare with the study of 1 Dec 2025, 6 months earlier, CT Same coordinates, \
                    2 series";

fn compared(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, compare::STUDIES, compare::make);
    app(&mut p).report = None;
    p
}

fn id_of(p: &mut Program, name: &str) -> StudyId {
    let a = app(p);
    let mut rows = (0..a.browser.total().unwrap()).filter_map(|i| a.browser.row(i));
    rows.find(|r| r.description == name).unwrap().id
}

fn others(a: &App, id: ViewId) -> Vec<(StudyId, Option<usize>)> {
    let view = a.view(id).unwrap();
    view.others_shown().unwrap_or_default()
}

/// Opens it with one image, and waits for the headings of the others.
fn study(p: &mut Program, name: &str, count: usize) -> ViewId {
    let study = id_of(p, name);
    let id = app(p).open(study, None).unwrap();
    app(p).set_layout(id, 1, 1);
    until(p, "others", |a| {
        a.view(id).unwrap().settled() && others(a, id).len() == count
    });
    p.run_steps(3);
    id
}

fn all_settled(p: &mut Program) {
    until(p, "images", |a| a.views().all(StudyView::settled));
    p.run_steps(4);
}

/// What the headings say, from above.
fn headings(p: &Program) -> Vec<String> {
    let all = p.query_all_by_label_contains("Compare with the study of");
    let mut all: Vec<(f32, String)> = all
        .map(|n| (n.rect().top(), n.accesskit_node().label().unwrap()))
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().map(|a| a.1).collect()
}

fn series(p: &mut Program, id: ViewId) -> Vec<Option<SeriesId>> {
    let view = app(p).view(id).unwrap();
    view.tiles().iter().map(Tile::series).collect()
}

fn unfold(p: &mut Program, id: ViewId, name: &str, day: &str, count: usize) -> StudyId {
    let study = id_of(p, name);
    p.get_by_label(&format!("Series of the study of {day}"))
        .click();
    until(p, "series", |a| {
        others(a, id).contains(&(study, Some(count)))
    });
    p.run_steps(3);
    study
}

#[test]
fn every_other_study_has_a_heading() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    p.set_size(vec2(1600.0, 1200.0));
    study(&mut p, "Now", 5);
    // The newest first, of any kind, and with what speaks against one patient.
    let wanted = [
        "Compare with the study of 1 Jan 2026, 5 months earlier, MR Other kind, 1 series",
        SAME,
        "Compare with the study of 1 Mar 2025, 15 months earlier, CT Other coordinates, 1 series",
        "Compare with the study of 1 Jun 2024, 2 years earlier, CT Without positions, 1 series",
        "Compare with the study of 1 Jun 2023, 3 years earlier, CT Sagittal only, 1 series, \
         Other name",
    ];
    assert_eq!(headings(&p), wanted);
    // They are folded, and nothing was opened for them.
    assert!(p.query_by_label_contains("1 Dec 2025: ").is_none());
    assert_eq!(app(&mut p).views().count(), 1);

    // Also those that were made later.
    study(&mut p, "Without positions", 5);
    let first = "Compare with the study of 1 Jun 2026, 2 years later, CT Now, 1 series";
    assert!(headings(&p)[0].starts_with(first), "{:?}", headings(&p));
}

#[test]
fn one_click_opens_it_beside() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    p.set_size(vec2(1600.0, 1200.0));
    let a = study(&mut p, "Now", 5);
    let before = series(&mut p, a);
    p.get_by_label(SAME).click();
    p.run_steps(2);
    all_settled(&mut p);
    let wanted = id_of(&mut p, "Same coordinates");
    let b = app(&mut p).pair_of(a).unwrap().other(a);
    assert_eq!(app(&mut p).view(b).unwrap().study, wanted);
    assert!(app(&mut p).is_in_front(a) && app(&mut p).is_in_front(b));
    assert_eq!(series(&mut p, a), before);
    // Once more it changes nothing.
    app(&mut p).view_request(a, ViewRequest::OpenBeside(wanted));
    all_settled(&mut p);
    assert_eq!(app(&mut p).pair_of(a).unwrap().other(a), b);
    assert_eq!(app(&mut p).views().count(), 2);
}

#[test]
fn a_series_goes_to_the_view_of_its_own_study() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    p.set_size(vec2(1600.0, 1200.0));
    let a = study(&mut p, "Now", 5);
    let before = series(&mut p, a);
    let other = unfold(&mut p, a, "Same coordinates", "1 Dec 2025", 2);
    let library = app(&mut p).library().unwrap().clone();
    let rows = library.series(other).unwrap();
    // Each says which study it is of.
    p.get_by_label("1 Dec 2025: 1  Axial CT  50 images");
    p.get_by_label("1 Dec 2025: 2  Sagittal CT  20 images")
        .click();
    p.run_steps(2);
    all_settled(&mut p);
    let b = app(&mut p).pair_of(a).unwrap().other(a);
    assert_eq!(app(&mut p).view(b).unwrap().study, other);
    assert_eq!(
        app(&mut p).view(b).unwrap().tile_series(0),
        Some(rows[1].id)
    );
    assert_eq!(series(&mut p, a), before);

    // The comparison goes on with another series.
    app(&mut p).view_request(a, ViewRequest::SeriesBeside(other, rows[0].id));
    all_settled(&mut p);
    assert_eq!(app(&mut p).pair_of(a).unwrap().other(a), b);
    let shown = app(&mut p).view(b).unwrap();
    assert_eq!(shown.active().unwrap().row.id, rows[0].id);
    assert_eq!(series(&mut p, a), before);
}

/// Dropped on an image of the open study, it still does not come among its images.
#[test]
fn a_dragged_series_opens_beside() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    p.set_size(vec2(1600.0, 1200.0));
    let a = study(&mut p, "Now", 5);
    let before = series(&mut p, a);
    let other = unfold(&mut p, a, "Same coordinates", "1 Dec 2025", 2);
    let from = p.get_by_label("1 Dec 2025: 2  Sagittal CT  20 images");
    let from = from.rect().center();
    let to = app(&mut p).view(a).unwrap().own.center();
    drag(&mut p, PointerButton::Primary, from, to - from);
    p.run_steps(2);
    all_settled(&mut p);
    assert_eq!(series(&mut p, a), before);
    let b = app(&mut p).pair_of(a).unwrap().other(a);
    let shown = app(&mut p).view(b).unwrap();
    assert_eq!(shown.study, other);
    assert_eq!(shown.active().unwrap().row.description, "Sagittal");

    // And from the list onto the images of its own study.
    let axial = "1 Dec 2025: 1  Axial CT  50 images";
    if p.query_by_label(axial).is_some() {
        let from = p.get_by_label(axial).rect().center();
        let to = app(&mut p).view(b).unwrap().own.center();
        drag(&mut p, PointerButton::Primary, from, to - from);
        p.run_steps(2);
        // Two series of one study can also be shown in one image, so it may ask.
        p.key_press(Key::Escape);
        all_settled(&mut p);
    }
    assert_eq!(series(&mut p, a), before);
}

#[test]
fn it_follows_what_arrives_is_merged_and_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    p.set_size(vec2(1600.0, 1200.0));
    let a = study(&mut p, "Now", 5);
    let library = app(&mut p).library().unwrap().clone();
    let mr = id_of(&mut p, "Other kind");
    let axial = id_of(&mut p, "Same coordinates");
    let without = id_of(&mut p, "Without positions");
    unfold(&mut p, a, "Other kind", "1 Jan 2026", 1);
    library.delete_studies(&[mr]).unwrap();
    app(&mut p).view_request(a, ViewRequest::LibraryChanged);
    until(&mut p, "deleted", |a_| others(a_, a).len() == 4);
    assert!(others(app(&mut p), a).iter().all(|o| o.0 != mr));

    library.merge_studies(axial, &[without]).unwrap();
    app(&mut p).view_request(a, ViewRequest::LibraryChanged);
    until(&mut p, "merged", |a_| others(a_, a).len() == 3);
    p.run_steps(2);
    assert!(headings(&p)[0].contains("Same coordinates, 3 series"));

    let again = folder.path().join("data/10005");
    app(&mut p).request(crate::feature::Request::Import(vec![again]));
    until(&mut p, "arrived", |a_| others(a_, a).len() == 4);
    p.run_steps(2);
    assert!(headings(&p)[0].contains("Other kind"));
}

/// In a window that is too low for the list, a button says that there are more studies and
/// leads there. The list stays beside the images, and its words within it.
#[test]
fn they_are_found_in_small_windows() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    p.set_size(vec2(1000.0, 600.0));
    let a = study(&mut p, "Now", 5);
    let go = "Go to 5 other studies of the patient";
    let bar = p.get_by_label(go).rect();
    // Dates, ages and numbers are said in full, and nothing is taken from the images.
    let ends = [
        " earlier", " images", " series", " studies", " 2023", " 2025", " 2026",
    ];
    let cut = |p: &Program| {
        let shapes = p.output().shapes.iter();
        let text = |s: &eframe::egui::epaint::ClippedShape| match &s.shape {
            eframe::egui::Shape::Text(t) if ends.iter().any(|e| t.galley.text().ends_with(e)) => {
                Some((t.galley.text().to_owned(), t.galley.elided))
            }
            _ => None,
        };
        shapes.filter_map(text).collect::<Vec<_>>()
    };
    let whole = |p: &Program, some: &str| {
        let all = cut(p);
        assert!(all.iter().any(|t| t.0.ends_with(some)), "{some}: {all:?}");
        assert!(all.iter().all(|t| !t.1), "{all:?}");
    };
    whole(&p, " images");
    whole(&p, " studies");
    p.get_by_label(go).click();
    p.run_steps(4);
    whole(&p, " earlier");
    whole(&p, " series");
    let first = "Compare with the study of 1 Jan 2026";
    let heading = p.get_by_label_contains(first).rect();
    assert!(
        heading.top() > 0.0 && heading.bottom() < bar.top(),
        "{heading} {bar}"
    );

    // With the keys too.
    p.get_by_label_contains("Compare with the study of 1 Jun 2023")
        .focus();
    p.run_steps(4);
    p.key_press(Key::Enter);
    p.run_steps(3);
    all_settled(&mut p);
    let last = id_of(&mut p, "Sagittal only");
    let b = app(&mut p).pair_of(a).unwrap().other(a);
    assert_eq!(app(&mut p).view(b).unwrap().study, last);
    // Another name, so nothing is linked before the user has agreed.
    p.get_by_label("Link all the same");
    let seen = app(&mut p).view(a).unwrap().own;
    assert!(seen.is_positive() && seen != Rect::ZERO);
}

/// It is not asked for while the images of the open study are on their way.
#[test]
fn the_images_come_first() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = compared(folder.path());
    let study = id_of(&mut p, "Now");
    let id = app(&mut p).open(study, None).unwrap();
    HOLD.set(true);
    p.run_steps(5);
    let view = app(&mut p).view(id).unwrap();
    assert!(!view.answered() && !view.asks_for_others());
    HOLD.set(false);
    until(&mut p, "others", |a| others(a, id).len() == 5);
}
