//! The appearance of a picture, against what lies where in the test data.

use super::appearance::Appearance;
use super::bodies_tests::{picture_texts, pixel, press};
use super::curve::{Curve, Light};
use super::gpu::Pace;
use super::scene::{SavedScene, Tool};
use super::tests::{compare, gfx, open, program, scene, settled};
use super::*;
use crate::testing::make_test_data::volume3d::CUBE;
use crate::testing::{Program, app, until};
use eframe::egui::{Key, accesskit::Role};
use egui_kittest::kittest::Queryable;
use viewer_render::ViewFrom;
use viewer_types::{Vec3, Window as Levels};

/// In the body, with nothing but tissue of 40 HU before and behind it.
const TISSUE: Vec3 = [-30.0, 0.0, 112.0];
const SKY: [f32; 3] = [0.2, 0.4, 0.6];
const SKY_ON_SCREEN: [u8; 3] = [51, 102, 153];

fn drawn(p: &mut Program) {
    p.step();
    until(p, "the picture", settled);
    p.run_steps(2);
}

fn is_near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2)
}

#[test]
fn a_slab_hides_what_is_before_and_behind_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    s.look_from(ViewFrom::Anterior);
    s.mode = Mode::Volume;
    // Only the cube of 700 HU is dense enough there. The middle of the volume is at y = 0.
    let bone = Levels {
        center: 650.0,
        width: 100.0,
    };
    s.curve.set_window(bone);
    s.appearance.background = SKY;
    s.set_crop(true);
    s.set_slab(true);
    assert!(!s.crop.on);
    s.appearance.slab.thickness = 16.0;
    for (depth, seen) in [(6.0, true), (-20.0, false), (40.0, false)] {
        scene(&mut p, tab).appearance.slab.depth = depth;
        drawn(&mut p);
        let found = pixel(&mut p, tab, CUBE);
        assert_ne!(is_near(found, SKY_ON_SCREEN), seen, "{depth}: {found:?}");
        assert!(picture_texts(&mut p, tab).contains("Slab of 16.0 mm"));
    }
    // It turns with the picture: from the left the cube is 20 mm behind the middle.
    let s = scene(&mut p, tab);
    s.look_from(ViewFrom::Left);
    s.appearance.slab.depth = 20.0;
    drawn(&mut p);
    let found = pixel(&mut p, tab, CUBE);
    assert!(!is_near(found, SKY_ON_SCREEN), "{found:?}");

    // Every pixel, also with all the light that Horos has, and as a thick slab of a projection.
    let mip = [("MIP", Light::default())];
    for (name, light) in Light::PRESETS.into_iter().chain(mip) {
        let s = scene(&mut p, tab);
        s.mode = if name == "MIP" {
            Mode::Mip
        } else {
            Mode::Volume
        };
        s.curve.light = light;
        s.curve.set_window(Levels {
            center: 300.0,
            width: 800.0,
        });
        s.appearance.slab.thickness = 30.0;
        s.turn([40.0, 25.0]);
        drawn(&mut p);
        compare(&mut p, tab, name);
    }
    // The crop box takes its place.
    let s = scene(&mut p, tab);
    s.set_crop(true);
    assert!(s.crop_box().is_none() && s.crop.on);
}

#[test]
fn two_surfaces_lie_where_the_values_change() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    s.look_from(ViewFrom::Anterior);
    s.mode = Mode::Volume;
    s.appearance.background = SKY;
    s.bodies.alone = true;
    let [first, _] = &mut s.appearance.surfaces;
    (first.on, first.value, first.color) = (true, 600.0, [1.0, 0.0, 0.0]);
    s.curve.light = Light::default();
    drawn(&mut p);
    let [r, g, b] = pixel(&mut p, tab, CUBE);
    assert!(r > 200 && g < 90 && b < 90, "{r} {g} {b}");
    let around = pixel(&mut p, tab, TISSUE);
    assert!(is_near(around, SKY_ON_SCREEN), "{around:?}");
    let text = picture_texts(&mut p, tab);
    assert!(text.contains("Surface from 600"), "{text}");
    assert!(text.contains("Only surfaces are shown"), "{text}");

    // A click finds it, on its near side.
    p.key_press(Key::X);
    p.run_steps(3);
    press(&mut p, tab, CUBE);
    let measured = scene(&mut p, tab).measured();
    let y = measured[0].points[0][1];
    assert!((y - (CUBE[1] - 12.0)).abs() < 2.0, "{y}");
    let s = scene(&mut p, tab);
    s.stop_measuring();
    s.tool = Tool::Turn;

    // The skin, which one sees through: met in front and behind, a quarter of the sky is left.
    let second = &mut s.appearance.surfaces[1];
    (second.on, second.value) = (true, -500.0);
    (second.color, second.opacity) = ([0.0, 1.0, 0.0], 0.5);
    drawn(&mut p);
    let [r, g, b] = pixel(&mut p, tab, TISSUE);
    assert!(
        r.abs_diff(51 / 4) <= 40 && b.abs_diff(153 / 4) <= 40,
        "{r} {b}"
    );
    assert!(g > 120, "{g}");
    let [r, _, b] = pixel(&mut p, tab, CUBE);
    assert!((80..=170).contains(&r) && b < 70, "{r} {b}");

    // A saved picture says it.
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let drawing = scene(&mut p, tab).drawing(&gfx, 1.0, None).unwrap();
    let marks = drawing.about.marks.join(" ");
    let both = marks.contains("Surface from 600") && marks.contains("Surface from -500");
    assert!(both, "{marks}");

    // In a projection there are none, which is said.
    scene(&mut p, tab).mode = Mode::Mip;
    drawn(&mut p);
    let text = picture_texts(&mut p, tab);
    assert!(text.contains("Surfaces are seen in volume rendering only"));
    assert!(!text.contains("Surface from"), "{text}");
}

#[test]
fn the_panel_changes_the_picture_and_it_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    p.key_press(Key::A);
    p.run_steps(3);
    assert_eq!(scene(&mut p, tab).panel, Some(Panel::Appearance));
    for name in ["Orientation cube", "Second surface", "Only a slab"] {
        p.get_by_role_and_label(Role::CheckBox, name).click();
        p.run_steps(3);
    }
    p.get_by_label("White").click();
    p.run_steps(3);
    let s = scene(&mut p, tab);
    assert_eq!(s.mode, Mode::Volume);
    let made = s.appearance;
    assert!(made.cube && made.slab.on && made.surfaces.map(|l| l.on) == [false, true]);
    assert_eq!(made.background, [1.0; 3]);
    assert!(s.is_bright());
    s.appearance.background = SKY;
    assert!(s.is_bright());
    s.appearance.background = [0.12, 0.2, 0.35];
    assert!(!s.is_bright());
    s.appearance = made;
    s.curve.light = Light::PRESETS[2].1;
    s.bodies.alone = true;

    // As after a new start of the program.
    let text = serde_json::to_string(&s.save()).unwrap();
    let before = s.crop_box();
    s.appearance = Appearance::of(&s.volume, &s.look);
    s.bodies.alone = false;
    s.curve.light = Light::default();
    let saved: SavedScene = serde_json::from_str(&text).unwrap();
    s.restore(&saved);
    assert_eq!(s.appearance, made.save(true));
    assert!(s.bodies.alone && s.curve.light == Light::PRESETS[2].1);
    assert_eq!(s.crop_box(), before);

    // Nonsense stays outside.
    let wrong = text.replace("\"thickness\":20.0", "\"thickness\":-20.0");
    assert_ne!(wrong, text);
    s.appearance.background = [0.5; 3];
    s.restore(&serde_json::from_str(&wrong).unwrap());
    assert_eq!(s.appearance.background, [0.5; 3]);
}

/// Curves of the versions before had no light of their own.
#[test]
fn an_older_curve_has_the_usual_light() {
    let window = Levels {
        center: 0.0,
        width: 10.0,
    };
    let curve = Curve::of_wall(window, true);
    let mut old = serde_json::to_value(&curve).unwrap();
    old.as_object_mut().unwrap().remove("light").unwrap();
    assert_eq!(serde_json::from_value::<Curve>(old).unwrap(), curve);

    // In a flight it changes with the curve.
    let mut shiny = curve.clone();
    shiny.light.specular = 1.2;
    let middle = |n: [f64; 4]| (n[1] + n[2]) / 2.0;
    let mixed = Curve::between([&curve, &curve, &shiny, &shiny], &curve, middle);
    assert!((mixed.light.specular - 0.7).abs() < 1e-6);
    shiny.light.power = f32::NAN;
    assert!(!shiny.is_usable());
}
