use super::Tab;
use crate::testing::{Program, app, open, until, with_studies};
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
