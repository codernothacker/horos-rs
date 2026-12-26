//! Lengths and points in the volume, against the places that the test data were made with.

use super::curve::Curve;
use super::draw::spot;
use super::gpu::Pace;
use super::measure::{DRAWN, End};
use super::scene::Marked;
use super::tests::{close, gfx, open, pixel_of, program, scene, series, settled};
use super::*;
use crate::app::App;
use crate::testing::make_test_data::volume3d as data;
use crate::testing::{Program, app, texts, tool, until};
use eframe::egui::{Event, Key, Modifiers, PointerButton, Rect};
use egui_kittest::kittest::{NodeT, Queryable};
use viewer_library::{SpaceMeasure, StudyId};
use viewer_render::ViewFrom;
use viewer_types::Vec3;

const CUBE: Vec3 = [-20.0, 6.0, 46.4];
/// Where the ray through the middle of the cube goes into it.
const CUBE_FRONT: Vec3 = [-20.0, -6.0, 46.4];

fn levels(center: f64, width: f64) -> viewer_types::Window {
    viewer_types::Window { center, width }
}

fn draw_as(p: &mut Program, tab: u32, window: viewer_types::Window) {
    let s = scene(p, tab);
    s.look_from(ViewFrom::Anterior);
    s.mode = Mode::Volume;
    s.curve = Curve::of(viewer_render::Preset::ALL[0], s.look.window).unwrap();
    s.curve.set_window(window);
    p.step();
    until(p, "the picture", settled);
}

fn press(p: &mut Program, tab: u32, point: Vec3) {
    // A picture that comes between down and up would refuse the click.
    until(p, "the picture", settled);
    p.run_steps(2);
    let s = scene(p, tab);
    let to = spot(s, pixel_of(s, point));
    p.hover_at(to);
    for pressed in [true, false] {
        p.event(Event::PointerButton {
            pos: to,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    }
    until(p, "the point", settled);
    p.run_steps(2);
}

fn study(p: &mut Program, tab: u32) -> StudyId {
    scene(p, tab).ids.unwrap().0
}

fn written(a: &App) -> bool {
    a.features.mpr.closing().is_none()
}

/// What the library has, when all is written.
fn kept(p: &mut Program, id: StudyId) -> Vec<SpaceMeasure> {
    p.run_steps(2);
    until(p, "the library", written);
    let found = app(p).with_features(|_, cx| cx.services.library.space_measures(id));
    found.unwrap().unwrap()
}

fn is_near(a: Vec3, b: Vec3, mm: f64) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < mm)
}

fn picture_texts(p: &mut Program, tab: u32) -> Vec<String> {
    let [x, y, w, h] = scene(p, tab).place.map(|v| v as f32);
    let rect = Rect::from_min_size(eframe::egui::pos2(x, y), eframe::egui::vec2(w, h));
    texts(p, rect)
}

/// The cube begins at y = -6 and the ball at -8 - 13. So the length has 15 mm of depth, which
/// the picture from the front does not show.
#[test]
fn a_length_goes_through_the_volume_and_not_along_the_picture() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    draw_as(&mut p, tab, levels(400.0, 20.0));
    p.key_press(Key::L);
    p.run_steps(4);
    assert!(
        p.query_by_label("Click the first end. A drag still turns the volume.")
            .is_some()
    );
    press(&mut p, tab, CUBE);
    let first = scene(&mut p, tab).measures.begun.unwrap();
    assert!(is_near(first.at, CUBE_FRONT, 1.6), "{first:?}");
    assert_eq!(first.reach, [first.at; 2], "the cube is not transparent");
    // The volume is turned between both clicks.
    scene(&mut p, tab).turn([40.0, 0.0]);
    until(&mut p, "the picture", settled);
    scene(&mut p, tab).look_from(ViewFrom::Anterior);
    p.step();
    until(&mut p, "the picture", settled);
    press(&mut p, tab, data::SPHERE);
    let front = [
        data::SPHERE[0],
        data::SPHERE[1] - data::SPHERE_RADIUS,
        data::SPHERE[2],
    ];
    let id = study(&mut p, tab);
    let all = kept(&mut p, id);
    let [m] = &all[..] else {
        panic!("{all:?}");
    };
    assert!(is_near(m.points[1], front, 1.6), "{m:?}");
    assert!(m.sight.is_none() && m.slab == 0.0 && m.phase.is_none());
    let true_mm = (42f64.powi(2) + 15f64.powi(2) + 43.6f64.powi(2)).sqrt();
    let flat_mm = 42f64.hypot(43.6);
    let found = crate::mpr::measure::value(&m.points).unwrap();
    assert!(
        (found - true_mm).abs() < 1.2 && found > flat_mm + 1.0,
        "{found} {true_mm}"
    );
    let text = crate::length::short(found);
    assert!(picture_texts(&mut p, tab).contains(&text));
    // The end is shown on its image. The first one is at z = 2, and the next 2 mm above it.
    let s = scene(&mut p, tab);
    assert_eq!(
        (s.measures.end, s.measures.chosen.as_ref()),
        (1, Some(&m.uid))
    );
    let z = m.points[1][2];
    let number = ((z - 2.0) / 2.0).round() as u32 + 1;
    let label = format!("Image {number} of 70");
    assert_eq!(s.image_name(s.volume.image_at(m.points[1])), label);
    let label = format!("{label}, with a ring around the end");
    assert!(p.query_by_label(&label).is_some());

    // A picture without the name of the patient has no names that somebody has typed.
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let saved = |p: &mut Program, patient: Option<&str>| {
        let drawing = scene(p, tab).drawing(&gfx, 1.0, patient).unwrap();
        drawing.pixels(&gfx).unwrap().rgb
    };
    let before = [None, Some("Example Solid")].map(|w| saved(&mut p, w));
    let s = scene(&mut p, tab);
    s.name_measure(m, "Apex".into());
    let named = [None, Some("Example Solid")].map(|w| saved(&mut p, w));
    assert!(before[0] == named[0] && before[1] != named[1]);
    let s = scene(&mut p, tab);
    s.measures.hidden = true;
    assert!(
        saved(&mut p, None) != named[0],
        "the length is in the picture"
    );
    scene(&mut p, tab).measures.hidden = false;

    // A tool that is ended measures no more.
    p.key_press(Key::Escape);
    p.step();
    assert_eq!(scene(&mut p, tab).tool, Tool::Turn);
    press(&mut p, tab, CUBE);
    let s = scene(&mut p, tab);
    assert!(matches!(s.marked, Some(Marked::Point(..))));
    assert_eq!(s.measured().len(), 1);
}

/// The body is transparent in front of the cube; and a projection never shows depth.
#[test]
fn an_end_that_is_not_certain_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let id = study(&mut p, tab);
    p.key_press(Key::X);
    p.run_steps(4);
    assert_eq!(scene(&mut p, tab).mode, Mode::Mip);
    press(&mut p, tab, CUBE);
    let all = kept(&mut p, id);
    let sight = all[0].sight.clone().expect("a projection is not certain");
    assert!(sight.projection && all[0].name == "Point 1");
    // The same value all through the cube, whose sides are 24 mm.
    let [near, far] = sight.reach[0];
    let deep = far[1] - near[1];
    assert!((22.0..=26.0).contains(&deep), "{sight:?}");
    assert!(near[1] < CUBE[1] - 10.0 && far[1] > CUBE[1] + 10.0);
    let doubt = "Depth not certain: ";
    let seen = |p: &mut Program| {
        let all = picture_texts(p, tab);
        all.iter().any(|t| t.starts_with(doubt))
    };
    assert!(seen(&mut p));

    // Nearly all of the body is seen through.
    draw_as(&mut p, tab, levels(600.0, 1300.0));
    press(&mut p, tab, CUBE);
    let all = kept(&mut p, id);
    let glass = all[1].sight.as_ref().expect("transparent");
    assert!(!glass.projection && all[1].name == "Point 2");
    let [near, far] = glass.reach[0].map(|p| p[1]);
    let y = all[1].points[0][1];
    assert!(near <= y && y <= far && far - near > 4.0, "{glass:?}");
    // The same place where nothing is transparent.
    draw_as(&mut p, tab, levels(400.0, 20.0));
    press(&mut p, tab, CUBE);
    assert_eq!(kept(&mut p, id)[2].sight, None);

    // Both ends of a length can move, so it lies between two values.
    let wide = |x: f64| End {
        at: [x, 0.0, 70.0],
        reach: [[x, -20.0, 70.0], [x, 20.0, 70.0]],
        ..scene_end(x)
    };
    scene(&mut p, tab).keep_ends(&[wide(-15.0), wide(15.0)], String::new());
    p.run_steps(3);
    let text = "Ends not certain: 3.00 cm to 5.00 cm";
    assert!(picture_texts(&mut p, tab).iter().any(|t| t == text));
    assert!(
        p.query_by_label("The length is between 3.00 cm and 5.00 cm.")
            .is_some()
    );
    // The same depths in words, in the same unit as on the picture.
    let sight = "line of sight";
    assert!(p.query_all_by_label_contains(sight).count() > 0);
    for depth in p.query_all_by_label_contains(sight) {
        let node = depth.accesskit_node();
        let text = node.label().or_else(|| node.value()).unwrap_or_default();
        assert!(text.contains(" cm ") && !text.contains(" mm "), "{text}");
    }
}

fn scene_end(x: f64) -> End {
    End::certain([x, 0.0, 70.0])
}

#[test]
fn they_are_those_of_mpr_and_stay_with_the_study() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    let id = study(&mut p, tab);
    let ct = series(&mut p, 4000, "Straight");
    let make = |p: &mut Program, points: &[f64], name: &str| {
        let ends: Vec<End> = points.iter().map(|x| scene_end(*x)).collect();
        scene(p, tab).keep_ends(&ends, name.into());
        p.run_steps(2);
    };
    make(&mut p, &[0.0], "Point 1");
    make(&mut p, &[-10.0, 20.0], "");
    app(&mut p).request(Request::To(Kind::Mpr, Command::OpenSeries(ct)));
    until(&mut p, "the MPR window", |a| {
        let window = a.features.mpr.window(1);
        window.is_some_and(|w| w.scene().is_some())
    });
    let of_mpr = |p: &mut Program| {
        let scene = app(p).features.mpr.window(1).and_then(|w| w.scene());
        scene.unwrap().measured()
    };
    assert_eq!(of_mpr(&mut p).len(), 2);
    app(&mut p).request(Request::Show(FeatureTab(Kind::Volume3d, tab)));
    p.run_steps(3);
    // A name, letter by letter, is one step.
    tool(
        &mut p,
        "Measure: lengths and named points in the volume, saved with the study (L)",
    );
    p.run_steps(3);
    for name in ["A", "Ap", "Apex"] {
        let s = scene(&mut p, tab);
        let m = s.chosen_measure().unwrap();
        s.name_measure(&m, name.into());
    }
    p.run_steps(2);
    assert_eq!(of_mpr(&mut p)[1].name, "Apex");
    assert_eq!(kept(&mut p, id)[1].name, "Apex");
    assert!(picture_texts(&mut p, tab).contains(&"Apex".to_owned()));
    // Without the patient there are no names on the picture either.
    app(&mut p).with_features(|_, cx| cx.settings.viewer.hide_identity = true);
    p.run_steps(2);
    let all = picture_texts(&mut p, tab);
    assert!(!all.contains(&"Apex".to_owned()) && all.contains(&"3.00 cm".to_owned()));
    // In mm by the setting of the program.
    app(&mut p).with_features(|_, cx| cx.settings.program.length = crate::length::Unit::Mm);
    p.run_steps(2);
    assert!(picture_texts(&mut p, tab).contains(&"30.0 mm".to_owned()));
    app(&mut p).with_features(|_, cx| cx.settings.program.length = crate::length::Unit::Cm);
    let undo = |p: &mut Program, key| {
        p.key_press_modifiers(Modifiers::COMMAND, key);
        p.run_steps(2);
    };
    undo(&mut p, Key::Z);
    assert_eq!(kept(&mut p, id)[1].name, "");
    undo(&mut p, Key::Y);
    assert_eq!(kept(&mut p, id)[1].name, "Apex");
    p.key_press(Key::Delete);
    p.run_steps(2);
    assert_eq!(kept(&mut p, id).len(), 1);
    undo(&mut p, Key::Z);
    let all = kept(&mut p, id);
    assert_eq!(all.len(), 2);

    // An end that is dragged in a plane is certain from then on.
    let doubtful = SpaceMeasure {
        sight: Some(viewer_library::Sight {
            projection: true,
            reach: vec![[[0.0, -9.0, 70.0], [0.0, 9.0, 70.0]]],
        }),
        ..all[0].clone()
    };
    let s = scene(&mut p, tab);
    s.measures.changes.push(crate::mpr::measure::Change::new(
        &[],
        std::slice::from_ref(&doubtful),
    ));
    s.measures
        .store
        .as_ref()
        .unwrap()
        .1
        .change(&s.measures.changes[0]);
    p.run_steps(2);
    let window = app(&mut p).features.mpr.window_mut(1);
    let planes = window.and_then(|w| w.scene_mut()).unwrap();
    let (_, text) = planes.about(&doubtful);
    assert!(
        text.contains("Made in a 3D projection\nDepth not certain: 1.80 cm"),
        "{text}"
    );
    planes.put_end(&doubtful, 0, [1.0, 2.0, 70.0]);
    let moved = kept(&mut p, id)[0].clone();
    assert_eq!((moved.sight, moved.points), (None, vec![[1.0, 2.0, 70.0]]));

    // One that is removed in MPR is gone here too.
    let window = app(&mut p).features.mpr.window_mut(1);
    let other = window.and_then(|w| w.scene_mut()).unwrap();
    other.remove_measures(|m| m.points.len() == 1);
    p.run_steps(3);
    assert_eq!(scene(&mut p, tab).measured().len(), 1);
    let left = kept(&mut p, id);
    close(&mut p, tab);
    let again = open(&mut p, 4000, "Straight");
    p.run_steps(2);
    assert_eq!(*scene(&mut p, again).measured(), left);
}

/// However many there are, a frame does not draw or list more than can be seen.
#[test]
fn thousands_of_points_cost_no_more_than_the_newest() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    let ends = |i: usize| [scene_end(i as f64 / 100.0)];
    for i in 0..DRAWN + 300 {
        scene(&mut p, tab).keep_ends(&ends(i), format!("P{i}"));
    }
    tool(
        &mut p,
        "Measure: lengths and named points in the volume, saved with the study (L)",
    );
    p.run_steps(3);
    let names = picture_texts(&mut p, tab);
    let names = names
        .iter()
        .filter(|t| t.starts_with('P') && t[1..].parse::<u32>().is_ok());
    assert_eq!(names.count(), DRAWN);
    let text = format!("The picture has the {DRAWN} newest.");
    assert!(p.query_by_label(&text).is_some());
    let rows = p.query_all_by_label_contains("Remove measurement").count();
    assert!((1..20).contains(&rows), "{rows}");
}

/// What was drawn in the planes of MPR has its size here, and no ends to be looked at.
#[test]
fn outlines_of_the_planes_are_seen_with_their_size() {
    use viewer_library::SpaceShape;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    s.measure_with(Tool::Point);
    s.keep_ends(&[End::certain([0.0, 0.0, 70.0])], "Here".into());
    let point = s.measured()[0].clone();
    let shaped = |uid: &str, shape, points: &[Vec3]| SpaceMeasure {
        uid: uid.into(),
        name: String::new(),
        points: points.to_vec(),
        shape: Some(shape),
        ..point.clone()
    };
    let corners = [
        [0.0, 0.0, 70.0],
        [30.0, 0.0, 70.0],
        [30.0, 0.0, 90.0],
        [0.0, 0.0, 90.0],
    ];
    let new = [
        shaped("1.1", SpaceShape::Oval, &corners),
        shaped("1.2", SpaceShape::Arrow, &corners[..2]),
    ];
    let change = crate::mpr::measure::Change::new(&[], &new);
    s.measures.store.as_ref().unwrap().1.change(&change);
    s.measures.chosen = Some("1.1".into());
    p.run_steps(3);
    // Half axes of 15 and 10 mm.
    assert!(p.query_by_label("Oval   Area 4.712 cm\u{b2}").is_some());
    assert!(p.query_by_label("Arrow").is_some());
    let label = "Image 40 of 70, with a ring around the end";
    assert!(p.query_by_label(label).is_some(), "its middle is at 80 mm");
    assert!(p.query_by_label("End 1").is_none());
}
