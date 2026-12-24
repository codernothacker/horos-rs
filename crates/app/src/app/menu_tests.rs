use super::Tab;
use crate::testing::make_test_data::print;
use crate::testing::{Program, app, open, until, view, with_data, with_studies};
use eframe::egui::accesskit::Role;
use eframe::egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};

/// Buttons of a toolbar can have the same name, but the menus are above them.
fn menu<'a>(p: &'a Program, name: &'a str) -> egui_kittest::Node<'a> {
    let all = p.query_all_by_label(name);
    let first = all.min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    first.expect(name)
}

fn is_grey(p: &Program, name: &str) -> bool {
    menu(p, name).accesskit_node().is_disabled()
}

#[test]
fn menus_follow_the_window_in_front() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let bar = [
        "File",
        "Network",
        "Edit",
        "Format",
        "2D Viewer",
        "3D Viewer",
        "ROI",
        "Recent Studies",
        "Window",
    ];
    let places = bar.map(|name| menu(&p, name).rect().left());
    assert!(places.is_sorted(), "{places:?}");
    assert!(is_grey(&p, "ROI"));

    // Every menu can be opened, and closed with the keyboard.
    for name in [
        "File",
        "Network",
        "Edit",
        "Format",
        "Recent Studies",
        "Window",
    ] {
        menu(&p, name).click();
        p.run_steps(3);
        p.key_press(Key::Escape);
        p.run_steps(3);
    }

    open(&mut p, "EX-0003");
    assert!(!is_grey(&p, "ROI"));
    menu(&p, "ROI").click();
    p.run_steps(3);
    assert!(p.query_by_label_contains("ROI Manager").is_some());
    p.key_press(Key::Escape);
    p.run_steps(3);

    // Ctrl+D shows the list, and Ctrl+Shift+W closes the studies.
    p.key_press_modifiers(Modifiers::COMMAND, Key::D);
    p.run_steps(3);
    assert!(is_grey(&p, "ROI"));
    assert_eq!(app(&mut p).views.len(), 1);
    let close = Modifiers::COMMAND | Modifiers::SHIFT;
    p.key_press_modifiers(close, Key::W);
    until(&mut p, "no study", |a| a.views.is_empty());
    let tabs = &app(&mut p).windows.dock;
    assert_eq!(
        tabs.iter_all_tabs().map(|t| *t.1).next(),
        Some(Tab::Studies)
    );
}

#[test]
fn meta_data_and_movies_are_where_horos_has_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    open(&mut p, "EX-0003");
    let count = |p: &mut Program| {
        let features = &app(p).features;
        [features.meta_data.pages.len(), features.movie.pages.len()]
    };
    // From the list, for the selected study, where its window is not in the way yet.
    p.key_press_modifiers(Modifiers::COMMAND, Key::D);
    p.run_steps(3);
    menu(&p, "File").click();
    p.run_steps(3);
    let entry = p.get_by_label_contains("Meta-Data\u{2026}");
    assert!(!entry.accesskit_node().is_disabled());
    p.key_press(Key::Escape);
    p.run_steps(3);
    menu(&p, "File").click();
    p.run_steps(3);
    menu(&p, "Export").hover();
    p.run_steps(5);
    assert!(p.query_by_label_contains("Export to Movie").is_some());
    p.key_press(Key::Escape);
    p.run_steps(3);

    menu(&p, "Window").click();
    p.run_steps(3);
    let title = view(app(&mut p)).unwrap().title();
    p.get_all_by_role(Role::RadioButton)
        .find(|n| n.accesskit_node().label().is_some_and(|l| l == title))
        .expect("the study")
        .click();
    p.run_steps(3);
    assert_eq!(count(&mut p), [0, 0]);
    menu(&p, "2D Viewer").click();
    p.run_steps(3);
    p.get_by_label_contains("DICOM Meta-Data").click();
    p.run_steps(5);
    assert_eq!(count(&mut p), [1, 0]);
}

#[test]
fn a_movie_of_the_series_in_front_with_the_key() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, print::make);
    open(&mut p, "EX-6000");
    p.key_press_modifiers(Modifiers::COMMAND, Key::S);
    p.run_steps(5);
    assert_eq!(app(&mut p).features.movie.pages.len(), 1);
}
