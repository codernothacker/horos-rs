//! The settings for PET, on the made-up study of the MPR part.

use super::pet::{INVERTED, PetDefaults};
use super::tools_tests::{active, program, settle, study};
use super::{MouseTool, StudyView};
use crate::app::App;
use crate::mpr::look::CLUTS;
use crate::testing::make_test_data::mpr::SUV_FACTOR;
use crate::testing::*;
use eframe::egui::{PointerButton, vec2};
use egui_kittest::kittest::Queryable;
use viewer_types::Window;

fn pet() -> PetDefaults {
    PetDefaults {
        in_suv: true,
        from: 1.0,
        to: 9.0,
        alone: INVERTED.into(),
        on_top: "HotIron".into(),
        opacity: "Logarithmic Table".into(),
        fixed_minimum: true,
        fuse: false,
    }
}

/// Lower and upper end in SUV.
fn ends(window: Window) -> [f64; 2] {
    let half = window.width / 2.0;
    [window.center - half, window.center + half].map(|v| (v * SUV_FACTOR * 1e6).round() / 1e6)
}

fn show(p: &mut Program, name: &str) {
    let id = study(p).id;
    let of = study(p).series_named(name).unwrap();
    app(p).with_view(id, |v, s| v.show_series(0, of, s));
    settle(p);
    until(p, "window", |a: &App| {
        view(a)
            .and_then(StudyView::active)
            .is_some_and(|c| !c.pet_soon)
    });
    p.run_steps(3);
}

fn text(p: &mut Program) -> String {
    let cells = active(p).cells();
    let all = cells.iter().flat_map(|c| &c.written);
    all.map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn pet_begins_as_the_settings_say() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["CT"]);
    // Without the settings it is as every other series.
    show(&mut p, "PET");
    let state = active(&mut p).viewport.state().clone();
    assert!(!state.invert);
    let usual = active(&mut p).viewport.windowing().unwrap().window;
    assert_ne!(ends(usual), [1.0, 9.0]);
    show(&mut p, "CT");

    app(&mut p).settings_mut().viewer.pet = pet();
    show(&mut p, "PET");
    assert!(active(&mut p).viewport.state().invert);
    let now = active(&mut p).viewport.windowing().unwrap().window;
    assert_eq!(ends(now), [1.0, 9.0]);
    assert!(!text(&mut p).contains("No SUV"));

    // Up makes the upper end higher, and to the right nothing changes.
    app(&mut p).settings_mut().viewer.mouse.left = MouseTool::Window;
    let middle = p.get_by_label_contains("Image 1 of").rect().center();
    drag(&mut p, PointerButton::Primary, middle, vec2(40.0, -30.0));
    let [low, high] = ends(active(&mut p).viewport.windowing().unwrap().window);
    assert_eq!(low, 1.0);
    assert!(high > 9.1, "{high}");

    // Without a weight there is no SUV: the window of the file, and the reason.
    show(&mut p, "PET no weight");
    assert!(active(&mut p).viewport.state().invert);
    let file = active(&mut p).viewport.windowing().unwrap().window;
    assert!(file.width > 100.0, "{file:?}");
    assert!(text(&mut p).contains("No SUV: missing"), "{}", text(&mut p));

    // CT is no PET.
    show(&mut p, "CT");
    assert!(!active(&mut p).viewport.state().invert);
    assert!(!text(&mut p).contains("No SUV"));

    let id = study(&mut p).id;
    let of = study(&mut p).series_named("PET").unwrap();
    app(&mut p).with_view(id, |v, s| v.fuse(0, of, s));
    settle(&mut p);
    p.run_steps(3);
    let look = active(&mut p).over().unwrap().look.clone().unwrap();
    assert_eq!(ends(look.window), [1.0, 9.0]);
    assert_eq!(CLUTS[look.clut].name, "HotIron");
    assert_eq!(look.opacity_name(), Some("Logarithmic Table"));
    assert!(!look.invert);
}
