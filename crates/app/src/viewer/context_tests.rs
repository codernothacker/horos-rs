//! The menu of the right button, opened and used with the mouse.

use super::mouse::MouseTool;
use crate::roi::tests::{at, last, program, pull, rois, settle, study, take};
use crate::testing::{Program, app, drag};
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::kittest::{By, NodeT, Queryable};
use viewer_engine::Zoom;
use viewer_roi_tools::Tool;

pub fn right_click(p: &mut Program, pos: Pos2) {
    p.hover_at(pos);
    p.step();
    for pressed in [true, false] {
        p.event(Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    }
    p.run_steps(3);
}

/// The whole text of an entry, which has its key behind the name.
fn entry(p: &Program, name: &str) -> Option<String> {
    let all = p.query_all(By::new().predicate(|_| true));
    let mut all = all.filter_map(|n| n.accesskit_node().label());
    all.find(|l| {
        l.strip_prefix(name)
            .is_some_and(|key| key.is_empty() || key.starts_with(' ') && key.len() < 8)
    })
}

pub fn choose(p: &mut Program, name: &str) {
    let full = entry(p, name).unwrap_or_else(|| panic!("no {name}"));
    p.get_by_label(&full).click();
    p.run_steps(4);
}

fn zoom(p: &mut Program) -> f64 {
    study(p).active().unwrap().viewport.view().unwrap().zoom
}

fn is_shown(p: &Program, name: &str) -> bool {
    entry(p, name).is_some()
}

#[test]
fn the_right_button_opens_a_menu_on_an_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let here = at(&mut p, 40.0, 90.0);
    // A drag does what is chosen for the button, and opens nothing.
    let before = zoom(&mut p);
    drag(&mut p, PointerButton::Secondary, here, vec2(0.0, -60.0));
    p.run_steps(3);
    assert!(zoom(&mut p) > before * 1.3);
    assert!(!is_shown(&p, "Scale To Fit"));

    let here = at(&mut p, 60.0, 80.0);
    right_click(&mut p, here);
    for entry in [
        "Tools",
        "Window Width & Level",
        "Orientation",
        "Key Image",
        "Series",
        "Tiling",
        "ROIs",
        "Export",
    ] {
        assert!(is_shown(&p, entry), "{entry}");
    }
    assert!(!is_shown(&p, "ROI Info\u{2026}"));
    choose(&mut p, "Scale To Fit");
    assert!(!is_shown(&p, "Scale To Fit"), "it stays open");
    assert!((zoom(&mut p) - before).abs() < 1e-6);
    let zoomed = &study(&mut p).active().unwrap().viewport;
    assert_eq!(zoomed.state().zoom, Zoom::Fit);

    // Menus inside of it open with a click.
    right_click(&mut p, here);
    choose(&mut p, "Tools");
    choose(&mut p, "Rotate");
    assert_eq!(
        app(&mut p).settings_mut().viewer.mouse.left,
        MouseTool::Rotate
    );
    right_click(&mut p, here);
    choose(&mut p, "Tools");
    choose(&mut p, "Length");
    assert_eq!(rois(&mut p).tool(), Some(Tool::Length));
    p.key_press(Key::Escape);
    p.run_steps(2);

    right_click(&mut p, here);
    choose(&mut p, "Key Image");
    settle(&mut p);
    assert!(study(&mut p).active().unwrap().is_key());
}

#[test]
fn the_right_button_on_an_roi_is_about_that_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::Q);
    pull(&mut p, &[(20.0, 40.0), (60.0, 70.0)]);
    settle(&mut p);
    pull(&mut p, &[(80.0, 40.0), (120.0, 70.0)]);
    settle(&mut p);
    // Without a tool, and the other one was drawn last.
    rois(&mut p).set_tool(None);
    p.run_steps(3);
    let inside = at(&mut p, 40.0, 55.0);
    let line = at(&mut p, 40.0, 40.0);
    right_click(&mut p, inside);
    assert!(is_shown(&p, "Scale To Fit") && !is_shown(&p, "Delete"));
    p.key_press(Key::Escape);
    p.run_steps(3);

    // Also with a tool it is a short one.
    rois(&mut p).set_tool(Some(Tool::Rect));
    p.run_steps(3);
    let there = at(&mut p, 40.0, 40.0);
    right_click(&mut p, there);
    let shown = (is_shown(&p, "Delete"), is_shown(&p, "Copy ROIs"));
    assert_eq!(shown, (true, false), "{line} {there}");
    choose(&mut p, "All ROIs");
    assert!(is_shown(&p, "Copy ROIs"));
    p.key_press(Key::Escape);
    p.run_steps(3);
    rois(&mut p).set_tool(None);
    p.run_steps(3);

    right_click(&mut p, line);
    choose(&mut p, "ROI Info\u{2026}");
    assert_eq!(rois(&mut p).tool(), Some(Tool::Select));
    let selected = rois(&mut p).first_selected().unwrap();
    assert_eq!(selected, rois(&mut p).on_image(0)[0]);
    assert!(app(&mut p).settings_mut().viewer.rois.list);
    app(&mut p).settings_mut().viewer.rois.list = false;
    rois(&mut p).set_tool(None);
    p.run_steps(3);

    let line = at(&mut p, 40.0, 40.0);
    right_click(&mut p, line);
    choose(&mut p, "Name\u{2026}");
    p.event(Event::Text("Liver".into()));
    p.run_steps(2);
    p.key_press(Key::Enter);
    p.run_steps(3);
    assert_eq!(rois(&mut p).on_image(0)[0].name, "Liver");
    rois(&mut p).set_tool(None);
    p.run_steps(3);

    let line = at(&mut p, 40.0, 40.0);
    right_click(&mut p, line);
    choose(&mut p, "Delete");
    let rest = rois(&mut p).on_image(0);
    assert!(rest.len() == 1 && rest[0].name.is_empty());
    assert_eq!(last(&mut p), rest[0]);
    // The usual keys bring it back, although the mouse belongs to the viewer.
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.run_steps(2);
    let names: Vec<_> = rois(&mut p)
        .on_image(0)
        .iter()
        .map(|r| r.name.clone())
        .collect();
    assert_eq!(names, ["Liver", ""]);
}
