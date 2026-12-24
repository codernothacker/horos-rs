//! PET over CT in the viewer, on the made-up study of the MPR part.

use super::fusion::Laid;
use super::{State, StudyView};
use crate::app::App;
use crate::mpr::look::HOT as HOT_COLOURS;
use crate::testing::make_test_data::mpr::{self as data, HOT, HOT_SUV, SUV_FACTOR};
use crate::testing::*;
use eframe::egui::{PointerButton, Pos2, vec2};
use egui_kittest::kittest::Queryable;
use std::path::Path;
use viewer_engine::{Command, Refusal};
use viewer_library::SeriesId;
use viewer_mpr::View;

fn program(folder: &Path) -> Program {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, "EX-3001");
    let a = app(&mut p);
    let id = view(a).unwrap().id;
    a.set_layout(id, 1, 1);
    let ct = series(&mut p, "CT");
    let a = app(&mut p);
    a.with_view(id, |v, s| v.show_series(0, ct, s));
    settle(&mut p);
    p
}

fn study(p: &mut Program) -> &mut StudyView {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap()
}

fn series(p: &mut Program, description: &str) -> SeriesId {
    study(p).series_named(description).unwrap()
}

fn settle(p: &mut Program) {
    p.run_steps(2);
    until(p, "view", |a: &App| view(a).is_some_and(StudyView::settled));
    p.run_steps(2);
}

fn fuse(p: &mut Program, description: &str) {
    let over = series(p, description);
    let a = app(p);
    let id = view(a).unwrap().id;
    a.with_view(id, |v, s| v.fuse(0, over, s));
    settle(p);
}

/// Where a point of the patient is on the screen.
fn at(p: &mut Program, point: [f64; 3]) -> Pos2 {
    let content = study(p).active().unwrap();
    let plane = content.header().unwrap().geometry.unwrap();
    let (x, y, off) = plane.patient_to_pixel(point);
    assert!(off.abs() < 1.1, "{off}");
    let on = content.viewport.pixel_to_screen([x, y]).unwrap();
    let frame = content.viewport.state().frame + 1;
    let label = format!("Image {frame} of {}", content.viewport.frame_count());
    let rect = p.get_by_label(&label).rect();
    rect.min + vec2(on[0] as f32, on[1] as f32) / p.ctx.pixels_per_point()
}

fn go_to(p: &mut Program, z: f64) {
    let geometry = study(p).active().unwrap().geometry();
    let places = geometry.slices.iter().enumerate();
    let places = places.filter_map(|(i, s)| Some((i, (s.as_ref()?.plane.origin[2] - z).abs())));
    let near = places.min_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
    study(p).apply(Command::GoTo(near));
    settle(p);
}

fn written(p: &mut Program) -> Vec<String> {
    let cells = study(p).active().unwrap().cells();
    let all = cells.iter().flat_map(|c| &c.written);
    all.map(|(text, _)| text.clone()).collect()
}

fn laid(p: &mut Program) -> Option<Laid> {
    let cell = &study(p).active().unwrap().cells()[0];
    cell.slice().map(|s| s.laid())
}

#[test]
fn both_values_are_under_the_pointer() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    choose(&mut p, "Series on top", "PT 2  PET");
    settle(&mut p);
    go_to(&mut p, HOT[2]);
    assert_eq!(laid(&mut p), Some(Laid::Shown));
    let place = at(&mut p, HOT);
    p.hover_at(place);
    p.run_steps(2);
    let texts = written(&mut p);
    let value = format!("PT {HOT_SUV:.2} SUVbw ({:.0} Bq/ml)", HOT_SUV / SUV_FACTOR);
    let probe = |t: &String| t.contains(" HU") && t.contains(&value);
    assert!(texts.iter().any(probe), "{value}: {texts:?}");
    let mark = |t: &String| t.starts_with("PT PET on top, 50 %") && t.ends_with("SUVbw");
    assert!(texts.iter().any(mark), "{texts:?}");

    // Also without annotations.
    app(&mut p).settings_mut().viewer.annotations = false;
    p.run_steps(2);
    assert_eq!(written(&mut p).len(), 1);
    app(&mut p).settings_mut().viewer.annotations = true;

    // The window of one, then of the other.
    let window = |p: &mut Program| {
        let content = study(p).active().unwrap();
        let below = content.viewport.windowing().unwrap().window;
        (below, content.over().unwrap().look.clone().unwrap())
    };
    let before = window(&mut p);
    assert_eq!(before.1.clut, HOT_COLOURS);
    drag(&mut p, PointerButton::Primary, place, vec2(40.0, 10.0));
    let below = window(&mut p);
    assert!(below.0 != before.0 && below.1 == before.1);
    let over = study(&mut p).active_mut().unwrap().over_mut().unwrap();
    over.own_window = true;
    over.opacity = 0.7;
    drag(&mut p, PointerButton::Primary, place, vec2(40.0, 10.0));
    let above = window(&mut p);
    assert!(above.0 == below.0 && above.1 != below.1);

    // It comes back.
    let saved = study(&mut p).save();
    let text = serde_json::to_string(&saved).unwrap();
    let again: super::SavedView = serde_json::from_str(&text).unwrap();
    assert_eq!(again, saved);
    assert!(again.pictures()[0].as_ref().unwrap().fused);
    let a = app(&mut p);
    let id = view(a).unwrap().id;
    a.with_view(id, |v, s| v.read(s));
    settle(&mut p);
    until(&mut p, "fusion", |a| {
        let content = view(a).and_then(StudyView::active);
        content.is_some_and(|c| c.over().is_some() && c.settled())
    });
    p.run_steps(3);
    assert_eq!(window(&mut p), above);
    let over = study(&mut p).active().unwrap().over().unwrap();
    assert_eq!((over.opacity, over.own_window), (0.7, true));

    choose(&mut p, "Series on top", "Off");
    settle(&mut p);
    assert!(!written(&mut p).iter().any(|t| t.contains("PT")));
}

#[test]
fn another_frame_of_reference_needs_the_choice_of_the_user() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let refused = Refusal::DifferentFrameOfReference;
    fuse(&mut p, "PET moved");
    assert_eq!(laid(&mut p), Some(Laid::Refused(refused)));
    p.get_by_label("These series may not fit");
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(study(&mut p).active().unwrap().over().is_none());

    fuse(&mut p, "PET moved");
    p.get_by_label("Lay over anyway").click();
    p.run_steps(3);
    settle(&mut p);
    let notice = format!("Fused by user choice: {refused}");
    for image in [0, 9, 20] {
        study(&mut p).apply(Command::GoTo(image));
        settle(&mut p);
        assert_eq!(laid(&mut p), Some(Laid::Despite(refused)));
        assert!(written(&mut p).contains(&notice), "{:?}", written(&mut p));
    }
    assert!(p.query_by_label("Lay over anyway").is_none());
}

#[test]
fn a_series_dropped_on_another_asks_what_is_wanted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let pet = series(&mut p, "PET");
    let ct = series(&mut p, "CT");
    let drop = |p: &mut Program| {
        let a = app(p);
        let id = view(a).unwrap().id;
        let at = Pos2::new(600.0, 400.0);
        a.with_view(id, |v, s| v.drop_series(0, pet, Some(at), s));
        p.run_steps(3);
    };
    drop(&mut p);
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    let content = study(&mut p).active().unwrap();
    assert!(content.row.id == ct && content.over().is_none());

    drop(&mut p);
    p.get_by_label("Fusion: lay it over").click();
    settle(&mut p);
    let content = study(&mut p).active().unwrap();
    assert_eq!(content.row.id, ct);
    assert_eq!(content.over().map(|o| o.row.id), Some(pet));

    drop(&mut p);
    p.get_by_label("Show it here").click();
    settle(&mut p);
    let content = study(&mut p).active().unwrap();
    assert!(content.row.id == pet && content.over().is_none());
    assert_eq!(content.state(), State::Shown);
}

#[test]
fn other_planes_open_in_mpr_at_the_same_place_with_the_same_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    fuse(&mut p, "PET");
    go_to(&mut p, HOT[2]);
    study(&mut p).apply(Command::DragWindow { dx: 30.0, dy: 5.0 });
    p.run_steps(2);
    let window = study(&mut p).active().unwrap().viewport.windowing();
    let id = study(&mut p).study;
    // The images are axial already.
    tool(&mut p, "Axial");
    assert!(app(&mut p).features.mpr.window(1).is_none());
    for (tab, view) in [(1, Some(View::Coronal)), (2, None)] {
        match view {
            Some(_) => tool(&mut p, "Coronal"),
            None => choose(&mut p, "2D/3D", "2D Orthogonal MPR"),
        }
        until(&mut p, "planes", |a| {
            let scene = a.features.mpr.window(tab).and_then(|w| w.scene());
            scene.is_some_and(|s| s.over.is_some())
        });
        p.run_steps(2);
        let scene = app(&mut p).features.mpr.window(tab).unwrap();
        let scene = scene.scene().unwrap();
        assert_eq!(scene.enlarged, view);
        let look = &scene.base.look;
        let now = window.unwrap();
        assert_eq!((look.window, look.voi), (now.window, now.function));
        assert!((scene.planes.get().crosshair()[2] - HOT[2]).abs() < 1.1);
        app(&mut p).open(id, None);
        p.run_steps(3);
    }
}
