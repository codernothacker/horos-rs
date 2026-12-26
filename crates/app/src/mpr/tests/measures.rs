//! Lengths, angles and points in the planes.

use super::super::measure::{Lies, value};
use super::*;
use viewer_library::SpaceMeasure;

fn on_screen(p: &mut Program, tab: u32, view: View, pixel: [f64; 2]) -> Pos2 {
    at(scene(p, tab), view, pixel)
}

fn click(p: &mut Program, at: Pos2) {
    p.hover_at(at);
    p.step();
    p.drag_at(at);
    p.drop_at(at);
    p.run_steps(2);
}

fn in_library(p: &mut Program) -> Vec<SpaceMeasure> {
    until(p, "the library", |a| a.features.mpr.closing().is_none());
    let study = window_study(p);
    app(p)
        .with_features(|_, cx| cx.services.library.space_measures(study).unwrap())
        .unwrap()
}

fn window_study(p: &mut Program) -> StudyId {
    let mut all = app(p).features.mpr.windows.values();
    all.find_map(|w| w.study.as_ref().map(|s| s.row.id))
        .unwrap()
}

/// From a plain pixel to another one, with the tool for lengths.
fn length(p: &mut Program, tab: u32, view: View, from: [f64; 2], by: [f32; 2]) -> f64 {
    p.key_press(Key::L);
    p.step();
    let from = on_screen(p, tab, view, from);
    drag(p, PointerButton::Primary, from, by.into());
    p.key_press(Key::Escape);
    p.run_steps(2);
    let mm = scene(p, tab).planes.output(view).plane.col_spacing;
    f64::from(by[0]).hypot(f64::from(by[1])) * mm
}

#[test]
fn a_length_belongs_to_the_patient_and_not_to_the_plane() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let start = scene(&mut p, tab).planes.get().moment();
    // Across the lines of the other planes, which a tool does not take.
    let [c, r] = scene(&mut p, tab).planes.output(View::Axial).crosshair;
    let mm = length(&mut p, tab, View::Axial, [c - 30.0, r - 20.0], [80.0, 60.0]);
    assert_eq!(scene(&mut p, tab).planes.get().moment(), start);
    let all = in_library(&mut p);
    assert_eq!(all.len(), 1);
    assert!((value(&all[0].points).unwrap() - mm).abs() < 1e-6);
    assert_eq!((all[0].slab, all[0].phase), (0.0, None));
    let text = format!("Length {mm:.1} mm");
    let seen = |p: &Program| p.query_all_by_label_contains(&text).count();
    assert_eq!(seen(&p), 1);

    // One slice further it is marked, and then gone.
    let beside = "beside this plane";
    let slice = |p: &mut Program, steps| {
        scene(p, tab).apply(Move::Scroll {
            view: View::Axial,
            steps,
        });
        p.step();
    };
    slice(&mut p, 1.0);
    assert_eq!(p.query_all_by_label_contains(beside).count(), 1);
    slice(&mut p, 1.0);
    assert_eq!(seen(&p), 0);
    // Inside a slab it is seen, but does not lie in its middle.
    scene(&mut p, tab).set_slab(10.0, SlabMode::Max);
    p.step();
    assert_eq!(p.query_all_by_label_contains(beside).count(), 1);

    // Undo takes the planes back first, and then what was made in them.
    for steps in [3, 1] {
        for _ in 0..steps {
            assert_eq!(scene(&mut p, tab).measured().len(), 1);
            p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
            p.step();
        }
        if steps == 3 {
            assert_eq!(scene(&mut p, tab).planes.get().moment(), start);
        }
    }
    assert!(scene(&mut p, tab).measured().is_empty());
    assert!(in_library(&mut p).is_empty());
    p.key_press_modifiers(Modifiers::COMMAND, Key::Y);
    p.step();
    assert_eq!(in_library(&mut p), all);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Y);
    p.step();
    assert_ne!(scene(&mut p, tab).planes.get().moment(), start);

    // Another window of the study has it, too, but not with other coordinates.
    let other = open(&mut p, 3000, "Straight");
    assert_eq!(scene(&mut p, other).measured().len(), 1);
    assert!(scene(&mut p, other).remove_measures(|_| true));
    p.run_steps(2);
    assert!(scene(&mut p, tab).measured().is_empty());
    assert!(in_library(&mut p).is_empty());
}

#[test]
fn the_value_is_right_on_an_oblique_plane_and_leads_back_to_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let turn = |p: &mut Program| {
        for (view, radians) in [(View::Axial, 0.5), (View::Coronal, -0.35)] {
            scene(p, tab).apply(Move::RotateLines {
                view,
                radians,
                only: None,
            });
        }
        p.step();
    };
    turn(&mut p);
    let view = View::Axial;
    let normal = scene(&mut p, tab).planes.get().normal(view);
    assert!(normal.iter().all(|v| v.abs() > 0.1), "{normal:?}");
    let [c, r] = scene(&mut p, tab).planes.output(view).crosshair;
    let mm = length(&mut p, tab, view, [c + 20.0, r + 15.0], [45.0, 40.0]);

    // The first side with a drag, the other one with a click.
    p.key_press(Key::A);
    p.step();
    let first = [c - 60.0, r + 10.0];
    let from = on_screen(&mut p, tab, view, first);
    drag(&mut p, PointerButton::Primary, from, vec2(50.0, 0.0));
    assert!(scene(&mut p, tab).measures.begun.is_some());
    click(&mut p, from + vec2(20.0, 30.0));
    p.key_press(Key::Escape);
    p.run_steps(2);
    let degrees = 45.0;
    let all = in_library(&mut p);
    assert!((value(&all[0].points).unwrap() - mm).abs() < 1e-6);
    assert!((value(&all[1].points).unwrap() - degrees).abs() < 1e-6);
    // Ends at all three coordinates.
    let points = &all[0].points;
    assert!((0..3).all(|i| (points[0][i] - points[1][i]).abs() > 0.5));

    // Out of sight with other planes. The list turns them until all of it is there again.
    p.get_by_label("Planes as at the start (R)").click();
    p.run_steps(2);
    for (i, m) in all.iter().enumerate() {
        let s = scene(&mut p, tab);
        assert!(View::ALL.iter().all(|v| s.lies(*v, m) != Some(Lies::On)));
        open_menu(&mut p, "Measure");
        assert_eq!(p.query_all_by_label_contains("Not in sight").count(), 2);
        let title = ["Length   ", "Angle   45.0°"][i];
        p.get_by_label_contains(title).click();
        p.run_steps(3);
        p.key_press(Key::Escape);
        p.run_steps(3);
        let s = scene(&mut p, tab);
        assert_eq!(s.lies(s.active, m), Some(Lies::On), "{i}");
        let normals = normals(s);
        assert!(viewer_types::dot(normals[0], normals[1]).abs() < 1e-9);
        p.key_press(Key::R);
        p.run_steps(2);
    }
}

#[test]
fn a_slab_warns_and_points_have_the_value_of_the_volume() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let view = View::Axial;
    let [c, r] = scene(&mut p, tab).planes.output(view).crosshair;
    // Chosen in the menu.
    choose(&mut p, "Measure", "Point (X): the value at a place");
    let there = on_screen(&mut p, tab, view, [c + 30.0, r + 25.0]);
    click(&mut p, there);
    p.key_press(Key::Escape);
    p.run_steps(2);
    let point = in_library(&mut p).remove(0);
    let s = scene(&mut p, tab);
    let value = s.base.volume.as_ref().unwrap().sample(point.points[0]);
    let text = format!("Point {}", crate::mpr::look::reading(&value.unwrap()));
    // Two planes cross at most places, but this one is only in the axial.
    assert_eq!(p.query_all_by_label_contains(&text).count(), 1);

    let warning = "Measured in the middle of a 8.0 mm slab: the true length can be greater";
    scene(&mut p, tab).set_slab(8.0, SlabMode::Max);
    p.step();
    assert!(p.query_by_label_contains(warning).is_none());
    p.key_press(Key::L);
    p.run_steps(2);
    assert_eq!(p.query_all_by_label_contains(warning).count(), 3);
    p.key_press(Key::Escape);
    p.run_steps(2);
    length(&mut p, tab, view, [c + 20.0, r - 60.0], [50.0, 10.0]);
    let made = in_library(&mut p).remove(1);
    assert_eq!(made.slab, 8.0);
    scene(&mut p, tab).set_slab(0.0, SlabMode::Mean);
    p.run_steps(2);
    // Said for ever, because what was measured does not change.
    assert_eq!(p.query_all_by_label_contains("made in a slab").count(), 1);

    // An end is moved, and moved back.
    let end = on_screen(&mut p, tab, view, [c + 70.0, r - 50.0]);
    drag(&mut p, PointerButton::Primary, end, vec2(30.0, 0.0));
    let moved = in_library(&mut p).remove(1);
    assert_eq!(moved.uid, made.uid);
    assert!(far(moved.points[0], made.points[0]) < 1e-9);
    let mm = scene(&mut p, tab).planes.output(view).plane.col_spacing;
    assert!((far(moved.points[1], made.points[1]) - 30.0 * mm).abs() < 1e-6);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.step();
    assert_eq!(in_library(&mut p).remove(0), point);
    assert_eq!(scene(&mut p, tab).measured()[1], made);

    // Chosen by a click on the line, and removed.
    let middle = on_screen(&mut p, tab, view, [c + 45.0, r - 55.0]);
    click(&mut p, middle);
    assert_eq!(scene(&mut p, tab).measures.chosen, Some(made.uid));
    p.key_press(Key::Delete);
    p.step();
    assert_eq!(in_library(&mut p), [point]);
    close(&mut p, tab);
    let again = open(&mut p, 3000, "Straight");
    assert_eq!(scene(&mut p, again).measured().len(), 1);
}

#[test]
fn a_length_of_one_phase_is_marked_in_the_others() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3002, "Cine");
    let [c, r] = scene(&mut p, tab).planes.output(View::Axial).crosshair;
    length(&mut p, tab, View::Axial, [c + 10.0, r + 10.0], [40.0, 20.0]);
    let made = in_library(&mut p).remove(0);
    assert_eq!(made.phase, Some(0));
    let lies = |p: &mut Program| scene(p, tab).lies(View::Axial, &made);
    assert_eq!(lies(&mut p), Some(Lies::On));
    scene(&mut p, tab).time.as_mut().unwrap().go(2);
    until(&mut p, "the phase", settled);
    assert_eq!(lies(&mut p), Some(Lies::Beside));
    scene(&mut p, tab).show_measure(&made);
    until(&mut p, "the phase", settled);
    assert_eq!(lies(&mut p), Some(Lies::On));
}

/// In a low view with its texts below, the only room for a label can be above.
#[test]
fn a_label_finds_the_room_above_what_is_written() {
    use super::super::measure::free;
    use eframe::egui::{Rect, vec2};
    let view = Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 200.0));
    let text = Rect::from_min_size(pos2(20.0, 120.0), vec2(80.0, 30.0));
    assert_eq!(free(text, view, &[]), text);
    let low = Rect::from_min_max(pos2(0.0, 135.0), pos2(300.0, 200.0));
    let there = free(text, view, &[low]);
    assert!(
        view.contains_rect(there) && !there.intersects(low),
        "{there}"
    );
    let top = Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 70.0));
    let there = free(text, view, &[top, text]);
    assert!(there.top() >= text.bottom() && view.contains_rect(there));
}
