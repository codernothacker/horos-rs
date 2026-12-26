//! The program with MPR windows, without a screen. Tests that need an adapter are skipped
//! where there is none, unless `VIEWER_REQUIRE_GPU=1`.

use super::gpu::{Detail, Gfx, Pace, display};
use super::*;
use crate::app::App;
use crate::testing::{
    self, Program, app, choose, drag, make_test_data, open_menu, tool, until, wheel,
};
use eframe::egui::{Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::kittest::Queryable;
use make_test_data::mpr as data;
use std::path::Path;
use std::sync::MutexGuard;
use std::time::Duration;
use viewer_mpr::{Command as Move, SlabMode, View};
use viewer_render::{headless, memory, wgpu};
use viewer_types::Vec3;

mod films;
mod handing;
mod measures;
mod saving;

fn program(folder: &Path) -> Program {
    testing::with_data(folder, data::STUDIES, data::make)
}

fn series(p: &mut Program, study: u32, description: &str) -> SeriesId {
    let found = app(p).with_features(|_, cx| {
        let library = cx.services.library;
        let uid = format!("2.25.301794261948172.{study}");
        let study = library.studies_by_study_instance_uid(&uid).unwrap()[0].id;
        let all = library.series(study).unwrap();
        all.iter()
            .find(|s| s.description == description)
            .map(|s| s.id)
    });
    found.flatten().expect("the series is in the library")
}

fn start(p: &mut Program, command: Command) -> u32 {
    app(p).request(Request::To(Kind::Mpr, command));
    p.step();
    app(p).features.mpr.last
}

fn settled(a: &App) -> bool {
    a.features.mpr.settled()
}

fn open(p: &mut Program, study: u32, description: &str) -> u32 {
    let series = series(p, study, description);
    let tab = start(p, Command::OpenSeries(series));
    until(p, "the MPR window", settled);
    p.step();
    tab
}

fn fuse(p: &mut Program, over: &str) -> u32 {
    let (base, over) = (series(p, 3001, "CT"), series(p, 3001, over));
    let tab = start(p, Command::Fuse(base, over));
    until(p, "both series", settled);
    p.step();
    tab
}

fn window(p: &mut Program, tab: u32) -> &mut Window {
    app(p).features.mpr.window_mut(tab).expect("the window")
}

fn scene(p: &mut Program, tab: u32) -> &mut Scene {
    window(p, tab).scene_mut().expect("a volume")
}

fn failure(p: &mut Program, tab: u32) -> String {
    match &window(p, tab).stage {
        Stage::Failed(reason, _) => reason.clone(),
        _ => panic!("the series was not refused"),
    }
}

fn close(p: &mut Program, tab: u32) {
    app(p).request(Request::Close(FeatureTab(Kind::Mpr, tab)));
    p.step();
    p.step();
    assert!(app(p).features.mpr.window(tab).is_none());
}

/// Where a point of a view is in the window. Pixels are points here.
fn at(scene: &Scene, view: View, pixel: [f64; 2]) -> Pos2 {
    let place = scene.places.iter().find(|p| p.0 == view).unwrap().1;
    pos2(
        place[0] as f32 + pixel[0] as f32 + 0.5,
        place[1] as f32 + pixel[1] as f32 + 0.5,
    )
}

fn far(a: Vec3, b: Vec3) -> f64 {
    let d: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    d.sqrt()
}

/// The crosshair of every view lies at the same patient position.
fn crosshair(scene: &Scene) -> Vec3 {
    let point = scene.planes.get().crosshair();
    for view in View::ALL {
        let out = scene.planes.output(view);
        let [c, r] = out.crosshair;
        let there = out.plane.pixel_to_patient(c, r);
        assert!(far(there, point) < 1e-6, "{view:?}: {there:?}, {point:?}");
    }
    point
}

fn normals(scene: &Scene) -> [Vec3; 3] {
    View::ALL.map(|v| scene.planes.get().normal(v))
}

fn s_zoom(p: &mut Program, tab: u32) -> f64 {
    scene(p, tab).planes.get().zoom(View::Axial)
}

#[test]
fn every_command_of_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let s = scene(&mut p, tab);
    assert!(s.notices().is_empty(), "{:?}", s.notices());
    let before = crosshair(s);
    let cross = s.planes.output(View::Axial).crosshair;
    let mm = s.planes.output(View::Axial).plane.col_spacing;
    let middle = at(s, View::Axial, cross);
    let beside = at(s, View::Axial, [cross[0] + 70.0, cross[1] + 60.0]);

    // Down shows the next slice.
    p.hover_at(beside);
    wheel(&mut p, -3.0, Modifiers::NONE);
    p.key_press(Key::ArrowUp);
    p.step();
    let now = crosshair(scene(&mut p, tab));
    assert!((far(now, before) - 4.0).abs() < 1e-6, "{now:?} {before:?}");
    assert_eq!((now[0], now[1]), (before[0], before[1]));

    drag(&mut p, PointerButton::Primary, middle, vec2(24.0, -10.0));
    let moved = crosshair(scene(&mut p, tab));
    assert!((moved[0] - now[0] - 24.0 * mm).abs() < 1e-6);
    assert!((moved[1] - now[1] + 10.0 * mm).abs() < 1e-6);

    // Turning a line keeps the planes perpendicular, and undo takes it back.
    let s = scene(&mut p, tab);
    let straight = normals(s);
    let [c, r] = s.planes.output(View::Axial).crosshair;
    let on_line = at(s, View::Axial, [c + 90.0, r]);
    drag(&mut p, PointerButton::Primary, on_line, vec2(0.0, 40.0));
    let turned = normals(scene(&mut p, tab));
    assert_eq!(turned[0], straight[0]);
    let angle = viewer_types::dot(turned[1], straight[1])
        .acos()
        .to_degrees();
    assert!(
        (angle - 40f64.atan2(90.0).to_degrees()).abs() < 0.1,
        "{angle}"
    );
    assert!(viewer_types::dot(turned[1], turned[2]).abs() < 1e-9);
    assert!(
        p.query_by_label_contains("Oblique, 24° from coronal")
            .is_some()
    );
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.step();
    assert_eq!(normals(scene(&mut p, tab)), straight);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Y);
    p.step();
    assert_eq!(normals(scene(&mut p, tab)), turned);
    p.get_by_label("Undo (Ctrl+Z)").click();
    p.step();
    p.step();
    assert_eq!(normals(scene(&mut p, tab)), straight);

    // Only one of them.
    scene(&mut p, tab).turn_one = true;
    drag(&mut p, PointerButton::Primary, on_line, vec2(0.0, 40.0));
    let one = normals(scene(&mut p, tab));
    assert!(one[1] != straight[1] && one[2] == straight[2]);
    p.get_by_label("Planes as at the start (R)").click();
    p.step();
    p.step();
    assert_eq!(normals(scene(&mut p, tab)), straight);

    // Window and level beside the lines, as in the 2D viewer.
    let old = scene(&mut p, tab).base.look.window;
    drag(&mut p, PointerButton::Primary, beside, vec2(30.0, -30.0));
    let new = scene(&mut p, tab).base.look.window;
    assert!(new.width > old.width && new.center > old.center);
    p.key_press(Key::I);
    p.step();
    assert!(scene(&mut p, tab).base.look.invert);

    // Zoom, pan and fit.
    p.hover_at(beside);
    wheel(&mut p, 2.0, Modifiers::COMMAND);
    for _ in 0..30 {
        p.step();
    }
    let zoom = scene(&mut p, tab).planes.get().zoom(View::Axial);
    assert!(zoom > 1.05, "{zoom}");
    let origin = |p: &mut Program| scene(p, tab).planes.output(View::Axial).plane.origin;
    let zoomed = origin(&mut p);
    drag(&mut p, PointerButton::Middle, beside, vec2(15.0, 0.0));
    assert!(far(origin(&mut p), zoomed) > 1.0);
    drag(&mut p, PointerButton::Secondary, beside, vec2(0.0, -20.0));
    let larger = scene(&mut p, tab).planes.get().zoom(View::Axial);
    assert!(larger > zoom * 1.1, "{larger} {zoom}");
    // The other tools of the left button.
    for (hint, by) in [
        ("Move (Ctrl, or the middle button)", vec2(15.0, 0.0)),
        ("Zoom (Shift, or the right button)", vec2(0.0, 20.0)),
        ("Next image (or the wheel)", vec2(0.0, 40.0)),
    ] {
        tool(&mut p, hint);
        let before = (origin(&mut p), s_zoom(&mut p, tab));
        drag(&mut p, PointerButton::Primary, beside, by);
        assert_ne!((origin(&mut p), s_zoom(&mut p, tab)), before, "{hint}");
    }
    // The image turns with the pointer about the middle of the view, and nothing else does.
    tool(&mut p, "Rotate the image in its plane");
    let s = scene(&mut p, tab);
    // The images end above the dock, so nothing of them is left out.
    let place = s.places.iter().find(|p| p.0 == View::Axial).unwrap().1;
    let half = [place[2], place[3]].map(|n| (f64::from(n) - 1.0) / 2.0);
    assert_eq!(s.planes.get().middle(View::Axial), half);
    let middle = at(s, View::Axial, s.planes.get().middle(View::Axial));
    let (before, planes) = (s.planes.output(View::Axial).plane, normals(s));
    let from = middle + vec2(60.0, 90.0);
    let way = vec2(-90.0, 60.0) - vec2(60.0, 90.0);
    drag(&mut p, PointerButton::Primary, from, way);
    let s = scene(&mut p, tab);
    let turned = s.planes.output(View::Axial).plane;
    // A quarter: what was left is up now.
    let up = turned.col_dir.map(|v| -v);
    let left = before.row_dir.map(|v| -v);
    assert!(viewer_types::dot(up, left) > 0.99, "{turned:?}");
    for (a, b) in normals(s).into_iter().zip(planes) {
        assert!(far(a, b) < 1e-9);
    }
    // It is kept with the window.
    let saved = s.planes.save();
    let mut again = super::turns::Planes::new(*s.planes.get().grid(), viewer_mpr::Start::Patient);
    again.restore(&saved);
    assert!(far(again.output(View::Axial).plane.row_dir, turned.row_dir) < 1e-9);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.step();
    // Space is for the axes, where nothing can be played.
    for on in [false, true] {
        p.key_press(Key::Space);
        p.step();
        assert_eq!(scene(&mut p, tab).axis, [on; 3]);
    }
    tool(&mut p, "Window Level (or hold Alt)");
    p.key_press(Key::F);
    p.step();
    let zoom = scene(&mut p, tab).planes.get().zoom(View::Axial);
    assert!((zoom - 1.0).abs() < 1e-9);

    // Slabs say their kind and thickness.
    let mode = "Mode of the slab";
    tool(&mut p, "Thick Slab");
    choose(&mut p, mode, "MIP - Max Intensity Projection");
    scene(&mut p, tab).set_slab(12.0, SlabMode::Max);
    p.step();
    assert_eq!(p.query_all_by_label_contains("MIP slab 12.0 mm").count(), 3);
    p.get_by_label_contains("Only in the axial view").click();
    p.step();
    choose(&mut p, mode, "Mean");
    assert_eq!(p.query_all_by_label_contains("MIP slab 12.0 mm").count(), 2);
    assert_eq!(
        p.query_all_by_label_contains("Mean slab 12.0 mm").count(),
        1
    );
    // A second click takes what is above the dock away.
    tool(&mut p, "Thick Slab");
    assert!(p.query_by_label(mode).is_none());

    // One view, and back.
    for _ in 0..2 {
        p.hover_at(beside);
        for pressed in [true, false, true, false] {
            p.event(eframe::egui::Event::PointerButton {
                pos: beside,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        p.step();
        p.step();
        let enlarged = scene(&mut p, tab).enlarged;
        if enlarged.is_some() {
            assert_eq!(enlarged, Some(View::Axial));
            assert_eq!(scene(&mut p, tab).places.len(), 1);
            // Two double clicks in a row would count as more than two clicks.
            for _ in 0..60 {
                p.step();
            }
        }
    }
    assert_eq!(scene(&mut p, tab).enlarged, None);

    // Three rows, and all views with the same magnification.
    tool(&mut p, "Views one below the other");
    let places = scene(&mut p, tab).places.clone();
    assert!(places.iter().all(|(_, r)| r[0] == places[0].1[0]));
    tool(&mut p, "Sync zoom: all planes with the same magnification");
    scene(&mut p, tab).active = View::Coronal;
    p.hover_at(beside);
    tool(&mut p, "patient");
    assert!(app(&mut p).settings_mut().mpr.patient_axes);
    p.get_by_label("Close MPR").click();
    p.step();
    p.step();
    assert!(app(&mut p).features.mpr.window(tab).is_none());
}

#[test]
fn refused_and_doubtful_series_say_why() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());

    let tab = open(&mut p, 3000, "One slice");
    let reason = failure(&mut p, tab);
    assert!(!reason.is_empty());
    assert!(p.query_by_label_contains(&reason).is_some());
    close(&mut p, tab);

    // Refused before anything is loaded, with a way out.
    app(&mut p).settings_mut().mpr.memory_mb = 1;
    let tab = open(&mut p, 3000, "Straight");
    let reason = failure(&mut p, tab);
    assert!(reason.contains("allow more memory"), "{reason}");
    app(&mut p).settings_mut().mpr.memory_mb = 1000;
    p.get_by_label("Try again").click();
    p.step();
    until(&mut p, "the volume", |a| {
        settled(a) && a.features.mpr.window(tab).unwrap().scene().is_some()
    });
    close(&mut p, tab);

    let tab = open(&mut p, 3000, "Two slices missing");
    let notices = scene(&mut p, tab).notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(p.query_by_label(&notices[0]).is_some());
    let marked = p.query_all_by_label_contains("partly interpolated").count();
    assert_eq!(marked, 3);
    close(&mut p, tab);

    let tab = open(&mut p, 3000, "Tilted");
    let notices = scene(&mut p, tab).notices();
    assert!(notices.iter().any(|n| n.contains("lean by 15.0°")));
    close(&mut p, tab);

    // Two b-values are no times.
    let tab = open(&mut p, 3003, "Diffusion");
    assert!(matches!(window(&mut p, tab).stage, Stage::Stacks(..)));
    assert!(p.query_by_label_contains("Phase").is_none());
    p.get_by_label_contains("800").click();
    p.step();
    until(&mut p, "one stack", |a| {
        settled(a) && a.features.mpr.window(tab).unwrap().scene().is_some()
    });
    let s = scene(&mut p, tab);
    assert!(s.time.is_none());
    assert!(s.notices()[0].contains("800"), "{:?}", s.notices());
}

#[test]
fn fusion_needs_one_frame_of_reference_or_a_choice() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());

    let tab = fuse(&mut p, "PET");
    let s = scene(&mut p, tab);
    let over = s.over.as_ref().expect("fused without a question");
    assert_eq!(over.fusion.notice(), None);
    let read = over.fusion.read(data::HOT);
    assert!((read.base.unwrap().value - 250.0).abs() < 1.0);
    let suv = read.overlay.unwrap().suv.unwrap();
    assert!((suv - data::HOT_SUV).abs() < 0.01, "{suv}");
    // The windows are those of each volume.
    let old = (s.base.look.clone(), over.layer.look.clone());
    s.window_of_over = true;
    let place = s.places[0].1;
    let corner = pos2(place[0] as f32 + 40.0, place[1] as f32 + 70.0);
    drag(&mut p, PointerButton::Primary, corner, vec2(25.0, 0.0));
    let s = scene(&mut p, tab);
    assert_eq!(s.base.look, old.0);
    assert_ne!(s.over.as_ref().unwrap().layer.look, old.1);
    tool(&mut p, "Fusion");
    p.get_by_label("Series on top").click();
    p.run_steps(4);
    assert!(p.query_by_label("SUVbw").is_some());
    p.key_press(Key::Escape);
    p.run_steps(3);
    choose(&mut p, "Lay a series over", "Remove series on top");
    assert!(scene(&mut p, tab).over.is_none());
    close(&mut p, tab);

    let tab = fuse(&mut p, "PET moved");
    assert!(scene(&mut p, tab).over.is_none());
    p.get_by_label("Leave it out").click();
    p.step();
    p.step();
    assert!(matches!(window(&mut p, tab).adding, Adding::Nothing));
    close(&mut p, tab);

    let tab = fuse(&mut p, "PET moved");
    p.get_by_label("Fuse anyway").click();
    p.step();
    p.step();
    let s = scene(&mut p, tab);
    let notice = s.over.as_ref().unwrap().fusion.notice().expect("a mark");
    assert!(View::ALL.iter().all(|v| s.marks(*v).contains(&notice)));
    let marked = p.query_all_by_label_contains(&notice).count();
    assert!(marked >= 4, "three images and the bar, not {marked}");
    // Aligned with points that are 5 mm apart in both.
    let s = scene(&mut p, tab);
    for to in [[0.0, 0.0, 20.0], [30.0, 0.0, 60.0], [0.0, 25.0, 90.0]] {
        let over = s.over.as_mut().unwrap();
        over.mark([to[0] + 5.0, to[1], to[2]], true);
        over.mark(to, false);
    }
    let over = s.over.as_mut().unwrap();
    over.align();
    assert_eq!(over.align_error, None);
    let moved = over.fusion.base_to_overlay().point([5.0, 0.0, 0.0]);
    assert!(far(moved, [0.0; 3]) < 1e-6, "{moved:?}");
    p.step();
    tool(&mut p, "Fusion");
    p.get_by_label("Series on top").click();
    p.run_steps(4);
    assert!(p.query_all_by_label_contains("off by 0.0 mm").count() == 3);
    close(&mut p, tab);

    let tab = open(&mut p, 3001, "PET no weight");
    let s = scene(&mut p, tab);
    assert!(s.notices()[0].contains("SUV cannot be computed"));
    assert_eq!(s.base.unit().unwrap().name, "Bq/ml");
}

/// What is shown is the phase that the slider names, or nothing.
fn right_phase(p: &mut Program, tab: u32) {
    let Some(s) = app(p).features.mpr.window_mut(tab).unwrap().scene_mut() else {
        return;
    };
    let time = s.time.as_ref().unwrap();
    if let Some(shown) = &s.base.volume {
        let phase = time.store.current();
        let viewer_mpr::PhaseStatus::Ready(wanted) = time.store.get(phase) else {
            panic!("phase {phase} is shown before it is there");
        };
        assert!(Arc::ptr_eq(shown, &wanted));
        // Its sphere has the size of that phase.
        let edge = 10.0 + 4.0 * (phase as f64 + 1.0);
        let value = |r: f64| shown.sample([0.0, -r, 50.0]).unwrap().value;
        assert!(value(edge - 3.0) > 600.0 && value(edge + 3.0) < 500.0);
    } else {
        assert!(p.query_by_label_contains("Loading phase").is_some());
    }
}

#[test]
fn a_position_moves_the_crosshair_of_windows_with_that_series() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let go = |p: &mut Program, series, at| {
        start(p, Command::ShowPosition(series, at));
        p.step();
    };
    let (ct, pet) = (series(&mut p, 3001, "CT"), series(&mut p, 3001, "PET"));
    let other = series(&mut p, 3000, "Straight");

    // While the volume is being read, the place waits for it.
    let tab = start(&mut p, Command::OpenSeries(ct));
    start(&mut p, Command::ShowPosition(ct, data::HOT));
    until(&mut p, "the MPR window", settled);
    p.step();
    let near = |p: &mut Program, tab, wanted| {
        let at = crosshair(scene(p, tab));
        assert!(far(at, wanted) < 1e-6, "{at:?}, {wanted:?}");
    };
    near(&mut p, tab, data::HOT);
    let mut beside = data::HOT;
    beside[0] += 5.0;
    go(&mut p, ct, beside);
    near(&mut p, tab, beside);
    // Another series, and what is no place.
    go(&mut p, other, data::HOT);
    go(&mut p, ct, [f64::NAN; 3]);
    near(&mut p, tab, beside);
    close(&mut p, tab);

    // The series on top, in its own coordinates after it was moved.
    let tab = fuse(&mut p, "PET");
    let over = scene(&mut p, tab).over.as_mut().unwrap();
    let c = 0.6_f64.sqrt();
    let s = 0.4_f64.sqrt();
    let turned = |[x, y, z]: Vec3| [c * x - s * y + 3.0, s * x + c * y - 4.0, z + 5.0];
    let point = |x: f64, y: f64, z: f64| [x, y, z];
    let base = [
        point(0.0, 0.0, 0.0),
        point(50.0, 0.0, 0.0),
        point(0.0, 50.0, 20.0),
    ];
    let pairs = base.map(|base| viewer_mpr::PointPair {
        base,
        overlay: turned(base),
    });
    over.fusion.register(&pairs).unwrap();
    let there = turned(data::HOT);
    go(&mut p, pet, there);
    near(&mut p, tab, data::HOT);
}

#[test]
fn a_series_in_time_never_shows_another_phase() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let series = series(&mut p, 3002, "Cine");
    let tab = start(&mut p, Command::OpenSeries(series));
    until(&mut p, "the phases", |a| {
        a.features.mpr.window(tab).unwrap().scene().is_some()
    });
    for phase in [3, 1, 0, 2, 3] {
        scene(&mut p, tab).time.as_mut().unwrap().go(phase);
        for _ in 0..3 {
            p.step();
            right_phase(&mut p, tab);
        }
        until(&mut p, "the phase", settled);
        right_phase(&mut p, tab);
        assert!(scene(&mut p, tab).base.volume.is_some());
    }
    assert!(p.query_by_label_contains("Phase 4 of 4").is_some());
    p.get_by_label("Play (space)").click();
    let mut seen = vec![];
    for _ in 0..200 {
        p.step();
        right_phase(&mut p, tab);
        let phase = scene(&mut p, tab).time.as_ref().unwrap().store.current();
        if seen.last() != Some(&phase) {
            seen.push(phase);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(seen.len() > 4, "{seen:?}");
    assert!(seen.windows(2).all(|s| s[1] == (s[0] + 1) % 4), "{seen:?}");
}

#[test]
fn closing_frees_the_memory() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let volume = Arc::downgrade(scene(&mut p, tab).base.volume.as_ref().unwrap());
    assert!(volume.upgrade().is_some());
    close(&mut p, tab);
    assert!(volume.upgrade().is_none());

    // While it is loading, at any moment.
    let series = series(&mut p, 3000, "Straight");
    for steps in 0..12 {
        let tab = start(&mut p, Command::OpenSeries(series));
        for _ in 0..steps {
            p.step();
        }
        close(&mut p, tab);
    }
    for _ in 0..20 {
        p.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    let mpr = &app(&mut p).features.mpr;
    assert!(mpr.windows.is_empty() && mpr.settled());
    assert_eq!(mpr.room(&Settings::default()), 3072 << 20);
}

#[test]
fn windows_come_back_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let first = fuse(&mut p, "PET moved");
    window(&mut p, first).fuse_anyway();
    let s = scene(&mut p, first);
    s.over.as_mut().unwrap().opacity = 0.3;
    s.apply(Move::RotateLines {
        view: View::Coronal,
        radians: 0.4,
        only: None,
    });
    s.apply(Move::MoveCrosshair { to: data::HOT });
    s.set_slab(8.0, SlabMode::Max);
    s.base.look.invert = true;
    let second = open(&mut p, 3002, "Cine");
    scene(&mut p, second).time.as_mut().unwrap().go(2);
    until(&mut p, "the phase", settled);
    let before = (
        normals(scene(&mut p, first)),
        scene(&mut p, first).save(),
        scene(&mut p, second).save(),
    );
    let saved = app(&mut p).features.mpr.save();
    // Nothing about the patient is kept with the windows.
    assert!(!saved.to_string().contains("Example"));
    drop(p);

    let mut p = testing::start(folder.path().join("library"), Vec::new());
    until(&mut p, "the library", |a| a.library_open());
    app(&mut p).with_features(|features, cx| features.mpr.restore(&saved, cx));
    for tab in [first, second] {
        let tab = FeatureTab(Kind::Mpr, tab);
        app(&mut p).request(Request::Show(tab));
    }
    until(&mut p, "all windows", |a| {
        let mpr = &a.features.mpr;
        let fused = mpr.window(first).unwrap().scene();
        settled(a) && fused.is_some_and(|s| s.over.is_some())
    });
    let s = scene(&mut p, first);
    for (a, b) in normals(s).iter().zip(before.0) {
        assert!(far(*a, b) < 1e-9);
    }
    assert!(far(crosshair(s), data::HOT) < 1e-6);
    let over = s.over.as_ref().unwrap();
    assert!(over.fusion.notice().is_some());
    assert_eq!(over.opacity, 0.3);
    assert!(s.base.look.invert);
    assert_eq!(s.planes.get().slab(View::Axial), (8.0, SlabMode::Max));
    let time = scene(&mut p, second).time.as_ref().unwrap();
    assert_eq!(time.store.current(), 2);
    drop(before.1);
    drop(before.2);
}

// With an adapter

fn gfx(p: &mut Program, pace: Pace) -> Option<MutexGuard<'static, ()>> {
    let (guard, gfx) = adapter(p, pace)?;
    let mpr = &mut app(p).features.mpr;
    (mpr.gfx, mpr.has_gpu) = (Some(gfx), true);
    Some(guard)
}

/// Also for the curved windows.
pub fn adapter(p: &Program, pace: Pace) -> Option<(MutexGuard<'static, ()>, Arc<Gfx>)> {
    let guard = crate::tasks::lock(&testing::GPU);
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let options = wgpu::RequestAdapterOptions::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&options)) else {
        assert!(
            std::env::var_os("VIEWER_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "VIEWER_REQUIRE_GPU=1, but there is no adapter"
        );
        eprintln!("SKIPPED: no adapter on this machine");
        return None;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let ctx = p.ctx.clone();
    let wake = Arc::new(move || ctx.request_repaint_of(ViewportId::ROOT));
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let gfx = Gfx::new(&device, &queue, format, pace, wake).unwrap();
    Some((guard, gfx))
}

/// Everything is a draft first, and full pictures come in many strips.
const SLOW: Pace = Pace {
    at_once: 1 << 19,
    piece: 1 << 18,
};

/// Every view against the reference, as shares of the pixels that differ.
fn compare(p: &mut Program, tab: u32) {
    let gfx = app(p).features.mpr.gfx.clone().unwrap();
    let s = scene(p, tab);
    let looks = s.looks().unwrap();
    for expected in s.expected().unwrap() {
        let size = [expected.place[2], expected.place[3]];
        let picture = &s.pictures[expected.view as usize];
        let images = picture.images().unwrap();
        let tables = looks.tables(|i, opacity| gfx.clut(i, opacity));
        let params = display(images, size, &looks, |i, o| tables.get(i, o)).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let shown = headless::render(&gfx.device, &gfx.queue, &params, size, format).unwrap();
        let (mut edges, mut bright) = (0, 0);
        for (shown, wanted) in shown.chunks(4).zip(&expected.pixels) {
            let near = |(s, w): (&u8, &f64)| (f64::from(*s) - w * 255.0).abs() <= 1.5;
            edges += usize::from(!shown.iter().zip(wanted).all(near));
            bright += usize::from(shown[0] > 40);
        }
        let all = expected.pixels.len();
        println!("{:?}: {edges} of {all} pixels differ", expected.view);
        assert!(edges * 5000 <= all, "{:?}: {edges} of {all}", expected.view);
        assert!(bright > 100, "{:?} is black", expected.view);
    }
}

#[test]
fn a_drag_never_leaves_a_draft() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, SLOW) else {
        return;
    };
    let tab = open(&mut p, 3000, "Straight");
    compare(&mut p, tab);
    let s = scene(&mut p, tab);
    s.set_slab(20.0, SlabMode::Max);
    s.apply(Move::RotateLines {
        view: View::Axial,
        radians: 0.3,
        only: None,
    });
    p.step();
    let mark = |p: &mut Program| p.query_all_by_label_contains("Draft: may miss").count();
    assert_eq!(mark(&mut p), 3);
    let s = scene(&mut p, tab);
    let from = at(s, View::Axial, s.planes.output(View::Axial).crosshair);
    let press = |p: &mut Program, pos, pressed| {
        p.event(eframe::egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    };
    p.hover_at(from);
    press(&mut p, from, true);
    for i in 1..=12 {
        let to = from + vec2(4.0, 3.0) * i as f32;
        p.hover_at(to);
        p.step();
        let s = scene(&mut p, tab);
        for view in View::ALL {
            // Never of another place than the lines on it.
            let shown = s.pictures[view as usize].wanted().unwrap();
            let out = s.planes.output(view);
            assert_eq!(shown.layers[0].plane.geometry, out.plane);
        }
    }
    assert!(mark(&mut p) > 0);
    // The button is still down, but nothing moves.
    until(&mut p, "full pictures", settled);
    assert_eq!(mark(&mut p), 0);
    compare(&mut p, tab);
    press(&mut p, from + vec2(48.0, 36.0), false);
    until(&mut p, "full pictures", settled);
    assert_eq!(mark(&mut p), 0);

    // Only what changed is computed again.
    let numbers = |p: &mut Program| {
        let s = scene(p, tab);
        View::ALL.map(|v| s.pictures[v as usize].number())
    };
    let before = numbers(&mut p);
    let s = scene(&mut p, tab);
    s.base.look.window.width *= 2.0;
    p.step();
    assert_eq!(numbers(&mut p), before);
    scene(&mut p, tab).apply(Move::Scroll {
        view: View::Axial,
        steps: 2.0,
    });
    p.step();
    let after = numbers(&mut p);
    assert_ne!(after[0], before[0]);
    assert_eq!(after[1..], before[1..]);
}

#[test]
fn pictures_equal_the_reference() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, SLOW) else {
        return;
    };
    let tab = open(&mut p, 3000, "Tilted");
    let s = scene(&mut p, tab);
    s.apply(Move::RotateLines {
        view: View::Sagittal,
        radians: 0.6,
        only: None,
    });
    for (thickness, mode) in [
        (0.0, SlabMode::Mean),
        (15.0, SlabMode::Mean),
        (15.0, SlabMode::Min),
    ] {
        let s = scene(&mut p, tab);
        s.set_slab(thickness, mode);
        s.base.look.invert ^= true;
        p.step();
        until(&mut p, "full pictures", settled);
        compare(&mut p, tab);
    }
    close(&mut p, tab);
    let tab = fuse(&mut p, "PET");
    scene(&mut p, tab).set_slab(10.0, SlabMode::Max);
    p.step();
    until(&mut p, "full pictures", settled);
    compare(&mut p, tab);
}

#[test]
fn a_full_adapter_closes_nothing_and_offers_less() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let empty = memory::used();
    // The volume has 100 x 100 x 59 values of four bytes.
    memory::set_budget(Some(empty + 1_500_000));
    let tab = open(&mut p, 3000, "Straight");
    assert!(p.query_by_label_contains("MB of graphics memory").is_some());
    assert!(app(&mut p).features.mpr.window(tab).is_some());
    memory::set_budget(Some(empty + 12_000_000));
    let other = {
        p.get_by_label("Use half the resolution").click();
        p.step();
        until(&mut p, "the coarser volume", settled);
        tab
    };
    let s = scene(&mut p, other);
    assert_eq!((s.detail, s.gpu_error()), (Detail::Coarser, None));
    assert!(s.marks(View::Axial).iter().any(|m| m == "Half resolution"));
    p.step();
    p.step();
    assert!(
        p.query_by_label_contains("half the resolution, because")
            .is_some()
    );

    // Closed while the volume is on its way, everything comes back.
    memory::set_budget(None);
    close(&mut p, tab);
    let series = series(&mut p, 3000, "Straight");
    for steps in [3, 10, 30] {
        let tab = start(&mut p, Command::OpenSeries(series));
        for _ in 0..steps {
            p.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        close(&mut p, tab);
    }
    let started = std::time::Instant::now();
    while memory::used() > empty {
        assert!(started.elapsed() < Duration::from_secs(20));
        // The adapter may still draw with what was closed.
        p.step();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_lost_device_is_handed_to_the_program() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, SLOW) else {
        return;
    };
    let tab = open(&mut p, 3000, "Straight");
    assert!(!window(&mut p, tab).lost_device());
    app(&mut p)
        .features
        .mpr
        .gfx
        .as_ref()
        .unwrap()
        .device
        .destroy();
    scene(&mut p, tab).set_slab(20.0, SlabMode::Max);
    until(&mut p, "the loss", |a| {
        a.features.mpr.window(tab).unwrap().lost_device()
    });
    assert!(p.query_by_label_contains("cannot be").is_some());
}

#[test]
fn other_windows_get_the_volumes_of_whole_series() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let series = series(&mut p, 3000, "Straight");
    let loaded = app(&mut p).features.mpr.loaded();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].series, series);
    let shown = scene(&mut p, tab).base.volume.clone().unwrap();
    assert!(Arc::ptr_eq(&loaded[0].volume, &shown));
    let bytes = size_of_val(&*shown.volume().voxels) as u64;
    assert_eq!(app(&mut p).features.mpr.bytes(), bytes);
    // A part of a series is not the series.
    scene(&mut p, tab).note = Some("Only one stack".into());
    assert!(app(&mut p).features.mpr.loaded().is_empty());
}

#[test]
fn a_position_that_is_not_in_the_volume_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let show = |p: &mut Program, series, to| {
        start(p, Command::ShowPosition(series, to));
        p.step();
    };
    let tab = open(&mut p, 3000, "Straight");
    let id = series(&mut p, 3000, "Straight");
    let grid = *scene(&mut p, tab).planes.get().grid();
    // The outer half of the first slice is inside, and its centre is the nearest there is.
    show(&mut p, id, grid.to_patient([10.0, 20.0, -0.4]));
    let edge = grid.to_patient([10.0, 20.0, 0.0]);
    let there = crosshair(scene(&mut p, tab));
    assert!(far(there, edge) < 1e-9, "{there:?}, {edge:?}");
    let last = f64::from(grid.dims()[2]);
    for outside in [[10.0, 20.0, -0.6], [-3.0, 20.0, 5.0], [10.0, 20.0, last]] {
        show(&mut p, id, grid.to_patient(outside));
        assert_eq!(crosshair(scene(&mut p, tab)), there, "{outside:?}");
    }
    close(&mut p, tab);

    // Two frames of reference, laid over each other because the user said so.
    let tab = fuse(&mut p, "PET moved");
    p.get_by_label("Fuse anyway").click();
    p.step();
    p.step();
    let before = crosshair(scene(&mut p, tab));
    let moved = series(&mut p, 3001, "PET moved");
    show(&mut p, moved, data::HOT);
    assert_eq!(crosshair(scene(&mut p, tab)), before);
    // The base is known all the same.
    let ct = series(&mut p, 3001, "CT");
    show(&mut p, ct, data::HOT);
    assert!(far(crosshair(scene(&mut p, tab)), data::HOT) < 1e-6);
}

/// The drawn length of every ruler, on the plane that is under it, is what its label says.
fn check_rulers(p: &mut Program, tab: u32, scale: f32, what: &str) {
    p.run_steps(2);
    for view in View::ALL {
        let s = scene(p, tab);
        let Some(place) = s.places.iter().find(|p| p.0 == view).map(|p| p.1) else {
            continue;
        };
        let out = s.planes.output(view);
        let [x, y, w, h] = place.map(|n| n as f32 / scale);
        let rect = eframe::egui::Rect::from_min_size(pos2(x, y), vec2(w, h));
        let rulers = testing::rulers(p, rect);
        assert_eq!(rulers.len(), 2, "{what}, {view:?}: {rulers:?}");
        let mut upright = 0;
        for (ends, label) in rulers {
            let [a, b] = ends.map(|end| {
                let d = (end - rect.min) * scale;
                out.plane.pixel_to_patient(f64::from(d.x), f64::from(d.y))
            });
            let mm = far(a, b);
            println!(
                "{what}, {view:?}: {:.2} pixels, {mm:.3} mm, label {label} mm",
                ends[0].distance(ends[1]) * scale
            );
            // As much as a coordinate can be off as an `f32`.
            assert!(
                (mm / label - 1.0).abs() < 2e-3,
                "{what}, {view:?}: {mm} and {label}"
            );
            assert!(
                ends.iter().all(|e| rect.contains(*e)),
                "{what}, {view:?}: cut off"
            );
            upright += u32::from(ends[0].x == ends[1].x);
        }
        assert_eq!(upright, 1);
    }
}

#[test]
fn rulers_are_as_long_as_their_labels_say() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    for (size, scale) in [
        ([1000.0, 700.0], 1.0),
        ([1920.0, 1080.0], 1.0),
        ([1000.0, 700.0], 2.0),
    ] {
        p.set_pixels_per_point(scale);
        p.run_steps(2);
        p.set_size(vec2(size[0], size[1]));
        p.run_steps(4);
        check_rulers(&mut p, tab, scale, "at the start");
        for factor in [0.05, 7.0, 11.0, 13.0] {
            for view in View::ALL {
                let s = scene(&mut p, tab);
                let anchor = s.planes.output(view).crosshair;
                s.apply(Move::Zoom {
                    view,
                    factor,
                    anchor,
                });
            }
            check_rulers(&mut p, tab, scale, "zoomed");
        }
        scene(&mut p, tab).apply(Move::Reset);
        for view in View::ALL {
            scene(&mut p, tab).apply(Move::RotateLines {
                view,
                radians: 0.4,
                only: None,
            });
        }
        check_rulers(&mut p, tab, scale, "turned");
        scene(&mut p, tab).apply(Move::Reset);
    }
}

#[test]
fn a_name_is_left_out_only_when_the_user_wants_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let hide = |p: &mut Program, on: bool| {
        app(p).with_features(|_, cx| cx.settings.viewer.hide_identity = on);
    };
    let written = |p: &mut Program, view: View| {
        p.run_steps(3);
        let s = scene(p, tab);
        let place = s.places.iter().find(|p| p.0 == view).unwrap().1;
        let [x, y, w, h] = place.map(|n| n as f32);
        let rect = eframe::egui::Rect::from_min_size(pos2(x, y), vec2(w, h));
        let texts: Vec<String> = testing::texts(p, rect);
        let name = texts.iter().any(|t| t.starts_with("Example"));
        let letters = scene(p, tab).planes.output(view).labels;
        let letters = [letters.left, letters.right, letters.top, letters.bottom];
        assert!(
            letters.iter().all(|l| texts.contains(l)),
            "{letters:?} {texts:?}"
        );
        name
    };
    for width in [520.0, 1000.0] {
        p.set_size(vec2(width, 700.0));
        for view in View::ALL {
            hide(&mut p, false);
            assert!(written(&mut p, view), "{view:?} at {width}");
            hide(&mut p, true);
            assert!(!written(&mut p, view), "{view:?} at {width}");
        }
        hide(&mut p, false);
        tool(&mut p, "Text on images");
        assert!(!written(&mut p, View::Axial));
        tool(&mut p, "Text on images");
        p.key_press(Key::Escape);
    }
}

/// A key that the user has given to a function works here, and its old one does nothing.
#[test]
fn keys_of_the_user_work_here() {
    use crate::keys::{self, Chord};
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let mut settings = keys::Settings::default();
    let key = Chord::parse("Shift+Q").unwrap();
    settings.set(keys::action("mpr.invert").unwrap(), &[key]);
    keys::use_settings(&settings);
    let mut after = |modifiers, key| {
        p.key_press_modifiers(modifiers, key);
        p.run_steps(2);
        scene(&mut p, tab).base.look.invert
    };
    let first = after(Modifiers::NONE, Key::I);
    assert_eq!(after(Modifiers::NONE, Key::Q), first);
    assert_eq!(after(Modifiers::SHIFT, Key::Q), !first);
    keys::use_settings(&keys::Settings::default());
    assert_eq!(after(Modifiers::NONE, Key::I), first);
}

#[test]
fn a_click_on_the_text_of_a_view_offers_what_it_says() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    p.run_steps(2);
    let mode = "Mode of the slab";
    assert!(p.query_by_label(mode).is_none());
    p.get_by_label("Thickness of the coronal view").click();
    p.run_steps(3);
    p.get_by_label(mode);
    assert_eq!(scene(&mut p, tab).active, View::Coronal);
    p.get_by_label("Window and colours of the axial view")
        .click();
    p.run_steps(3);
    assert!(p.query_by_label(mode).is_none());
    assert_eq!(scene(&mut p, tab).active, View::Axial);
}

#[test]
fn the_word_about_a_movie_goes_by_itself_and_a_fault_stays() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    for (said, stays) in [
        (Ok(save::MOVIE_SAVED.to_owned()), false),
        (Err("The movie is not saved.".to_owned()), true),
    ] {
        scene(&mut p, tab).saving.said = Some(said);
        p.step();
        assert!(scene(&mut p, tab).saving.said.is_some());
        let since = p.ctx.input(|i| i.time);
        while p.ctx.input(|i| i.time) < since + 9.0 {
            p.step();
        }
        p.step();
        assert_eq!(scene(&mut p, tab).saving.said.is_some(), stays);
    }
}
