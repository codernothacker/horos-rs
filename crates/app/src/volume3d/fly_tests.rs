//! 3D Endoscopy, flights and two eyes in the program. The tubes in the data are known from how
//! they were made, and nothing of that is used by the program.

use super::fly::Shift;
use super::scene::Panel;
use super::stereo::How;
use super::tests::{at, compare, gfx, scene, settled};
use super::turning::{Goal, Route};
use super::*;
use crate::app::App;
use crate::movie::Format;
use crate::testing::{self, Program, app, drag, make_test_data, tool, until, wheel};
use eframe::egui::{Key, Modifiers, PointerButton, Pos2, Rect, vec2};
use egui_kittest::kittest::Queryable;
use make_test_data::fly as data;
use std::path::Path;
use viewer_dicom_core::DicomFile;
use viewer_flight::Fill;
use viewer_render::{ViewFrom, headless, wgpu};
use viewer_types::Vec3;

fn program(folder: &Path) -> Program {
    testing::with_data(folder, data::STUDIES, data::make)
}

fn open(p: &mut Program, command: fn(SeriesId) -> Command) -> u32 {
    let found = app(p).with_features(|_, cx| {
        let library = cx.services.library;
        let study = library
            .studies_by_study_instance_uid("2.25.301794261948172.4100")
            .unwrap()[0]
            .id;
        library.series(study).unwrap()[0].id
    });
    app(p).request(Request::To(Kind::Volume3d, command(found.unwrap())));
    p.step();
    let tab = app(p).features.volume3d.last;
    until(p, "the 3D window", settled);
    p.step();
    tab
}

fn eye(p: &mut Program, tab: u32) -> viewer_flight::Pose {
    scene(p, tab).endo.expect("the eye is inside").pose
}

fn off(point: Vec3, plane: f64) -> f64 {
    data::from_middle(point, plane)[0]
}

fn far(a: Vec3, b: Vec3) -> f64 {
    let d: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    d.sqrt()
}

/// Where a place of the patient is in one of the planes.
fn in_plane(p: &mut Program, tab: u32, i: usize, point: Vec3) -> Pos2 {
    let (rect, plane) = scene(p, tab).planes.places[i].expect("a plane");
    super::planes::Place { rect, plane }.point(point)
}

fn click_at(p: &mut Program, at: Pos2) {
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
    p.step();
}

#[test]
fn the_camera_flies_and_looks_round() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    // It begins in the tube of air, which has 9 mm.
    let start = eye(&mut p, tab);
    assert!(off(start.at, data::AIR_Y) < 7.0, "{start:?}");
    for side in ["Axial", "Coronal", "Sagittal"] {
        let name = format!("{side}: where the camera is");
        assert!(p.query_by_label(&name).is_some(), "{name}");
    }
    let s = scene(&mut p, tab);
    assert_eq!(s.mode, Mode::Volume);
    // Nothing can be measured here.
    assert_eq!(s.pixel_mm(), None);
    let middle = at(s, s.size().map(|n| f64::from(n) / 2.0));

    // The wheel and the keys fly the way that is looked at.
    p.hover_at(middle);
    p.step();
    wheel(&mut p, 2.0, Modifiers::NONE);
    let ahead = eye(&mut p, tab);
    let [_, _, forward] = start.axes().unwrap();
    let moved: Vec3 = std::array::from_fn(|i| ahead.at[i] - start.at[i]);
    let along: f64 = moved.iter().zip(forward).map(|(m, f)| m * f).sum();
    assert!(along > 1.0 && (along - far(ahead.at, start.at)).abs() < 1e-9);
    p.key_press(Key::ArrowDown);
    p.step();
    let back = eye(&mut p, tab);
    assert!(far(back.at, start.at) < far(ahead.at, start.at));

    // A drag to the right shows what is at the left, as if the picture was held.
    let before = eye(&mut p, tab);
    let [right, down, _] = before.axes().unwrap();
    drag(&mut p, PointerButton::Primary, middle, vec2(60.0, 0.0));
    let turned = eye(&mut p, tab).axes().unwrap()[2];
    let part = |v: Vec3, w: Vec3| v.iter().zip(w).map(|(a, b)| a * b).sum::<f64>();
    assert!(part(turned, right) < -0.05, "{turned:?}");
    assert!(part(turned, down).abs() < 1e-6);
    // The key does the opposite: it looks to the right.
    p.key_press(Key::ArrowRight);
    p.step();
    let again = eye(&mut p, tab).axes().unwrap()[2];
    assert!(part(again, right) > part(turned, right));
}

#[test]
fn the_planes_move_the_camera_and_say_where_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    // Into the leg of the tube at the other side, in the coronal plane.
    let to = data::middle(0.9, data::AIR_Y);
    let height = eye(&mut p, tab).at[1];
    let there = in_plane(&mut p, tab, 1, to);
    click_at(&mut p, there);
    let now = eye(&mut p, tab).at;
    // A pixel is less than a millimetre, and a plane does not change the depth.
    assert!((now[0] - to[0]).abs() < 1.0 && (now[2] - to[2]).abs() < 1.0);
    assert_eq!(now[1], height);
    // The arrow is where the camera looks to.
    let up = [now[0], now[1], now[2] + 60.0];
    let s = scene(&mut p, tab);
    let endo = s.endo.as_mut().unwrap();
    endo.pose = endo.pose.toward(up);
    p.step();
    // Through the axial plane to the head.
    let axial = in_plane(&mut p, tab, 0, now);
    p.hover_at(axial);
    p.step();
    wheel(&mut p, 1.0, Modifiers::NONE);
    let higher = eye(&mut p, tab).at;
    assert!((higher[2] - now[2] - 1.2).abs() < 1e-6, "{higher:?}");

    // Tissue between the tubes.
    let wall = in_plane(&mut p, tab, 0, [0.0, 5.0, 0.0]);
    click_at(&mut p, wall);
    let words = "The camera is in a wall, so there is nothing to see.";
    assert!(p.query_by_label(words).is_some());
    let marks = scene(&mut p, tab).marks();
    assert!(
        marks.contains(&"The camera is in a wall".to_owned()),
        "{marks:?}"
    );
    p.get_by_label("Go to the nearest hollow part").click();
    p.step();
    until(&mut p, "a hollow part", settled);
    assert!(off(eye(&mut p, tab).at, data::AIR_Y) < 9.0);
    assert!(p.query_by_label(words).is_none());
    scene(&mut p, tab).move_camera([0.0, 0.0, 125.0]);
    p.run_steps(2);
    assert!(
        p.query_by_label("The camera is outside the volume.")
            .is_some()
    );
    // Reset goes back to the begin.
    p.key_press(Key::R);
    p.step();
    until(&mut p, "the begin", settled);
    assert!(off(eye(&mut p, tab).at, data::AIR_Y) < 7.0);
}

#[test]
fn a_flight_from_one_click_to_another_stays_in_the_organ() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    p.set_size(vec2(1600.0, 1000.0));
    p.run_steps(2);
    for (fill, plane, radius) in [
        (Fill::Air, data::AIR_Y, data::AIR_RADIUS),
        (Fill::Contrast, data::VESSEL_Y, data::VESSEL_RADIUS),
    ] {
        let s = scene(&mut p, tab);
        s.go_inside(fill);
        s.panel = Some(Panel::Fly);
        until(&mut p, "the camera inside", settled);
        // The coronal plane of the tube.
        let [a, b] = [0.06, 0.95].map(|part| data::middle(part, plane));
        scene(&mut p, tab).move_camera(a);
        p.run_steps(2);
        p.get_by_label("Set A: start").click();
        p.run_steps(2);
        assert!(p.query_by_label("click in a plane").is_some());
        for end in [a, b] {
            let place = in_plane(&mut p, tab, 1, end);
            click_at(&mut p, place);
        }
        assert_eq!(scene(&mut p, tab).fly.placing, None);
        // The camera has not moved: those were the ends.
        assert_eq!(eye(&mut p, tab).at, a);
        p.get_by_label("Find the way").click();
        p.step();
        until(&mut p, "the way", settled);
        let fly = &scene(&mut p, tab).fly;
        assert!(!matches!(fly.said, Some(Err(_))), "{:?}", fly.said);
        let flight = &fly.flight;
        let all: Vec<_> = (0..flight.count())
            .map(|n| flight.pose(n).unwrap().at)
            .collect();
        assert!(all.len() >= 100, "{}", all.len());
        let most = all.iter().map(|q| off(*q, plane)).fold(0.0, f64::max);
        println!("{fill:?}: at most {most:.2} mm from the middle of {radius} mm");
        assert!(most < radius / 2.0);
        assert!(far(all[0], a) < 3.0 && far(all[all.len() - 1], b) < 3.0);
        // The camera is at the begin, and looks along the way.
        assert!(far(eye(&mut p, tab).at, all[0]) < 1e-9);
    }
}

#[test]
fn key_positions_bring_back_exactly_what_was_seen() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenRendering);
    p.set_size(vec2(1600.0, 1000.0));
    // Until the bar has its new width.
    p.run_steps(2);
    tool(
        &mut p,
        "Fly Thru: key positions, and the flight between them",
    );
    let mut kept = Vec::new();
    for (i, mode) in [Mode::Volume, Mode::Mip, Mode::Volume, Mode::Mean]
        .into_iter()
        .enumerate()
    {
        let n = i as f64;
        let s = scene(&mut p, tab);
        s.mode = mode;
        s.look_from(ViewFrom::Left);
        s.turn([40.0 * n, 25.0 * n]);
        s.zoom_at(1.0 + 0.3 * n, [100.0, 80.0]);
        s.look.window.width = 300.0 + 100.0 * n;
        let mut window = s.curve.window();
        window.center += 50.0 * n;
        s.curve.set_window(window);
        s.crop.on = i % 2 == 1;
        s.set_side(
            Side {
                axis: 0,
                high: false,
            },
            0.1 * n,
        );
        p.step();
        p.get_by_label("Add this view as a key position").click();
        p.run_steps(2);
        let s = scene(&mut p, tab);
        kept.push((s.camera(), s.mode, s.look.clone(), s.curve.clone(), s.crop));
    }
    let same = |p: &mut Program, i: usize| {
        let s = scene(p, tab);
        let (camera, mode, look, curve, crop) = &kept[i];
        let apart = far(s.camera().focus, camera.focus)
            + far(s.camera().direction, camera.direction)
            + (s.camera().field[0] - camera.field[0]).abs();
        assert!(apart < 1e-9, "{i}: {apart}");
        assert_eq!(
            (&s.mode, &s.look, &s.curve, &s.crop),
            (mode, look, curve, crop)
        );
    };
    for i in [2, 0, 3, 1] {
        p.get_by_label(&format!("Go to key position {}", i + 1))
            .click();
        p.run_steps(2);
        same(&mut p, i);
    }
    // Also as an image of the flight, and between them is something else.
    let flight = scene(&mut p, tab).fly.flight.clone();
    scene(&mut p, tab).go_to_frame(flight.frame_of(2));
    same(&mut p, 2);
    scene(&mut p, tab).go_to_frame(flight.frame_of(2) + 5);
    let apart = far(scene(&mut p, tab).camera().direction, kept[2].0.direction);
    assert!(apart > 1e-3);

    // The third one goes to the front of the second, and the first goes away.
    scene(&mut p, tab).go_to_key(2);
    p.step();
    // Words, which nobody mixes up.
    let wide = |label: &str| p.get_by_label(label).rect().width();
    assert!(wide("Remove all key positions") > 1.2 * wide("Remove the key position"));
    p.get_by_label("Move the key position forward").click();
    p.run_steps(2);
    scene(&mut p, tab).go_to_key(1);
    same(&mut p, 2);
    scene(&mut p, tab).go_to_key(0);
    p.step();
    p.get_by_label("Remove the key position").click();
    p.run_steps(2);
    assert_eq!(scene(&mut p, tab).fly.flight.keys.len(), 3);
    scene(&mut p, tab).go_to_key(0);
    same(&mut p, 2);
    scene(&mut p, tab).fly.shift(Shift::Up);
    assert_eq!(scene(&mut p, tab).fly.chosen, Some(0));

    // A file, with everything in it, and what is no such file.
    let path = folder.path().join("way.flight");
    let s = scene(&mut p, tab);
    s.flight_to(&path).unwrap();
    let flight = s.fly.flight.clone();
    s.fly.reset();
    assert_eq!(s.fly.flight.count(), 0);
    s.flight_from(&path).unwrap();
    assert_eq!(s.fly.flight, flight);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("Example"), "no names in it");
    std::fs::write(&path, &text[..text.len() / 2]).unwrap();
    assert!(s.flight_from(&path).is_err());
    assert_eq!(s.fly.flight, flight, "the old one stays");
    std::fs::write(&path, text).unwrap();
    // One around the volume is none for the endoscope.
    let inside = open(&mut p, Command::OpenEndoscopy);
    let refused = scene(&mut p, inside).flight_from(&path).unwrap_err();
    assert!(refused.contains("ndoscop"), "{refused}");

    // A new start of the program brings all of it back.
    let saved = app(&mut p).features.volume3d.save();
    let pose = eye(&mut p, inside);
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&saved, cx);
    });
    until(&mut p, "the windows again", settled);
    assert_eq!(scene(&mut p, tab).fly.flight, flight);
    assert_eq!(eye(&mut p, inside), pose);
}

#[test]
fn a_flight_is_played_to_its_end() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    // Drafts, and full pictures in many pieces.
    let gpu = gfx(&mut p, super::tests::SLOW);
    let tab = open(&mut p, Command::OpenRendering);
    let s = scene(&mut p, tab);
    s.add_key();
    s.turn([200.0, 0.0]);
    s.add_key();
    (s.fly.flight.frames, s.fly.rate) = (6, 60.0);
    s.play();
    let playing = |a: &App| {
        let window = a.features.volume3d.window(tab).unwrap();
        window.scene().unwrap().fly.is_playing()
    };
    assert!(playing(app(&mut p)));
    until(&mut p, "the end", |a| !playing(a));
    let s = scene(&mut p, tab);
    assert_eq!((s.fly.frame, s.fly.chosen), (5, Some(1)));
    // Nobody has to touch it for the full picture.
    let full = |p: &mut Program| {
        until(p, "the full picture", settled);
        let s = scene(p, tab);
        assert_eq!(s.seen(), s.camera());
        gpu.is_some() && s.picture.shown().is_some_and(|s| s.is_full())
    };
    assert_eq!(full(&mut p), gpu.is_some());
    let s = scene(&mut p, tab);
    // Around and around, until somebody touches the picture.
    s.fly.flight.closed = true;
    s.play();
    let began = std::time::Instant::now();
    while began.elapsed().as_millis() < 400 {
        p.step();
    }
    assert!(playing(app(&mut p)));
    // The same when it is halted.
    scene(&mut p, tab).fly.stop();
    p.step();
    assert_eq!(full(&mut p), gpu.is_some());
    scene(&mut p, tab).play();
    p.step();
    assert!(playing(app(&mut p)));
    scene(&mut p, tab).turn([10.0, 0.0]);
    p.step();
    assert!(!playing(app(&mut p)));
}

/// What floats lies over the picture, and never over the planes or the panel.
#[test]
fn nothing_covers_the_planes() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    for (wide, high) in [(1000.0, 640.0), (1600.0, 940.0), (2752.0, 1600.0)] {
        for panel in [None, Some(Panel::Fly)] {
            scene(&mut p, tab).panel = panel;
            p.set_size(vec2(wide, high));
            p.run_steps(8);
            let what = format!("{wide} {panel:?}");
            let taken = crate::viewer::floating_places(&p.ctx);
            assert!(taken.len() >= 3, "{what}: {taken:?}");
            let s = scene(&mut p, tab);
            let [x, y, w, h] = s.place.map(|n| n as f32);
            let picture = Rect::from_min_size(Pos2::new(x, y), vec2(w, h));
            assert!(picture.width() > 0.4 * wide, "{what}: {picture:?}");
            let planes = s.planes.places.each_ref().map(|p| p.unwrap().0);
            for plane in planes {
                assert!(plane.width() > 100.0, "{what}: {plane:?}");
                assert!(!plane.intersects(picture), "{what}: {plane:?}");
                for t in &taken {
                    let both = plane.intersect(*t);
                    let meets = both.width() > 0.5 && both.height() > 0.5;
                    assert!(!meets, "{what}: {t:?} covers {plane:?}");
                }
            }
        }
    }
}

fn planes_of(p: &mut Program, tab: u32) -> [Rect; 3] {
    let places = &scene(p, tab).planes.places;
    places.each_ref().map(|p| p.unwrap().0)
}

fn click_twice(p: &mut Program, at: Pos2) {
    p.hover_at(at);
    p.step();
    // Not a third click in a row.
    p.run_steps(8);
    for _ in 0..2 {
        for pressed in [true, false] {
            // In one frame, because the time between frames here is too long.
            p.input_mut()
                .events
                .push(eframe::egui::Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
        }
        p.step();
    }
    p.run_steps(3);
}

#[test]
fn the_planes_say_what_is_seen_and_can_be_enlarged() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    p.set_size(vec2(1600.0, 940.0));
    p.run_steps(3);
    let window = |p: &mut Program| {
        let s = scene(p, tab);
        s.unit().window(s.look.window)
    };
    let has = |p: &Program, text: &str| {
        let all = testing::texts(p, Rect::EVERYTHING);
        all.iter().filter(|t| *t == text).count()
    };
    let now = window(&mut p);
    assert_eq!(has(&p, &now), 3, "{now}");
    // The value of the vessel, and where it is.
    let vessel = data::middle(0.5, data::VESSEL_Y);
    scene(&mut p, tab).move_camera(vessel);
    p.run_steps(2);
    let coronal = in_plane(&mut p, tab, 1, vessel);
    p.hover_at(coronal);
    p.run_steps(2);
    let all = testing::texts(&p, Rect::EVERYTHING);
    let value = all
        .iter()
        .find_map(|t| t.strip_suffix(" HU")?.parse::<f64>().ok());
    assert!((value.expect("a value") - 380.0).abs() < 40.0, "{all:?}");
    // Each has a scale, in the unit that the user has chosen.
    let scales = |p: &Program, unit: &str| {
        let all = testing::texts(p, Rect::EVERYTHING);
        let is = |t: &&String| {
            t.strip_suffix(unit)
                .is_some_and(|n| n.parse::<f64>().is_ok())
        };
        all.iter().filter(is).count()
    };
    assert_eq!(scales(&p, " cm"), 3);
    app(&mut p).with_features(|_, cx| cx.settings.program.length = crate::length::Unit::Mm);
    p.run_steps(3);
    assert_eq!((scales(&p, " cm"), scales(&p, " mm")), (0, 3));

    // The window: a drag with Alt, with the tool, and with the other button.
    let empty = coronal + vec2(40.0, 60.0);
    let camera = eye(&mut p, tab);
    for how in 0..3 {
        let before = window(&mut p);
        let button = match how {
            2 => PointerButton::Secondary,
            _ => PointerButton::Primary,
        };
        scene(&mut p, tab).tool = if how == 1 { Tool::Window } else { Tool::Turn };
        if how == 0 {
            p.event(eframe::egui::Event::ModifiersChanged(Modifiers::ALT));
        }
        drag(&mut p, button, empty, vec2(30.0, 20.0));
        p.event(eframe::egui::Event::ModifiersChanged(Modifiers::NONE));
        p.step();
        let after = window(&mut p);
        assert_ne!(before, after, "{how}");
        assert_eq!(has(&p, &after), 3);
        assert_eq!(eye(&mut p, tab), camera, "{how}");
    }
    scene(&mut p, tab).tool = Tool::Turn;
    // A key position brings back the picture, and leaves the window of the planes alone.
    let curve = scene(&mut p, tab).curve.clone();
    scene(&mut p, tab).add_key();
    scene(&mut p, tab).look.window.width = 777.0;
    scene(&mut p, tab).go_to_key(0);
    let s = scene(&mut p, tab);
    assert_eq!((s.look.window.width, &s.curve), (777.0, &curve));

    // A double click makes one large and does not move the camera, and another one ends that.
    let alike = planes_of(&mut p, tab);
    let camera = eye(&mut p, tab);
    click_twice(&mut p, empty);
    let large = planes_of(&mut p, tab);
    assert_eq!(eye(&mut p, tab), camera);
    let area = |r: Rect| r.width() * r.height();
    assert!(area(large[1]) > 3.0 * area(alike[1]), "{alike:?} {large:?}");
    assert!(large.iter().all(|r| r.width() > 100.0));
    for (a, b) in [(0, 1), (0, 2), (1, 2)] {
        assert!(!large[a].intersects(large[b]), "{large:?}");
    }
    let now = window(&mut p);
    assert_eq!(has(&p, &now), 1, "only in the large one");
    let picture = scene(&mut p, tab).place;
    assert!(picture[2] >= 330, "{picture:?}");
    let there = large[1].center();
    click_twice(&mut p, there);
    assert_eq!(planes_of(&mut p, tab), alike);
    assert_eq!(eye(&mut p, tab), camera);
    // The same with a button, for the keyboard.
    p.get_by_label("Enlarge the axial plane").click();
    p.run_steps(3);
    let large = planes_of(&mut p, tab);
    assert!(area(large[0]) > 3.0 * area(alike[0]));
    p.get_by_label("Show the three planes alike").click();
    p.run_steps(3);
    assert_eq!(planes_of(&mut p, tab), alike);
    // Two clicks for an end of a path set only that one.
    scene(&mut p, tab).fly.placing = Some(0);
    click_twice(&mut p, empty);
    let s = scene(&mut p, tab);
    assert!(s.fly.ends[0].is_some() && s.fly.ends[1].is_none());
    assert_eq!(planes_of(&mut p, tab), alike);
}

#[test]
fn the_border_of_the_planes_stays_where_it_was_put() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    p.set_size(vec2(1600.0, 940.0));
    p.run_steps(4);
    let right = |p: &mut Program| {
        let [x, _, w, _] = scene(p, tab).place;
        (x + w) as f32
    };
    let kept = |p: &mut Program| {
        let found = app(p).with_features(|_, cx| cx.settings.volume3d.planes);
        found.unwrap()
    };
    let (usual, first) = (kept(&mut p), right(&mut p));
    let border = p.get_by_label("Width of the three planes").rect().center();
    drag(&mut p, PointerButton::Primary, border, vec2(-200.0, 0.0));
    p.run_steps(3);
    let moved = right(&mut p);
    assert!((first - moved - 200.0).abs() < 3.0, "{first} {moved}");
    assert_ne!(kept(&mut p), usual);
    // What is written into the settings is what the next window begins with.
    let text = serde_json::to_string(&kept(&mut p)).unwrap();
    let again: planes::Shares = serde_json::from_str(&text).unwrap();
    assert_eq!(again, kept(&mut p));
    let next = open(&mut p, Command::OpenEndoscopy);
    p.run_steps(3);
    let [x, _, w, _] = scene(&mut p, next).place;
    assert!(((x + w) as f32 - moved).abs() < 3.0);
    // Older settings do not know it.
    let old: Settings = serde_json::from_str("{\"wheel\":\"Zoom\"}").unwrap();
    assert_eq!((old.planes, old.wheel), (usual, Wheel::Zoom));

    // With the keyboard.
    let before = {
        let [x, _, w, _] = scene(&mut p, next).place;
        x + w
    };
    p.get_by_label("Width of the three planes").focus();
    p.run_steps(2);
    let camera = eye(&mut p, next);
    p.key_press(Key::ArrowRight);
    p.run_steps(3);
    let [x, _, w, _] = scene(&mut p, next).place;
    assert!((x + w).abs_diff(before + 16) <= 2, "{before} {}", x + w);
    assert_eq!(eye(&mut p, next), camera, "the arrow was for the border");
    // It never leaves the picture without room, and a double click brings back the usual width.
    let border = p.get_by_label("Width of the three planes").rect().center();
    drag(&mut p, PointerButton::Primary, border, vec2(-1400.0, 0.0));
    p.run_steps(3);
    assert!(scene(&mut p, next).place[2] >= 330);
    let border = p.get_by_label("Width of the three planes").rect().center();
    click_twice(&mut p, border);
    assert_eq!(kept(&mut p), usual);
}

#[test]
fn each_key_position_has_its_picture() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    p.set_size(vec2(1600.0, 940.0));
    let s = scene(&mut p, tab);
    s.panel = Some(Panel::Fly);
    for i in 0..70 {
        s.move_camera(data::middle(f64::from(i) / 70.0, data::AIR_Y));
        s.add_key();
    }
    let complete = |a: &App| {
        let window = a.features.volume3d.window(tab).unwrap();
        window.scene().unwrap().fly.small.is_complete()
    };
    p.run_steps(3);
    until(&mut p, "the pictures of the last keys", complete);
    let many = |p: &mut Program| scene(p, tab).fly.small.count();
    let first = many(&mut p);
    // Only those that are seen.
    assert!((6..=16).contains(&first), "{first}");
    // Nothing is made again when the user goes to one that has its picture.
    p.get_by_label("Go to key position 69").click();
    p.run_steps(3);
    assert_eq!(scene(&mut p, tab).fly.chosen, Some(68));
    assert!(complete(app(&mut p)));
    // The list follows, and a long path takes no more than some memory.
    for i in (0..70).step_by(6) {
        scene(&mut p, tab).go_to_key(i);
        p.run_steps(3);
        until(&mut p, "the next pictures", complete);
        assert!(many(&mut p) <= 48);
    }
    assert!(many(&mut p) > first);

    // While something moves they wait.
    scene(&mut p, tab).go_to_key(0);
    p.run_steps(3);
    until(&mut p, "the first pictures", complete);
    let s = scene(&mut p, tab);
    s.appearance.background = [1.0; 3];
    s.fly.rate = 60.0;
    s.play();
    p.run_steps(3);
    assert!(!complete(app(&mut p)));
    let s = scene(&mut p, tab);
    assert!(s.fly.is_playing());
    s.fly.stop();
    until(&mut p, "the pictures again", complete);
    // Another curve belongs to the key.
    let s = scene(&mut p, tab);
    s.go_to_key(1);
    let mut window = s.curve.window();
    window.center += 100.0;
    s.curve.set_window(window);
    s.replace_key();
    p.run_steps(2);
    until(&mut p, "the picture of the changed key", complete);
    // The panel is closed: nothing goes on.
    scene(&mut p, tab).appearance.background = [0.0; 3];
    scene(&mut p, tab).panel = None;
    p.run_steps(3);
    assert!(!scene(&mut p, tab).fly.small.is_waiting());
}

// With a graphics adapter

fn window_of(a: &App, tab: u32) -> &Scene {
    let window = a.features.volume3d.window(tab).unwrap();
    window.scene().unwrap()
}

#[test]
fn the_picture_inside_equals_the_reference() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, Command::OpenEndoscopy);
    until(&mut p, "the picture", settled);
    compare(&mut p, tab, "endoscopy");
    scene(&mut p, tab).set_stereo(How::SideBySide);
    p.run_steps(2);
    until(&mut p, "both pictures", settled);
    compare(&mut p, tab, "the left eye");
    let s = scene(&mut p, tab);
    let left = s.seen();
    s.swap_eyes();
    let right = s.seen();
    compare(&mut p, tab, "the right eye");
    scene(&mut p, tab).swap_eyes();
    // By hand: 2 x 25 mm x tan(1 degree) between the eyes.
    let eyes = [left, right].map(|c| c.projection.eye().unwrap());
    let between = 50.0 * 0.017_455_064_9;
    assert!((eyes[1][1] - eyes[0][1] - between).abs() < 1e-6, "{eyes:?}");
    assert_eq!((left.focus, left.field), (right.focus, right.field));
    let pixels = |s: &mut Scene, gfx: &Arc<Gfx>| {
        let drawing = s.drawing(gfx, 1.0, None).expect("the full picture");
        drawing.pixels(gfx).unwrap()
    };
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let s = scene(&mut p, tab);
    let size = s.size();
    let beside = pixels(s, &gfx);
    assert_eq!(beside.size, [2 * size[0], size[1]]);

    // Red has the left picture and the others the right one, by their brightness.
    s.set_stereo(How::RedCyan);
    p.run_steps(2);
    until(&mut p, "both pictures", settled);
    let s = scene(&mut p, tab);
    let grey = |s: &Scene| -> Vec<f64> {
        let images = s.picture.shown().unwrap().images();
        let looks = super::gpu::plain();
        let viewport = s.size().map(f64::from);
        let tables = looks.tables(|i, o| gfx.clut(i, o));
        let clut = |i, o| tables.get(i, o);
        let params = super::gpu::display(&images, images[0].size(), viewport, &looks, clut);
        let params = params.unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let device = (&gfx.device, &gfx.queue);
        let raw = headless::render(device.0, device.1, &params, s.size(), format).unwrap();
        let grey = |p: &[u8; 4]| {
            0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
        };
        raw.as_chunks::<4>().0.iter().map(grey).collect()
    };
    let left = grey(s);
    s.swap_eyes();
    let right = grey(s);
    s.swap_eyes();
    assert!(left != right);
    let both = pixels(s, &gfx);
    // In the middle, where no text is.
    let [w, h] = both.size.map(|n| n as usize);
    for y in h / 3..h / 2 {
        for x in w / 3..w / 2 {
            let i = y * w + x;
            let found = &both.rgb[i * 3..i * 3 + 3];
            for (f, e) in found.iter().zip([left[i], right[i], right[i]]) {
                assert!((f64::from(*f) - e).abs() <= 1.0, "{x} {y}: {found:?} {e}");
            }
        }
    }
    // One eye again, as before.
    scene(&mut p, tab).set_stereo(How::Off);
    p.run_steps(2);
    until(&mut p, "one picture", settled);
    compare(&mut p, tab, "endoscopy again");
}

/// While something moves both eyes always see the same moment.
#[test]
fn the_eyes_never_see_different_moments() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    // The smallest draft in one frame: its size is not what this is about, and without a graphics
    // card a larger one takes longer than ten of these steps.
    let small = Pace {
        draft: 0.125,
        ..super::tests::SLOW
    };
    let Some(_guard) = gfx(&mut p, small) else {
        return;
    };
    let tab = open(&mut p, Command::OpenRendering);
    scene(&mut p, tab).set_stereo(How::SideBySide);
    until(&mut p, "both pictures", settled);
    let (mut seen, mut last) = (0, None);
    for _ in 0..120 {
        scene(&mut p, tab).turn([4.0, 1.0]);
        p.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let s = scene(&mut p, tab);
        let left = s.seen();
        s.swap_eyes();
        let right = s.seen();
        s.swap_eyes();
        assert_eq!(left.direction, right.direction);
        if last != Some(left.direction) {
            (seen, last) = (seen + 1, Some(left.direction));
        }
    }
    println!("{seen} pictures while it was turned 120 times");
    assert!(seen > 10, "it stands still: {seen}");
    until(&mut p, "both pictures again", settled);
    assert!(window_of(app(&mut p), tab).is_full());
}

/// The small pictures are those of the graphics device, only smaller.
#[test]
fn a_small_picture_looks_like_the_large_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    for (what, command) in [
        ("inside", Command::OpenEndoscopy as fn(SeriesId) -> Command),
        ("rendering", Command::OpenRendering),
        ("projection", Command::OpenSeries),
    ] {
        let tab = open(&mut p, command);
        let s = scene(&mut p, tab);
        s.panel = Some(Panel::Fly);
        if s.endo.is_none() {
            s.turn([60.0, 30.0]);
        }
        s.add_key();
        p.run_steps(3);
        until(&mut p, "both pictures", |a| {
            settled(a) && window_of(a, tab).fly.small.is_complete()
        });
        let (large, [w, h]) = super::tests::screen(&mut p, tab);
        let small = scene(&mut p, tab).key_pixels(0);
        let side = super::key_pictures::SIDE;
        // The square of the large one around the point that is looked at, which is above its
        // middle where controls cover the lower end. Each pixel is the mean of what is there.
        let square = w.min(h) as usize;
        let s = scene(&mut p, tab);
        let focus = match &s.endo {
            Some(_) => s.seen().focus,
            None => s.key().pose.at,
        };
        let middle = s.seen().pixel_of([w, h], focus).unwrap().unwrap();
        let corner = middle.map(|v| (v + 0.5 - square as f64 / 2.0).round());
        let part = |n: usize| n * square / side..(n + 1) * square / side;
        let (mut apart, mut least, mut most) = (0.0, 255.0f64, 0.0f64);
        for y in 0..side {
            for x in 0..side {
                let mut sum = [0.0; 3];
                let count = (part(x).len() * part(y).len()) as f64;
                for (row, column) in part(y).flat_map(|r| part(x).map(move |c| (r, c))) {
                    // Nothing is above and below the volume.
                    let (x, y) = (corner[0] + column as f64, corner[1] + row as f64);
                    if x < 0.0 || y < 0.0 || x >= f64::from(w) || y >= f64::from(h) {
                        continue;
                    }
                    let i = 4 * (y as usize * w as usize + x as usize);
                    for (sum, c) in sum.iter_mut().zip(&large[i..]) {
                        *sum += f64::from(*c) / count;
                    }
                }
                for (a, b) in sum.iter().zip(&small[3 * (y * side + x)..]) {
                    apart += (a - f64::from(*b)).abs() / (3 * side * side) as f64;
                }
                (least, most) = (least.min(sum[0]), most.max(sum[0]));
            }
        }
        println!("{what}: {apart:.1} of 255 apart, red from {least:.0} to {most:.0}");
        assert!(most - least > 60.0, "{what}: there is nothing to see");
        assert!(apart < 5.0, "{what}: {apart}");
    }
}

#[test]
fn a_flight_becomes_a_film_and_a_series() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, Command::OpenEndoscopy);
    let s = scene(&mut p, tab);
    // White texts would be lost on the wall.
    assert!(s.needs_plates() && !s.is_bright());
    p.run_steps(2);
    let note = p.get_by_label("Not for diagnostic use").rect();
    let dark = eframe::egui::Color32::from_black_alpha(150);
    let is_plate = |s: &eframe::egui::epaint::ClippedShape| match &s.shape {
        eframe::egui::Shape::Rect(r) => r.rect.contains_rect(note) && r.fill == dark,
        _ => false,
    };
    assert!(p.output().shapes.iter().any(is_plate));
    let s = scene(&mut p, tab);
    s.move_camera(data::middle(0.1, data::AIR_Y));
    s.add_key();
    s.move_camera(data::middle(0.2, data::AIR_Y));
    s.add_key();
    s.fly.flight.frames = 5;
    s.go_to_frame(2);
    until(&mut p, "the picture", settled);
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let to = folder.path().join("films");
    std::fs::create_dir(&to).unwrap();
    let ids = scene(&mut p, tab).ids.unwrap();
    let before = eye(&mut p, tab);
    let begin = |p: &mut Program, goal: Goal| {
        let done = app(p).with_features(|f, cx| {
            let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
            scene.turning.slow = std::time::Duration::from_millis(100);
            scene.film((goal, Route::Flight), 1.0, None, &gfx, &cx.services)
        });
        assert_eq!(done, Some(Ok(())));
    };
    let idle = |a: &App| !window_of(a, tab).turning.is_busy();
    begin(&mut p, Goal::File(to.clone(), Format::Png));
    until(&mut p, "the film", idle);
    let s = scene(&mut p, tab);
    assert_eq!(s.turning.said, Some(Ok("The movie is saved.".into())));
    assert_eq!(std::fs::read_dir(to.join("Movie")).unwrap().count(), 5);
    // It is where it was before the film.
    assert_eq!(
        (eye(&mut p, tab), scene(&mut p, tab).fly.frame),
        (before, 2)
    );
    // Each is the one of its place, although the disk was slower than the window.
    for i in 0..5 {
        scene(&mut p, tab).go_to_frame(i);
        p.step();
        until(&mut p, "the picture", settled);
        let drawing = scene(&mut p, tab).drawing(&gfx, 1.0, None).unwrap();
        let wanted = super::turning::even(drawing.pixels(&gfx).unwrap());
        let path = to.join("Movie").join(format!("{:04}.png", i + 1));
        let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut rgb).unwrap();
        assert!(rgb == wanted.rgb, "picture {i} is another one");
    }
    scene(&mut p, tab).go_to_frame(2);
    p.step();

    until(&mut p, "the picture", settled);
    begin(&mut p, Goal::Study(ids.0, ids.1));
    until(&mut p, "the series", idle);
    let said = scene(&mut p, tab).turning.said.clone();
    assert!(matches!(said, Some(Ok(_))), "{said:?}");
    let made = app(&mut p).with_features(|_, cx| {
        let library = cx.services.library;
        let all = library.series(ids.0).unwrap();
        let ours = all.iter().find(|s| s.description == "Fly Thru").unwrap();
        (ours.image_count, library.series_files(ours.id).unwrap())
    });
    let (count, files) = made.unwrap();
    assert_eq!((count, files.len()), (5, 5));
    let mut numbers = Vec::new();
    for file in &files {
        let file = DicomFile::open(&file.path).unwrap();
        crate::volume3d::save::is_complete(&file);
        let text = |tag| file.data_set().get(tag).unwrap().to_str().unwrap();
        use dicom_dictionary_std::tags;
        assert!(text(tags::IMAGE_TYPE).starts_with("DERIVED"));
        assert!(text(tags::DERIVATION_DESCRIPTION).contains("Endoscopy"));
        assert!(file.data_set().get(tags::PIXEL_SPACING).is_none());
        numbers.push(text(tags::INSTANCE_NUMBER).trim().parse::<u32>().unwrap());
    }
    numbers.sort_unstable();
    assert_eq!(numbers, [1, 2, 3, 4, 5]);
    // Nothing is left beside the library.
    let left = folder.path().join("library").join("3d-saving");
    assert!(std::fs::read_dir(left).map_or(0, |d| d.count()) == 0);

    // When it is stopped nothing gets into the study.
    until(&mut p, "the picture", settled);
    begin(&mut p, Goal::Study(ids.0, ids.1));
    scene(&mut p, tab).stop_film();
    until(&mut p, "the end", idle);
    let count = app(&mut p).with_features(|_, cx| {
        let all = cx.services.library.series(ids.0).unwrap();
        all.iter().filter(|s| s.description == "Fly Thru").count()
    });
    assert_eq!((count, eye(&mut p, tab)), (Some(1), before));
}

/// Both halves have the same texts at the same places, or they could not be seen as one.
#[test]
fn both_eyes_see_the_same_texts() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, Command::OpenEndoscopy);
    scene(&mut p, tab).set_stereo(How::SideBySide);
    for wide in [1000.0, 1600.0, 2752.0] {
        p.set_size(vec2(wide, 900.0));
        p.run_steps(8);
        let s = scene(&mut p, tab);
        let [x, y, w, h] = s.place.map(|n| n as f32);
        let right = s.right.left as f32;
        assert!(right >= x + w + 2.0, "{wide}: nothing parts them");
        let texts = |left: f32| {
            let half = Rect::from_min_size(Pos2::new(left, y), vec2(w, h));
            let shapes = p.output().shapes.iter();
            let ours = shapes.filter(|s| half.expand(0.5).contains_rect(s.clip_rect));
            let mut texts: Vec<(String, [i32; 2])> = ours
                .filter_map(|s| match &s.shape {
                    eframe::egui::Shape::Text(text) => {
                        let at = [text.pos.x - left, text.pos.y].map(|n| n.round() as i32);
                        Some((text.galley.text().to_owned(), at))
                    }
                    _ => None,
                })
                .collect();
            texts.sort();
            texts
        };
        let [left, right] = [x, right].map(texts);
        assert!(left.len() > 5, "{wide}: {left:?}");
        assert_eq!(left, right, "{wide}");
    }
}
