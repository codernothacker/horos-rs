//! The program with windows for curved reformation, without a screen. The curved pictures are
//! computed on the CPU here, too, so nothing is skipped.

use super::curve::{Curve, Length, On};
use super::*;
use crate::app::App;
use crate::testing::{self, Program, app, choose, drag, make_test_data, tool, until, wheel};
use eframe::egui::{Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::kittest::Queryable;
use make_test_data::cpr as data;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use viewer_mpr::{SeriesVolume, View};
use viewer_types::Vec3;

/// One at a time: the pictures take all processors, and tests of other windows measure time.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    crate::tasks::lock(&ONE)
}

fn program(folder: &Path) -> Program {
    testing::with_data(folder, data::STUDIES, data::make)
}

fn series(p: &mut Program, description: &str) -> SeriesId {
    let found = app(p).with_features(|_, cx| {
        let library = cx.services.library;
        let uid = "2.25.301794261948172.5000";
        let study = library.studies_by_study_instance_uid(uid).unwrap()[0].id;
        let all = library.series(study).unwrap();
        let of = all.iter().find(|s| s.description == description);
        of.map(|s| s.id)
    });
    found.flatten().expect("the series is in the library")
}

fn settled(a: &App) -> bool {
    a.features.cpr.settled()
}

fn open(p: &mut Program, description: &str) -> u32 {
    let series = series(p, description);
    app(p).request(Request::To(FeatureKind::Cpr, Command::OpenSeries(series)));
    p.step();
    until(p, "the window", settled);
    p.step();
    app(p).features.cpr.last
}

fn window(p: &mut Program, tab: u32) -> &mut Window {
    app(p).features.cpr.window_mut(tab).expect("the window")
}

fn curve(p: &mut Program, tab: u32) -> &mut Curve {
    &mut window(p, tab).curve
}

fn volume(p: &mut Program, tab: u32) -> Arc<SeriesVolume> {
    let scene = window(p, tab).scene().expect("a volume");
    scene.base.volume.clone().expect("a volume")
}

/// With a path through the tube, and its picture on the screen.
fn with_path(p: &mut Program) -> u32 {
    let tab = open(p, "Curved tube");
    assert!(curve(p, tab).replace(&data::path()));
    p.step();
    until(p, "the picture", settled);
    p.step();
    tab
}

/// Where a place of a plane is in the window. Pixels are points here.
fn on_plane(p: &mut Program, tab: u32, view: View, point: Vec3) -> Pos2 {
    let scene = window(p, tab).scene().unwrap();
    let place = scene.places.iter().find(|p| p.0 == view).unwrap().1;
    let out = scene.planes.output(view);
    let (c, r, off) = out.plane.patient_to_pixel(point);
    assert!(off.abs() < 1.0, "{off} mm beside the plane");
    let place = place.map(|n| n as f32);
    pos2(place[0] + c as f32 + 0.5, place[1] + r as f32 + 0.5)
}

fn on_curved(p: &mut Program, tab: u32, place: [f64; 2]) -> Pos2 {
    curve(p, tab).map().expect("a curved view").point(place)
}

fn click(p: &mut Program, at: Pos2) {
    p.hover_at(at);
    p.step();
    for pressed in [true, false] {
        p.event(eframe::egui::Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    }
    // Else the next one would be a double click.
    for _ in 0..30 {
        p.step();
    }
}

fn far(a: Vec3, b: Vec3) -> f64 {
    let d: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    d.sqrt()
}

fn near(what: &str, value: f64, wanted: f64) {
    println!("{what}: {value:.4} mm, wanted {wanted:.4} mm");
    assert!(
        (value / wanted - 1.0).abs() < 0.01,
        "{what}: {value}, {wanted}"
    );
}

#[test]
fn points_are_set_moved_put_between_and_removed() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, "Curved tube");
    assert!(
        p.query_by_label_contains("Click along a vessel in the planes")
            .is_some()
    );
    let start = window(&mut p, tab).scene().unwrap();
    let z = start.planes.get().crosshair()[2];
    let places = [[-30.0, 0.0, z], [0.0, 20.0, z], [30.0, 0.0, z]];
    for (i, at) in places.into_iter().enumerate() {
        let at = on_plane(&mut p, tab, View::Axial, at);
        click(&mut p, at);
        assert_eq!(curve(&mut p, tab).points().len(), i + 1);
    }
    let points = curve(&mut p, tab).points().to_vec();
    for (a, b) in points.iter().zip(places) {
        assert!(far(*a, b) < 0.5, "{a:?} {b:?}");
    }
    until(&mut p, "the picture", settled);
    p.step();
    let length = curve(&mut p, tab).length_mm();
    assert!(
        p.query_by_label(&format!(
            "{} along the centreline",
            crate::length::short(length)
        ))
        .is_some()
    );
    // The crosshair is where the last point was set.
    let scene = window(&mut p, tab).scene().unwrap();
    assert!(far(scene.planes.get().crosshair(), points[2]) < 1e-6);

    // Moving is one step to undo, and the picture follows.
    let from = on_plane(&mut p, tab, View::Axial, points[1]);
    drag(&mut p, PointerButton::Primary, from, vec2(0.0, 25.0));
    let moved = curve(&mut p, tab).points()[1];
    assert!(moved[1] > points[1][1] + 5.0, "{moved:?}");
    assert!((moved[0] - points[1][0]).abs() < 1e-6);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.step();
    assert_eq!(curve(&mut p, tab).points(), points);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Y);
    p.step();
    assert_eq!(curve(&mut p, tab).points()[1], moved);
    tool(&mut p, "Undo the change of the path (Ctrl+Z)");
    assert_eq!(curve(&mut p, tab).points(), points);

    // A click on the path puts a point on it, between its neighbours.
    let arc = {
        let path = curve(&mut p, tab).path.clone().unwrap();
        path.arc_of_point(1).unwrap() / 2.0
    };
    let on_path = curve(&mut p, tab).path.as_ref().unwrap().at(arc).point;
    let at = on_plane(&mut p, tab, View::Axial, on_path);
    click(&mut p, at);
    let now = curve(&mut p, tab).points().to_vec();
    assert_eq!(now.len(), 4);
    assert!(far(now[1], on_path) < 1.0 && now[2] == points[1]);
    assert_eq!(curve(&mut p, tab).selected, Some(1));
    p.key_press(Key::Delete);
    p.step();
    assert_eq!(curve(&mut p, tab).points(), points);

    // In another slice the old points cannot be taken, so a new one is set above one.
    let above = on_plane(&mut p, tab, View::Axial, points[0]);
    p.hover_at(above);
    wheel(&mut p, 8.0, Modifiers::NONE);
    let crosshair = window(&mut p, tab)
        .scene()
        .unwrap()
        .planes
        .get()
        .crosshair();
    assert!((crosshair[2] - z).abs() > 5.0, "{crosshair:?}");
    click(&mut p, above);
    assert_eq!(curve(&mut p, tab).points().len(), 4);

    choose(&mut p, "Points of the path", "Remove point 4");
    assert_eq!(curve(&mut p, tab).points(), points);
    p.get_by_label("Reverse").click();
    p.step();
    p.step();
    assert_eq!(curve(&mut p, tab).points()[0], points[2]);
    p.get_by_label("Clear path").click();
    p.step();
    p.step();
    assert!(curve(&mut p, tab).points().is_empty());
    assert!(curve(&mut p, tab).curved.made.is_none());
    // The menu is still open, and may lie over the button.
    p.key_press(Key::Escape);
    p.run_steps(3);
    p.get_by_label("Close curved MPR").click();
    p.step();
    p.step();
    assert!(app(&mut p).features.cpr.window(tab).is_none());
}

/// Both values from the grey of the picture, at half of the height of its edges.
#[test]
fn length_and_diameter_of_the_tube_in_the_picture() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    let half = f64::from(data::FULL + data::AROUND) / 2.0;
    let whole = data::length() + 2.0 * data::BEYOND;
    near("path", curve(&mut p, tab).length_mm(), whole);
    for turn in [0.0, 0.8, -2.0] {
        curve(&mut p, tab).shape.turn = turn;
        p.step();
        until(&mut p, "the picture", settled);
        let made = curve(&mut p, tab).curved.made.as_ref().unwrap();
        assert!(!made.draft);
        let [columns, rows] = made.sheet.size.map(|n| n as usize);
        let value = |c: usize, r: usize| f64::from(made.values[r * columns + c]);
        let middle = made.sheet.pixel_of([0.0, 0.0])[0].round() as usize;
        let down: Vec<f64> = (0..rows).map(|r| value(middle, r)).collect();
        let length = between_edges(&down, half).unwrap() * made.sheet.pixel;
        near("tube, along the centreline", length, data::length());
        for along in [20.0, 63.0, 110.0] {
            let row = made.sheet.pixel_of([0.0, data::BEYOND + along])[1].round() as usize;
            let across: Vec<f64> = (0..columns).map(|c| value(c, row)).collect();
            let lumen = between_edges(&across, half).unwrap() * made.sheet.pixel;
            // The voxels limit this: up to 1.2 percent, in windows of every height.
            let off = (lumen - data::LUMEN).abs();
            assert!(off < 0.15, "tube, across: {lumen}");
        }
    }
    // A cross section, through the volume itself.
    let volume = volume(&mut p, tab);
    let c = curve(&mut p, tab);
    c.arc = 70.0;
    let section = c.section(1, [401, 401]).unwrap();
    let step = c.field_mm / 401.0;
    for down in [false, true] {
        let line: Vec<f64> = (0..401)
            .map(|i| {
                let i = f64::from(i);
                let (c, r) = if down { (200.0, i) } else { (i, 200.0) };
                let point = section.plane.pixel_to_patient(c, r);
                volume.sample(point).map_or(-1000.0, |s| s.value)
            })
            .collect();
        let lumen = between_edges(&line, half).unwrap() * step;
        near("tube, in the cross section", lumen, data::LUMEN);
    }
}

#[test]
fn only_true_lengths_are_measured() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    curve(&mut p, tab).tool = Tool::Measure;
    let end = data::BEYOND + data::length();
    let measure = |p: &mut Program, from: [f64; 2], to: [f64; 2]| {
        let (a, b) = (on_curved(p, tab, from), on_curved(p, tab, to));
        drag(p, PointerButton::Primary, a, b - a);
        p.step();
        let c = curve(p, tab);
        let last = c.measures.last().and_then(|m| c.length_of(m));
        (c.measures.len(), last, c.not_measured)
    };
    let (count, length, why) = measure(&mut p, [0.0, data::BEYOND], [0.4, end]);
    assert_eq!((count, why), (1, None));
    let Some(Length::True { mm, what }) = length else {
        panic!("{length:?}");
    };
    assert!((mm - data::length()).abs() < 0.8, "{mm}");
    assert!(what == "along the centreline", "{what}");

    let (count, length, why) = measure(&mut p, [-6.0, 60.0], [6.0, 60.3]);
    assert_eq!((count, why), (2, None));
    let Some(Length::True { mm, what }) = length else {
        panic!("{length:?}");
    };
    assert!((mm - data::LUMEN).abs() < 0.8, "{mm}");
    assert!(what == "across", "{what}");

    // Oblique across the bend.
    let (count, _, why) = measure(&mut p, [-15.0, 40.0], [15.0, 90.0]);
    assert_eq!(count, 2);
    assert!(why.unwrap().contains("a bend stretches"));
    assert!(p.query_by_label(why.unwrap()).is_some());

    // In the stretched view a row is no diameter, and the lines of the other view are gone.
    tool(&mut p, "Stretched");
    until(&mut p, "the picture", settled);
    p.step();
    let c = curve(&mut p, tab);
    assert_eq!(c.measures.iter().filter(|m| c.is_shown(m)).count(), 0);
    let made = c.curved.made.as_ref().unwrap();
    let far_side = made.sheet.size[1] as f64 * made.sheet.pixel - 25.0;
    let (count, length, _) = measure(&mut p, [-10.0, 20.0], [8.0, 20.0]);
    assert_eq!(count, 3);
    assert!(length.unwrap().text().contains("no diameter"));
    let (count, _, why) = measure(&mut p, [-20.0, 5.0], [20.0, far_side]);
    assert_eq!(count, 3);
    assert!(why.unwrap().contains("use a cross section"));

    // In a cross section every line is true.
    let [left, top, width, height] = curve(&mut p, tab).cross_places[1].unwrap();
    let center = pos2((left + width / 2) as f32, (top + height / 2) as f32);
    let shorter = width.min(height) as f32;
    let by = vec2(shorter * 0.3, shorter * 0.2);
    drag(&mut p, PointerButton::Primary, center - by / 2.0, by);
    let c = curve(&mut p, tab);
    let m = c.measures.last().unwrap();
    assert!(matches!(m.on, On::Cross { .. }));
    let Some(Length::True { mm, .. }) = c.length_of(m) else {
        panic!("not true");
    };
    let wanted = f64::from(by.length() / shorter) * c.field_mm;
    assert!((mm - wanted).abs() < 0.4, "{mm} {wanted}");

    // Another path: nothing of this is true any more, and nothing is listed.
    curve(&mut p, tab).delete(5);
    p.step();
    let list = |p: &mut Program| {
        testing::open_menu(p, "Measured lengths");
        p.run_steps(4);
        let count = p.query_all_by_label("Remove this length").count();
        p.key_press(Key::Escape);
        p.run_steps(3);
        count
    };
    assert_eq!(list(&mut p), 0);
    curve(&mut p, tab).undo();
    p.step();
    p.step();
    assert!(list(&mut p) > 0);
}

#[test]
fn a_position_is_shown_by_all_views() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    let crosshair = |p: &mut Program| {
        let scene = window(p, tab).scene().unwrap();
        scene.planes.get().crosshair()
    };
    // From the curved view to the planes, also beside the path.
    for beside in [0.0, 9.0] {
        let at = on_curved(&mut p, tab, [beside, 50.0]);
        click(&mut p, at);
        let c = curve(&mut p, tab);
        assert!((c.arc - 50.0).abs() < 0.5, "{}", c.arc);
        let view = c.curved.made.as_ref().unwrap().geometry.view();
        let sheet = c.curved.made.as_ref().unwrap().sheet;
        let point = view.to_patient(sheet.pixel_of([beside, c.arc])).unwrap();
        let there = crosshair(&mut p);
        assert!(far(there, point) < 0.6, "{there:?} {point:?}");
    }
    // The wheel follows the path.
    let at = on_curved(&mut p, tab, [20.0, 50.0]);
    let before = curve(&mut p, tab).arc;
    p.hover_at(at);
    wheel(&mut p, -5.0, Modifiers::NONE);
    let now = curve(&mut p, tab).arc;
    assert!((now - before - 5.0).abs() < 1e-6, "{before} {now}");
    let path = curve(&mut p, tab).path.clone().unwrap();
    assert!(far(crosshair(&mut p), path.at(now).point) < 1e-6);
    // And from the planes to the curved view.
    let to = path.at(100.0).point;
    let scene = window(&mut p, tab).planes.scene_mut().unwrap();
    scene.apply(viewer_mpr::Command::MoveCrosshair { to });
    p.step();
    assert!((curve(&mut p, tab).arc - 100.0).abs() < 1e-3);
    // The cross sections are as far apart as is asked for, and end with the path.
    let c = curve(&mut p, tab);
    c.apart_mm = 8.0;
    let [a, b, last] = c.sections().map(Option::unwrap);
    assert!((b - a - 8.0).abs() < 1e-9 && (last - b - 8.0).abs() < 1e-9);
    let end = c.length_mm();
    let scene = window(&mut p, tab).planes.scene_mut().unwrap();
    let to = path.at(end).point;
    scene.apply(viewer_mpr::Command::MoveCrosshair { to });
    p.step();
    p.step();
    assert_eq!(curve(&mut p, tab).sections()[2], None);
}

#[test]
fn late_pictures_are_dropped_and_drafts_replaced() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    let c = curve(&mut p, tab);
    c.shape.slab.thickness = 40.0;
    c.shape.width_mm = 120.0;
    let mut numbers = std::collections::BTreeSet::new();
    let mut turned = 0.0;
    for i in 0..25 {
        turned = f64::from(i) * 0.05;
        curve(&mut p, tab).shape.turn = turned;
        p.step();
        let made = curve(&mut p, tab).curved.made.as_ref().unwrap();
        // A picture is always described by its own geometry.
        assert_eq!(made.geometry.sheet(), made.sheet);
        numbers.insert(made.number);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    until(&mut p, "the full picture", settled);
    let made = curve(&mut p, tab).curved.made.as_ref().unwrap();
    assert_eq!(made.order.shape.turn, turned);
    assert!(
        !made.draft
            && !made.order.is_like(&{
                let mut other = made.order.clone();
                other.shape.kind = Kind::Stretched;
                other
            })
    );

    // Two different paths at once: the first is never shown.
    let mut points = data::path();
    let first = {
        points[6][0] += 3.0;
        curve(&mut p, tab).replace(&points);
        p.step();
        curve(&mut p, tab).path.clone().unwrap()
    };
    points[6][0] -= 6.0;
    curve(&mut p, tab).replace(&points);
    p.step();
    until(&mut p, "the picture", settled);
    let c = curve(&mut p, tab);
    let shown = &c.curved.made.as_ref().unwrap().order.path;
    assert!(Arc::ptr_eq(shown, c.path.as_ref().unwrap()));
    assert!(!Arc::ptr_eq(shown, &first));

    // Without a path there is nothing to come late.
    c.shape.turn = 0.1;
    p.step();
    curve(&mut p, tab).clear();
    p.step();
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        p.step();
    }
    assert!(curve(&mut p, tab).curved.made.is_none());
}

/// A hidden tab takes no time of the processor.
#[test]
fn work_stops_while_the_tab_is_hidden() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    let volume = volume(&mut p, tab);
    let ctx = p.ctx.clone();
    let c = curve(&mut p, tab);
    c.shape.slab.thickness = 60.0;
    c.shape.width_mm = 200.0;
    c.shape.turn = 0.3;
    p.step();
    assert!(curve(&mut p, tab).curved.is_running());
    let ends = [data::middle(4.0), data::middle(data::length() - 4.0)];
    // On a busy computer the search can be over before the tab is hidden.
    for _ in 0..20 {
        curve(&mut p, tab).start_search(&volume, ends, &ctx);
        app(&mut p).show_studies();
        for _ in 0..4 {
            p.step();
        }
        if curve(&mut p, tab).search.is_some() {
            break;
        }
        app(&mut p).request(Request::Show(FeatureTab(FeatureKind::Cpr, tab)));
        p.step();
        p.step();
    }
    let c = curve(&mut p, tab);
    assert!(!c.curved.is_running());
    // At most the question that it was about to ask, which takes long on a busy computer.
    let search = curve(&mut p, tab).search.as_ref().expect("it waits");
    let begun = std::time::Instant::now();
    let asked = loop {
        let asked = search.asked();
        std::thread::sleep(std::time::Duration::from_millis(200));
        if search.asked() == asked {
            break asked;
        }
        assert!(begun.elapsed().as_secs() < 10, "it goes on");
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(search.asked(), asked);
    let result = search.poll().is_none();
    assert!(result || asked > 0);
    // Shown again, both go on.
    app(&mut p).request(Request::Show(FeatureTab(FeatureKind::Cpr, tab)));
    p.step();
    p.step();
    if result {
        until(&mut p, "the rest", settled);
    }
}

#[test]
fn an_automatic_path_and_its_refusals() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, "Curved tube");
    p.key_press(Key::A);
    p.step();
    p.step();
    assert!(p.query_by_label_contains("Click the start").is_some());
    let ends = [data::middle(10.0), data::middle(data::length() - 10.0)];
    let mut asked = true;
    for point in ends {
        let scene = window(&mut p, tab).planes.scene_mut().unwrap();
        scene.apply(viewer_mpr::Command::MoveCrosshair { to: point });
        p.step();
        p.step();
        let at = on_plane(&mut p, tab, View::Axial, point);
        // Only two frames, to see the search at work.
        for pressed in [true, false] {
            p.event(eframe::egui::Event::PointerMoved(at));
            p.event(eframe::egui::Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            p.step();
        }
        if asked {
            assert!(curve(&mut p, tab).search_from.is_some());
            p.step();
            assert!(p.query_by_label_contains("the other end").is_some());
            for _ in 0..30 {
                p.step();
            }
        }
        asked = false;
    }
    until(&mut p, "the path", settled);
    p.step();
    p.step();
    let c = curve(&mut p, tab);
    assert_eq!(c.search_error, None);
    assert!(c.points().len() >= 2 && c.is_proposed());
    near_loose(c.length_mm(), data::length() - 20.0);
    // It stays in the middle of the tube.
    let path = c.path.clone().unwrap();
    let mut off: f64 = 0.0;
    for i in 0..=100 {
        let point = path.at(path.length().mm() * f64::from(i) / 100.0).point;
        let nearest = (0..=500)
            .map(|k| data::length() * f64::from(k) / 500.0)
            .map(|along| far(data::middle(along), point))
            .fold(f64::MAX, f64::min);
        off = off.max(nearest);
    }
    println!("automatic path: at most {off:.2} mm beside the middle");
    assert!(off < 2.0, "{off}");
    assert!(p.query_by_label_contains("Found automatically").is_some());
    // The points are like all others. Once one is moved, the path is no proposal any more.
    let c = curve(&mut p, tab);
    let to = c.points()[1].map(|v| v + 0.5);
    assert!(c.edit(viewer_cpr::Edit::Move(1, to)));
    assert!(!c.is_proposed());
    c.undo();
    c.undo();
    assert!(c.points().is_empty(), "one step to undo");

    // Its own words, in place of a path through the gap.
    let volume = {
        let tab = open(&mut p, "Interrupted tube");
        (tab, volume(&mut p, tab))
    };
    let ctx = p.ctx.clone();
    let (tab, volume) = volume;
    curve(&mut p, tab).start_search(&volume, ends, &ctx);
    until(&mut p, "the answer", settled);
    p.step();
    p.step();
    let why = curve(&mut p, tab).search_error.clone().expect("refused");
    println!("refused: {why}");
    assert!(curve(&mut p, tab).points().is_empty());
    assert!(p.query_by_label_contains(&why).is_some());

    // A search that nobody waits for any more changes nothing.
    curve(&mut p, tab).start_search(&volume, ends, &ctx);
    assert!(curve(&mut p, tab).edit(viewer_cpr::Edit::Add([0.0, 0.0, 40.0])));
    assert!(curve(&mut p, tab).search.is_none());
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        p.step();
    }
    let c = curve(&mut p, tab);
    assert_eq!((c.points().len(), c.search_error.clone()), (1, None));
}

fn near_loose(value: f64, wanted: f64) {
    println!("automatic path: {value:.3} mm, wanted {wanted:.3} mm");
    assert!((value / wanted - 1.0).abs() < 0.03, "{value} {wanted}");
}

#[test]
fn refusals_folds_and_the_edge_of_the_volume_are_shown() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    let c = curve(&mut p, tab);
    let again = *c.points().last().unwrap();
    assert!(!c.edit(viewer_cpr::Edit::Add(again)));
    p.step();
    p.step();
    let words = "Points 17 and 18 are at the same place.";
    assert!(p.query_all_by_label(words).count() > 0);

    // Wider than the bend: marked, and never without a word.
    let c = curve(&mut p, tab);
    c.shape.width_mm = 120.0;
    c.shape.turn = {
        let path = c.path.as_ref().unwrap();
        let frame = path.at(path.length().mm() / 2.0);
        let center: Vec3 = [0.0, 10.0, 45.0];
        let to: Vec3 = std::array::from_fn(|i| center[i] - frame.point[i]);
        let side = viewer_types::cross(frame.tangent, frame.normal);
        viewer_types::dot(to, side).atan2(viewer_types::dot(to, frame.normal))
    };
    p.step();
    until(&mut p, "the picture", settled);
    p.step();
    let made = curve(&mut p, tab).curved.made.as_ref().unwrap();
    assert!(!made.folded.is_empty() && made.share_outside > 0.0);
    // The fold begins at the centre of the circle.
    let row = made.sheet.pixel_of([0.0, 71.0])[1];
    let part = made
        .folded
        .iter()
        .find(|p| p.rows[0] <= row && row <= p.rows[1])
        .expect("folded in the middle");
    let edges = part.columns.map(|c| made.sheet.place([c, 0.0])[0].abs());
    let edge = edges[0].min(edges[1]);
    assert!((edge - data::RADIUS).abs() < 1.0, "{edge}");
    assert!(p.query_by_label_contains("Bend too tight").is_some());
    assert!(p.query_by_label_contains("outside the volume").is_some());
    // A picture for elsewhere has neither stripes nor colours, and does not speak of them.
    let window = window(&mut p, tab);
    let scene = window.planes.scene().unwrap();
    let marks = super::save::curved(scene, &window.curve).unwrap().marks;
    let words = marks.join("\n");
    assert!(
        !words.contains("striped") && !words.contains("Blue"),
        "{words}"
    );
    assert!(words.contains("Black parts are outside the volume, or there the path bends too much"));
}

/// The path comes back with the session, and the volume of an MPR window is used again.
#[test]
fn a_session_and_a_shared_volume() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = series(&mut p, "Curved tube");
    app(&mut p).request(Request::To(FeatureKind::Mpr, Command::OpenSeries(id)));
    p.step();
    until(&mut p, "the MPR window", |a| a.features.mpr.settled());
    let used = app(&mut p).features.mpr.bytes();
    assert!(used > 0);
    // There is no room for a second one, and none is needed.
    app(&mut p).settings_mut().mpr.memory_mb = 256.max(used.div_ceil(1 << 20));
    let tab = with_path(&mut p);
    let own = volume(&mut p, tab);
    let loaded = app(&mut p).features.mpr.loaded();
    let theirs = &loaded[0].volume;
    assert!(Arc::ptr_eq(&own.volume().voxels, &theirs.volume().voxels));
    assert_eq!(window(&mut p, tab).bytes(&loaded), 0);
    assert!(window(&mut p, tab).bytes(&[]) > 0);

    curve(&mut p, tab).shape.turn = 0.5;
    curve(&mut p, tab).arc = 33.0;
    let saved = app(&mut p).features.cpr.save();
    let text = saved.to_string();
    assert!(!text.contains("Example") && !text.contains("EX-5000"));
    let before = curve(&mut p, tab).save();
    app(&mut p).request(Request::Close(FeatureTab(FeatureKind::Cpr, tab)));
    p.step();
    p.step();
    app(&mut p).with_features(|features, cx| features.cpr.restore(&saved, cx));
    app(&mut p).request(Request::Show(FeatureTab(FeatureKind::Cpr, tab)));
    p.step();
    until(&mut p, "the restored window", settled);
    assert_eq!(curve(&mut p, tab).save(), before);
    let title = app(&mut p).features.cpr.title(tab);
    assert!(title.starts_with(NAME), "{title}");
}

#[test]
fn rulers_are_as_long_as_their_labels_say() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    p.set_size(eframe::egui::vec2(1000.0, 668.0));
    let tab = with_path(&mut p);
    let whole = |p: [u32; 4]| {
        let [x, y, w, h] = p.map(|n| n as f32);
        eframe::egui::Rect::from_min_size(pos2(x, y), eframe::egui::vec2(w, h))
    };
    for kind in [Kind::Straightened, Kind::Stretched] {
        for layout in [Layout::All, Layout::Vertical, Layout::Curved] {
            for zoom in [1.0, 6.0] {
                let c = curve(&mut p, tab);
                c.shape.kind = kind;
                c.layout = layout;
                c.zoom = zoom;
                p.run_steps(3);
                until(&mut p, "the picture", settled);
                p.run_steps(2);
                let c = curve(&mut p, tab);
                let map = c.map().expect("a curved view");
                let (rect, crosses) = (whole(c.place.unwrap()), c.cross_places);
                let found = testing::rulers(&p, rect);
                assert_eq!(found.len(), 1, "{found:?}");
                let (ends, label) = found[0];
                // The way across the sheet is a length in the patient, by the picture's own map.
                let zero = map.point([0.0, 0.0]);
                let ten = map.point([10.0, 0.0]);
                let mm = f64::from(ends[0].distance(ends[1]) / zero.distance(ten)) * 10.0;
                println!("{kind:?}, {layout:?}: {mm:.3} mm, label {label} mm");
                assert!((mm / label - 1.0).abs() < 2e-3, "{mm} and {label}");
                assert_eq!(ends[0].x == ends[1].x, map.lies);
                // No warning lies over the label.
                let boxes = p.output().shapes.iter().filter_map(|s| match &s.shape {
                    eframe::egui::Shape::Rect(r) if rect.expand(2.0).contains_rect(s.clip_rect) => {
                        Some(r.rect)
                    }
                    _ => None,
                });
                let label = if map.lies { [13.0, -6.0] } else { [18.0, -7.0] };
                let label = ends[1] + eframe::egui::vec2(label[0], label[1]);
                let mut over = boxes.filter(|b| b.width() < rect.width() - 4.0);
                assert!(!over.any(|b| b.contains(label)), "{kind:?}, {layout:?}");
                for (which, place) in crosses.into_iter().enumerate() {
                    let Some(place) = place else { continue };
                    let size = [place[2], place[3]];
                    let Some(section) = curve(&mut p, tab).section(which, size) else {
                        continue;
                    };
                    let found = testing::rulers(&p, whole(place));
                    assert_eq!(found.len(), 1, "{found:?}");
                    let (ends, label) = found[0];
                    let drawn = f64::from(ends[0].distance(ends[1]));
                    let mm = drawn * section.plane.col_spacing;
                    assert!((mm / label - 1.0).abs() < 2e-3, "{mm} and {label}");
                }
            }
        }
    }
}

#[test]
fn curved_pictures_and_cross_sections_become_images() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    let volume = volume(&mut p, tab);
    let mut last = Vec::new();
    let menu = "DICOM File";
    for entry in [
        "Add the curved view to the study",
        "Add the cross sections in sight",
    ] {
        choose(&mut p, menu, entry);
        until(&mut p, "the images", |a| {
            let window = a.features.cpr.window(tab).unwrap();
            !window.scene().unwrap().saving.is_busy()
        });
        let scene = window(&mut p, tab).scene().unwrap();
        let said = scene.saving.said.clone().unwrap();
        assert!(said.is_ok(), "{said:?}");
        let study = scene.saving.study.unwrap();
        let library = app(&mut p)
            .with_features(|_, cx| cx.services.library.clone())
            .unwrap();
        let all = library.series(study).unwrap();
        let new = all.iter().max_by_key(|s| s.id.0).unwrap();
        assert!(new.description.ends_with("(not for diagnostic use)"));
        let frames = library.frames(new.id).unwrap();
        for frame in &frames {
            let file = viewer_dicom_core::DicomFile::open(&frame.path).unwrap();
            crate::volume3d::save::is_complete(&file);
        }
        let source = viewer_engine::DicomSource::default();
        let images = frames.iter().map(|f| {
            use viewer_engine::FrameSource;
            source.decode(f, &Default::default()).unwrap()
        });
        last.push(images.collect::<Vec<_>>());
    }
    let [curved, sections] = last.as_slice() else {
        panic!("two series");
    };
    // The tube goes straight through the middle, and has no place in the patient.
    let image = &curved[0];
    assert!(image.header.geometry.is_none() && image.header.pixel_spacing.is_none());
    let viewer_types::Pixels::Gray(values) = &image.frame.pixels else {
        panic!("no values");
    };
    let [width, height] = [image.frame.width, image.frame.height];
    let middle = values[(height / 2 * width + width / 2) as usize];
    let there = data::middle(data::length() / 2.0);
    let wanted = volume.sample(there).unwrap().value;
    assert!(
        (f64::from(middle) - wanted).abs() < 5.0,
        "{middle} {wanted}"
    );

    assert_eq!(
        sections.len(),
        curve(&mut p, tab).sections().iter().flatten().count()
    );
    for image in sections {
        let plane = image.header.geometry.unwrap();
        let viewer_types::Pixels::Gray(values) = &image.frame.pixels else {
            panic!("no values");
        };
        let c = image.frame.width / 2;
        let at = plane.pixel_to_patient(c.into(), c.into());
        let wanted = volume.sample(at).unwrap().value;
        let value = f64::from(values[(c * image.frame.width + c) as usize]);
        assert!((value - wanted).abs() < 0.2, "{value} {wanted}");
    }
}

/// The adapter only has to put on the screen what is there.
#[test]
fn a_frame_without_a_change_computes_no_picture() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let pace = crate::mpr::gpu::Pace::HARDWARE;
    let Some((_guard, gfx)) = crate::mpr::tests::adapter(&p, pace) else {
        return;
    };
    let ours = &mut app(&mut p).features.cpr;
    (ours.gfx, ours.has_gpu) = (Some(gfx), true);
    let tab = with_path(&mut p);
    p.run_steps(5);
    until(&mut p, "all pictures", settled);
    let numbers = |p: &mut Program| {
        let window = window(p, tab);
        let scene = window.scene().unwrap();
        let planes = scene.places.iter();
        let planes = planes.map(|(v, _)| scene.pictures[*v as usize].number());
        let curve = &window.curve;
        let sections = curve.cross.iter().map(|c| c.number());
        let curved = curve.curved.made.as_ref().map(|m| m.number);
        let all = planes.chain(sections).chain([curved]);
        all.collect::<Vec<_>>()
    };
    let before = numbers(&mut p);
    assert_eq!(before.len(), 7);
    assert!(before.iter().all(Option::is_some), "{before:?}");
    p.run_steps(30);
    assert_eq!(numbers(&mut p), before);
    // Neither do the controls that go and come again, except where they take room.
    p.key_press(Key::J);
    p.run_steps(5);
    until(&mut p, "all pictures", settled);
    let hidden = numbers(&mut p);
    p.run_steps(30);
    assert_eq!(numbers(&mut p), hidden);
}

/// Written, opened again, and refused where it does not belong.
#[test]
fn a_path_is_kept_in_a_file() {
    use super::files::Said;
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    let file = folder.path().join("path.cprpath");
    let to = |p: &mut Program, tab, file: &Path| {
        let w = window(p, tab);
        w.files.save_to(file.into(), &w.curve, &w.planes)
    };
    let from = |p: &mut Program, tab, file: &Path| {
        let w = window(p, tab);
        w.files.open_from(file, &w.planes);
        p.step();
        until(p, "the path", settled);
        p.step();
        curve(p, tab).said.clone()
    };
    curve(&mut p, tab).shape.turn = 0.5;
    curve(&mut p, tab).apart_mm = 7.0;
    let before = curve(&mut p, tab).to_file();
    let made = curve(&mut p, tab).path.clone().unwrap();
    to(&mut p, tab, &file).unwrap();
    p.step();
    assert_eq!(
        curve(&mut p, tab).said,
        Some(Said::Fine("The path is saved.".into()))
    );
    assert!(p.query_by_label("The path is saved.").is_some());
    // Not what belongs to the patient.
    let text = std::fs::read_to_string(&file).unwrap();
    for word in ["Example", "EX-5000", "Curved tube"] {
        assert!(!text.contains(word), "{word}");
    }

    curve(&mut p, tab).clear();
    curve(&mut p, tab).shape.turn = 0.0;
    p.step();
    assert!(matches!(from(&mut p, tab, &file), Some(Said::Fine(_))));
    let c = curve(&mut p, tab);
    let again = c.to_file();
    assert!((again.turn, again.apart_mm) == (0.5, 7.0) && !c.is_proposed());
    for (a, b) in again.points.iter().zip(&before.points) {
        assert!(far(*a, *b) < 1e-9);
    }
    // The same picture: also the direction across the path is that of before.
    let now = c.path.clone().unwrap();
    for arc in [0.0, 50.0, made.length().mm()] {
        assert!(far(now.at(arc).normal, made.at(arc).normal) < 1e-6);
    }
    c.undo();
    assert!(c.points().is_empty() && c.said.is_none());

    // One that was found and that nobody has checked is still not checked.
    let unchecked = text.replace("\"unchecked\": false", "\"unchecked\": true");
    assert_ne!(unchecked, text);
    std::fs::write(&file, unchecked).unwrap();
    from(&mut p, tab, &file);
    assert!(curve(&mut p, tab).is_proposed());
    std::fs::write(&file, &text).unwrap();

    // Other images have the path of before.
    let space = volume(&mut p, tab).space().frame_of_reference_uid;
    let with = |key: &str, value: serde_json::Value| {
        let mut file: serde_json::Value = serde_json::from_str(&text).unwrap();
        file["series"] = serde_json::json!(["1.2.3"]);
        file[key] = value;
        file.to_string()
    };
    let wrong = with("series", serde_json::json!(["1.2.3"]));
    let elsewhere = with("frame_of_reference", "1.2.4".into());
    let points = curve(&mut p, tab).points().to_vec();
    for (what, contents) in [
        ("other images", elsewhere.as_bytes()),
        ("no file with a path", b"bplist00".as_slice()),
    ] {
        std::fs::write(&file, contents).unwrap();
        let Some(Said::Failed(said)) = from(&mut p, tab, &file) else {
            panic!("{what} are opened");
        };
        assert!(said.contains(what), "{said}");
        assert_eq!(curve(&mut p, tab).points(), points);
    }
    for path in [folder.path().to_owned(), folder.path().join("none")] {
        assert!(matches!(from(&mut p, tab, &path), Some(Said::Failed(_))));
    }
    // In the same space it is opened, and says that it is from another series.
    if space.is_some() {
        std::fs::write(&file, &wrong).unwrap();
        let Some(Said::Other(said)) = from(&mut p, tab, &file) else {
            panic!("it does not say that the series is another one");
        };
        assert!(said.contains("another series"), "{said}");
    }

    // Both can be found.
    testing::open_menu(&mut p, "Path File");
    assert!(p.query_by_label("Save curved path...").is_some());
    assert!(p.query_by_label("Open curved path...").is_some());
}

/// Both have a page for the paper. Only the cross sections have one scale.
#[test]
fn a_curved_view_is_never_printed_in_true_size() {
    use crate::made::To;
    use viewer_film::Scale;
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = with_path(&mut p);
    app(&mut p).settings_mut().print.true_size = true;
    let sections = curve(&mut p, tab).sections().iter().flatten().count();
    app(&mut p).request(Request::To(
        FeatureKind::Cpr,
        Command::HandOn(tab, To::Paper),
    ));
    let mut scales = Vec::new();
    for page in 0..2 {
        until(&mut p, "the pages", |a| {
            let pages = &a.features.print.pages;
            pages.len() == page + 1 && pages.values().all(|p| p.settled())
        });
        let pages = &app(&mut p).features.print.pages;
        let last = pages.values().last().unwrap();
        assert_eq!(last.trouble(), None);
        let film = last.film().unwrap();
        let all = (0..film.pages()).flat_map(|p| film.scales(p));
        scales.push(all.collect::<Vec<_>>());
        if page == 0 {
            p.run_steps(2);
            p.get_by_label_contains("no single scale");
            use egui_kittest::kittest::NodeT;
            // Nothing is offered that would do nothing, and other images keep the choice.
            assert!(p.get_by_label("True size").accesskit_node().is_disabled());
            assert!(p.query_by_label("Measurements").is_none());
            let page = app(&mut p).features.print.pages.values().last().unwrap();
            assert!(page.form.true_size);
            let window = window(&mut p, tab);
            let scene = window.planes.scene().unwrap();
            let made = super::save::sections_picture(scene, &window.curve).unwrap();
            app(&mut p).with_features(|_, cx| crate::made::hand_on(made, To::Paper, cx.services));
            p.run_steps(2);
        }
    }
    assert_eq!(scales[0], [Scale::Fitted]);
    assert_eq!(scales[1], vec![Scale::True; sections]);
    assert!(sections > 1);
}

/// The memory of this process in MB, as the system counts it.
fn process_mb() -> Option<u64> {
    let id = std::process::id().to_string();
    let mut command = match cfg!(target_os = "macos") {
        true => std::process::Command::new("top"),
        false => std::process::Command::new("ps"),
    };
    let command = match cfg!(target_os = "macos") {
        // With what the system has compressed, unlike `ps`.
        true => command.args(["-l", "1", "-stats", "mem", "-pid", &id]),
        false => command.args(["-o", "rss=", "-p", &id]),
    };
    let said = String::from_utf8(command.output().ok()?.stdout).ok()?;
    let last = said.lines().rfind(|l| !l.trim().is_empty())?.trim();
    let end = last.find(|c: char| !c.is_ascii_digit());
    let (number, unit) = last.split_at(end.unwrap_or(last.len()));
    let number: u64 = number.parse().ok()?;
    match unit.chars().next() {
        Some('G') => Some(number * 1024),
        Some('M') => Some(number),
        _ => Some(number / 1024),
    }
}

/// Nothing stays of MPR and curved MPR, however often they are opened. With `VIEWER_SLICES=300`
/// it has a series as in daily work, and also judges the memory of the whole process.
#[test]
fn opening_and_closing_many_times_keeps_no_memory() {
    let _alone = alone();
    let slices = std::env::var("VIEWER_SLICES").ok();
    let slices = slices.and_then(|n| n.parse::<u32>().ok());
    let folder = tempfile::tempdir().unwrap();
    let side = if slices.is_some() { 512 } else { 64 };
    let make = |to: &Path| make_test_data::plugins::make(to, side, slices.unwrap_or(24));
    let mut p = testing::with_data(folder.path(), 1, make);
    let adapter = crate::mpr::tests::adapter(&p, crate::mpr::gpu::Pace::HARDWARE);
    let _guard = adapter.map(|(guard, gfx)| {
        let features = &mut app(&mut p).features;
        (features.mpr.gfx, features.mpr.has_gpu) = (Some(gfx.clone()), true);
        (features.cpr.gfx, features.cpr.has_gpu) = (Some(gfx), true);
        guard
    });
    let study = app(&mut p).browser.row(0).unwrap().id;
    let series = app(&mut p).library().unwrap().series(study).unwrap()[0].id;
    let mut left = Vec::new();
    for round in 0..6 {
        for kind in [FeatureKind::Mpr, FeatureKind::Cpr] {
            app(&mut p).request(Request::To(kind, Command::OpenSeries(series)));
            p.step();
            until(&mut p, "the window", |a| {
                a.features.mpr.settled() && a.features.cpr.settled()
            });
            p.run_steps(3);
            let features = &mut app(&mut p).features;
            let (tab, volume) = if kind == FeatureKind::Mpr {
                let tab = features.mpr.last;
                let scene = features.mpr.window_mut(tab).unwrap().scene_mut().unwrap();
                (tab, scene.base.volume.clone().unwrap())
            } else {
                let tab = features.cpr.last;
                let window = features.cpr.window_mut(tab).unwrap();
                let volume = window.scene().unwrap().base.volume.clone().unwrap();
                let middle = volume.grid().center();
                let along = |z: f64| [middle[0] + z / 2.0, middle[1], middle[2] + z];
                assert!(window.curve.replace(&[along(-20.0), middle, along(20.0)]));
                p.step();
                until(&mut p, "the picture", settled);
                p.run_steps(3);
                (tab, volume)
            };
            let volume = {
                let held = volume;
                Arc::downgrade(&held)
            };
            let open = process_mb();
            app(&mut p).request(Request::Close(crate::feature::FeatureTab(kind, tab)));
            p.run_steps(3);
            // The adapter may still draw with what was closed.
            let started = std::time::Instant::now();
            while viewer_render::memory::used() > 0 && started.elapsed().as_secs() < 5 {
                p.step();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(volume.upgrade().is_none(), "{kind:?}: the volume is held");
            let (graphics, now) = (viewer_render::memory::used(), process_mb());
            println!("{round} {kind:?}: open {open:?} MB, closed {now:?} MB, graphics {graphics}");
            left.push((graphics, now));
        }
    }
    // Look-up tables and empty pictures of the adapter may stay, but never more of them.
    assert!(left[2..].iter().all(|l| l.0 <= left[1].0), "{left:?}");
    if slices.is_some()
        && let (Some(second), Some(last)) = (left[3].1, left[11].1)
    {
        assert!(last < second + 100, "{left:?}");
    }
}
