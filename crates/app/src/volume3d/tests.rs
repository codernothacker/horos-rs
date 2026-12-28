//! The program with 3D windows, without a screen. Tests that need an adapter are skipped
//! where there is none, unless `VIEWER_REQUIRE_GPU=1`.

use super::crop::{Crop, Side};
use super::curve::Curve;
use super::draw::spot;
use super::gpu::{DRAFTS, Detail, Shown, Wanted, display, plain};
use super::save::{Pixels, with_extension, write_png};
use super::scene::{Chosen, Marked};
use super::surface::Parts;
use super::turning::{Goal, Route};
use super::*;
use crate::app::App;
use crate::mpr::look::Look;
use crate::testing::{self, Program, app, choose, drag, make_test_data, tool, until, wheel};
use dicom_dictionary_std::tags;
use eframe::egui::accesskit::Toggled;
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use make_test_data::volume3d as data;
use std::path::Path;
use std::sync::MutexGuard;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use viewer_dicom_core::DicomFile;
use viewer_render::{FULL, ViewFrom, headless, memory, wgpu};
use viewer_surface::Format;
use viewer_types::Vec3;

pub fn program(folder: &Path) -> Program {
    testing::with_data(folder, data::STUDIES, data::make)
}

pub fn series(p: &mut Program, study: u32, description: &str) -> SeriesId {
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

pub fn settled(a: &App) -> bool {
    a.features.volume3d.settled()
}

fn start(p: &mut Program, study: u32, description: &str) -> u32 {
    let command = Command::OpenSeries(series(p, study, description));
    app(p).request(Request::To(Kind::Volume3d, command));
    p.step();
    app(p).features.volume3d.last
}

pub fn open(p: &mut Program, study: u32, description: &str) -> u32 {
    let tab = start(p, study, description);
    until(p, "the 3D window", settled);
    p.step();
    tab
}

pub fn window(p: &mut Program, tab: u32) -> &mut Window {
    app(p).features.volume3d.window_mut(tab).expect("a window")
}

pub fn scene(p: &mut Program, tab: u32) -> &mut Scene {
    window(p, tab).scene_mut().expect("a volume")
}

pub fn close(p: &mut Program, tab: u32) {
    let tab = FeatureTab(Kind::Volume3d, tab);
    app(p).request(Request::Close(tab));
    p.step();
    p.step();
    assert!(app(p).features.volume3d.window(tab.1).is_none());
}

/// Where a pixel of the picture is in the window. Pixels are points here.
pub fn at(scene: &Scene, pixel: [f64; 2]) -> Pos2 {
    pos2(
        scene.place[0] as f32 + pixel[0] as f32 + 0.5,
        scene.place[1] as f32 + pixel[1] as f32 + 0.5,
    )
}

pub fn pixel_of(scene: &Scene, point: Vec3) -> [f64; 2] {
    let camera = scene.seen();
    camera.pixel_of(scene.seen_size(), point).unwrap().unwrap()
}

fn letters(scene: &Scene) -> [String; 4] {
    let l = scene.letters();
    [l.left, l.right, l.top, l.bottom]
}

pub fn click(p: &mut Program, label: &str) {
    p.get_by_label(label).click();
    // The dock may have got other tools, and is in the middle again one picture later.
    p.run_steps(4);
}

const PRESETS: &str = "3D Presets: opacity and colours for tissues, with small pictures";

/// Opens the panel with the presets, if it is not there yet.
pub fn open_presets(p: &mut Program, tab: u32) {
    if scene(p, tab).panel != Some(Panel::Presets) {
        tool(p, PRESETS);
    }
    p.run_steps(4);
    assert_eq!(scene(p, tab).panel, Some(Panel::Presets));
}

/// Clicks a preset in the panel, which stays open.
pub fn preset(p: &mut Program, tab: u32, name: &str) {
    open_presets(p, tab);
    p.get_by_label(name).scroll_to_me();
    p.run_steps(8);
    click(p, name);
    assert_eq!(scene(p, tab).panel, Some(Panel::Presets));
}

#[test]
fn every_command_of_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    assert!(s.notices().is_empty(), "{:?}", s.notices());
    assert_eq!(letters(s), ["R", "L", "H", "F"]);
    let middle = at(s, s.size().map(|n| f64::from(n) / 2.0));
    let side = f64::from(s.size()[0].min(s.size()[1])) as f32;
    // The scale is true: a hundred millimetres are so many pixels.
    let mm = s.pixel_mm().unwrap();
    let [a, b] = [[-50.0, 0.0, 70.0], [50.0, 0.0, 70.0]].map(|q| pixel_of(s, q)[0]);
    assert!((b - a - 100.0 / mm).abs() < 1e-6);
    assert!(p.query_by_label("Not for diagnostic use").is_some());

    // A quarter turn with the mouse.
    drag(
        &mut p,
        PointerButton::Primary,
        middle,
        vec2(side / 2.0, 0.0),
    );
    let turned = letters(scene(&mut p, tab));
    // The drag of the tests begins some pixels late, so it may be a little less.
    assert_eq!([&*turned[2], &*turned[3]], ["H", "F"]);
    assert!(
        turned[0].starts_with('P') && turned[1].starts_with('A'),
        "{turned:?}"
    );
    tool(&mut p, "Orientations");
    for (button, wanted) in [
        ("Back", ["L", "R", "H", "F"]),
        ("Left", ["A", "P", "H", "F"]),
        ("Right", ["P", "A", "H", "F"]),
        ("Head", ["L", "R", "A", "P"]),
        ("Feet", ["R", "L", "A", "P"]),
        ("Front", ["R", "L", "H", "F"]),
    ] {
        click(&mut p, button);
        assert_eq!(letters(scene(&mut p, tab)), wanted, "{button}");
    }
    // Twelve times fifteen degrees.
    for _ in 0..12 {
        p.key_press(Key::ArrowRight);
        p.step();
    }
    assert_eq!(letters(scene(&mut p, tab)), ["L", "R", "H", "F"]);
    p.key_press(Key::Num1);
    p.step();
    assert_eq!(letters(scene(&mut p, tab)), ["R", "L", "H", "F"]);

    // The wheel turns, away from the user the front to the left, as in Horos.
    p.hover_at(middle);
    let s = scene(&mut p, tab);
    let front = [0.0, -50.0, 100.0];
    let before = pixel_of(s, front);
    let zoom = s.zoom();
    wheel(&mut p, 3.0, Modifiers::NONE);
    let s = scene(&mut p, tab);
    let direction = s.camera().direction;
    let quarter = 15f64.to_radians();
    assert!(
        (direction[0].abs() - quarter.sin()).abs() < 1e-6,
        "{direction:?}"
    );
    assert!((direction[1] - quarter.cos()).abs() < 1e-6);
    assert!(pixel_of(s, front)[0] < before[0] - 5.0);
    assert!((s.zoom() - zoom).abs() < 1e-9);
    // Or it enlarges what is under the pointer.
    s.look_from(ViewFrom::Anterior);
    let set = app(&mut p).with_features(|_, cx| {
        assert_eq!(cx.settings.volume3d.wheel, Wheel::Turn);
        cx.settings.volume3d.wheel = Wheel::Zoom;
    });
    assert!(set.is_some());
    let point = [30.0, 0.0, 100.0];
    let s = scene(&mut p, tab);
    let before = pixel_of(s, point);
    let there = at(s, before);
    p.hover_at(there);
    wheel(&mut p, 3.0, Modifiers::NONE);
    let s = scene(&mut p, tab);
    assert!((s.zoom() - 1.1f64.powi(3)).abs() < 1e-6);
    let after = pixel_of(s, point);
    assert!((0..2).all(|i| (after[i] - before[i]).abs() < 1.0));
    drag(&mut p, PointerButton::Middle, middle, vec2(20.0, 10.0));
    let moved = pixel_of(scene(&mut p, tab), point);
    assert!(
        (moved[0] - after[0] - 20.0).abs() < 1e-3,
        "{moved:?} {after:?}"
    );
    assert!((moved[1] - after[1] - 10.0).abs() < 1e-3);
    drag(&mut p, PointerButton::Secondary, middle, vec2(0.0, -20.0));
    let s = scene(&mut p, tab);
    assert!(s.zoom() > 1.5);
    p.key_press(Key::F);
    p.step();
    let s = scene(&mut p, tab);
    assert!((s.zoom() - 1.0).abs() < 1e-9);

    // A scale would not be true with a perspective.
    tool(&mut p, "Perspective: near parts are larger");
    assert_eq!(scene(&mut p, tab).pixel_mm(), None);
    tool(&mut p, "Perspective: near parts are larger");
    assert!(scene(&mut p, tab).pixel_mm().is_some());

    // The window by a drag, for projections and for the curve.
    let old = scene(&mut p, tab).look.window;
    p.key_press(Key::W);
    p.step();
    drag(&mut p, PointerButton::Primary, middle, vec2(30.0, -30.0));
    let new = scene(&mut p, tab).look.window;
    assert!(new.width > old.width && new.center > old.center);
    p.key_press(Key::I);
    p.step();
    assert!(scene(&mut p, tab).look.invert);
    tool(&mut p, "Mode");
    click(&mut p, "VR");
    let old = scene(&mut p, tab).curve.window();
    drag(&mut p, PointerButton::Primary, middle, vec2(30.0, -30.0));
    let s = scene(&mut p, tab);
    assert!(s.curve.window().width > old.width);
    assert_eq!(s.look.window, new);
    let label = "Volume rendering. From the front";
    assert!(p.query_by_label(label).is_some());
    click(&mut p, "Mean");
    assert!(p.query_by_label("Mean. From the front").is_some());
}

#[test]
fn the_curve_and_the_crop_box_follow_the_mouse() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    tool(&mut p, "Mode");
    click(&mut p, "VR");
    let old = scene(&mut p, tab).curve.clone();
    tool(&mut p, "CLUT editor: opacity and colours over the values");
    // A click on free ground makes a point there.
    let field = p.get_by_label("Opacity curve").rect().shrink(5.0);
    let high = field.min + field.size() * vec2(0.6, 0.3);
    p.hover_at(high);
    for pressed in [true, false] {
        p.event(Event::PointerButton {
            pos: high,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    }
    let s = scene(&mut p, tab);
    assert_eq!(s.curve.opacity().len(), old.opacity().len() + 1);
    let Some(Chosen::Opacity(i)) = s.chosen else {
        panic!("the new point is not chosen");
    };
    let knot = s.curve.opacity()[i];
    assert!((knot.at - 0.6).abs() < 0.01 && (knot.opacity - 0.49).abs() < 0.02);
    drag(&mut p, PointerButton::Primary, high, vec2(0.0, 40.0));
    assert!(scene(&mut p, tab).curve.opacity()[i].opacity < 0.2);
    click(&mut p, "Remove this point (Delete)");
    let s = scene(&mut p, tab);
    assert_eq!((s.curve.opacity(), s.chosen), (old.opacity(), None));
    preset(&mut p, tab, "Skin");
    assert_ne!(scene(&mut p, tab).curve, old);
    tool(&mut p, "Window Level (W, or hold Alt)");
    choose(&mut p, "CLUT", "Hot");
    tool(&mut p, "3D Rotate (T, or hold Ctrl and Alt)");
    tool(&mut p, "Shading: light from the viewer on surfaces");

    // The handle on the left of the patient, seen from the front.
    tool(&mut p, "Crop box: drag its handles in the picture");
    let s = scene(&mut p, tab);
    assert!(s.crop_box().is_none() && s.marks().is_empty());
    let left = Side {
        axis: 0,
        high: true,
    };
    let handle = pixel_of(s, s.crop.middle(left, &s.whole));
    let from = at(s, handle);
    drag(&mut p, PointerButton::Primary, from, vec2(-60.0, 25.0));
    let s = scene(&mut p, tab);
    let now = pixel_of(s, s.crop.middle(left, &s.whole));
    assert!(
        (now[0] - handle[0] + 60.0).abs() < 1.0,
        "{now:?} {handle:?}"
    );
    assert!(s.crop_box().is_some());
    assert_eq!(letters(s), ["R", "L", "H", "F"], "nothing was turned");
    let label = "Volume rendering. From the front. Cropped: parts are hidden";
    p.step();
    assert!(p.query_by_label(label).is_some());
    tool(&mut p, "Whole volume");
    let s = scene(&mut p, tab);
    assert!(s.crop.on && s.crop_box().is_none());
}

#[test]
fn what_is_no_volume_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "One slice");
    let reason = window(&mut p, tab).error();
    assert!(reason.is_some_and(|r| !r.is_empty()));
    let title = "This series cannot be shown in 3D";
    assert!(p.query_by_label(title).is_some());
    p.key_press(Key::Escape);
    p.step();
    p.step();
    assert!(app(&mut p).features.volume3d.window(tab).is_none());

    // Too little memory, and enough of it.
    app(&mut p).with_features(|_, cx| cx.settings.mpr.memory_mb = 2);
    let tab = open(&mut p, 4000, "Straight");
    assert!(matches!(window(&mut p, tab).stage, Stage::Failed(_, true)));
    app(&mut p).with_features(|_, cx| cx.settings.mpr.memory_mb = 64);
    click(&mut p, "Try again");
    until(&mut p, "the second try", settled);
    scene(&mut p, tab);

    // Two volumes in one series, of which one is shown and named.
    let tab = open(&mut p, 4001, "Diffusion");
    assert!(
        p.query_by_label("This series holds several volumes")
            .is_some()
    );
    let label = match &window(&mut p, tab).stage {
        Stage::Parts(parts) => parts.label(1),
        _ => panic!("nobody was asked"),
    };
    click(&mut p, &label);
    until(&mut p, "the volume", settled);
    let notices = scene(&mut p, tab).notices();
    assert_eq!(notices, [format!("Only {label} of this series.")]);
    // The same again after a new start of the program.
    let saved = app(&mut p).features.volume3d.save();
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&saved, cx);
    });
    until(&mut p, "the windows", settled);
    assert_eq!(scene(&mut p, tab).notices(), notices);
}

#[test]
fn a_volume_is_loaded_once() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = series(&mut p, 4000, "Straight");
    app(&mut p).request(Request::To(Kind::Mpr, Command::OpenSeries(id)));
    p.step();
    until(&mut p, "MPR", |a| a.features.mpr.settled());
    let of_mpr = |p: &mut Program| {
        let scene = app(p).features.mpr.window(1).unwrap().scene().unwrap();
        Arc::downgrade(scene.base.volume.as_ref().unwrap())
    };
    let volume = of_mpr(&mut p);
    let [first, second] = [0; 2].map(|_| open(&mut p, 4000, "Straight"));
    for tab in [first, second] {
        let same = Arc::as_ptr(&scene(&mut p, tab).volume);
        assert_eq!(same, volume.as_ptr());
    }
    // It is counted once.
    p.step();
    let bytes = 104 * 104 * u64::from(data::SLICES) * 4;
    assert_eq!(app(&mut p).features.volume3d.used, bytes);
    // MPR goes, and the 3D windows keep it. It is freed with the last of them.
    app(&mut p).request(Request::Close(FeatureTab(Kind::Mpr, 1)));
    p.step();
    p.step();
    close(&mut p, first);
    assert_eq!(app(&mut p).features.volume3d.used, bytes);
    assert!(volume.upgrade().is_some());
    close(&mut p, second);
    assert!(volume.upgrade().is_none());
}

#[test]
fn a_new_start_brings_everything_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    s.turn([70.0, 20.0]);
    s.zoom_at(1.5, [10.0, 10.0]);
    s.set_perspective(true);
    s.mode = Mode::Volume;
    s.curve.drag(30.0, 10.0);
    s.curve.add_opacity(0.55);
    s.crop.on = true;
    s.set_side(
        Side {
            axis: 2,
            high: false,
        },
        0.3,
    );
    let before = s.save();
    let saved = app(&mut p).features.volume3d.save();
    let text = serde_json::to_string(&saved).unwrap();
    assert!(!text.contains("Example"), "no patient in the saved state");
    let saved: Value = serde_json::from_str(&text).unwrap();
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&saved, cx);
    });
    until(&mut p, "the window", settled);
    assert_eq!(scene(&mut p, tab).save(), before);
    // Broken values change nothing.
    let mut broken = saved.clone();
    broken[0]["scene"]["eye"]["mm"] = (-1.0).into();
    broken[0]["scene"]["curve"]["width"] = 0.0.into();
    broken[0]["scene"]["crop"]["low"] = serde_json::json!([2.0, 0.0, 0.0]);
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&broken, cx);
    });
    until(&mut p, "the window", settled);
    let s = scene(&mut p, tab);
    assert_eq!(letters(s), ["R", "L", "H", "F"]);
    assert!(s.crop.is_whole() && s.curve.is_usable());
}

// With an adapter

/// Large enough for the tools, and a quarter of the pixels of the usual window: what the tests
/// prove does not depend on the size, but the time on a software adapter does.
const SMALL: eframe::egui::Vec2 = vec2(640.0, 560.0);

pub fn gfx(p: &mut Program, pace: Pace) -> Option<MutexGuard<'static, ()>> {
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
    // As the program does.
    let software = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
    let pace = match software && pace.piece == Pace::HARDWARE.piece {
        true => Pace::SOFTWARE,
        false => pace,
    };
    let gfx = Gfx::new(&device, &queue, format, pace, wake).unwrap();
    p.set_size(SMALL);
    let ours = &mut app(p).features.volume3d;
    (ours.gfx, ours.has_gpu) = (Some(gfx), true);
    Some(guard)
}

/// Everything is a draft first, and full pictures come in many pieces, on every adapter.
pub const SLOW: Pace = Pace {
    piece: 1 << 20,
    large: 1 << 20,
    frame: 2 << 20,
    least: 1.0,
    work: Duration::ZERO,
    beyond: 1.0,
    draft: 1.0,
    moving: Duration::ZERO,
    quiet: 1.0,
    in_time: Duration::ZERO,
};

/// The picture as it is drawn, red, green, blue and alpha of each pixel.
pub fn screen(p: &mut Program, tab: u32) -> (Vec<u8>, [u32; 2]) {
    let gfx = app(p).features.volume3d.gfx.clone().unwrap();
    let s = scene(p, tab);
    let size = s.size();
    let shown = s.picture.shown().unwrap();
    let looks = match s.mode {
        Mode::Volume => plain(),
        _ => s.looks(&s.picture),
    };
    let images = shown.images();
    let viewport = size.map(f64::from);
    let tables = looks.tables(|i, o| gfx.clut(i, o));
    let params = display(&images, images[0].size(), viewport, &looks, |i, o| {
        tables.get(i, o)
    })
    .unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pixels = headless::render(&gfx.device, &gfx.queue, &params, size, format).unwrap();
    (pixels, size)
}

pub fn compare(p: &mut Program, tab: u32, what: &str) {
    compare_with(p, tab, what, 10);
}

/// Of a thousand pixels, more than `bright` must not be black.
fn compare_with(p: &mut Program, tab: u32, what: &str, least: usize) {
    let (shown, [width, _]) = screen(p, tab);
    let reference = scene(p, tab).reference(2).unwrap();
    let (mut wrong, mut bright) = (0, 0);
    for point in &reference.points {
        let i = (point.pixel[1] * width + point.pixel[0]) as usize * 4;
        let near = |(s, w): (&u8, &f64)| (f64::from(*s) - w * 255.0).abs() <= 2.5;
        wrong += usize::from(!shown[i..i + 3].iter().zip(&point.color).all(near));
        bright += usize::from(shown[i] > 40);
    }
    let all = reference.points.len();
    println!("{what}: {wrong} of {all} pixels differ");
    assert!(wrong * 200 <= all, "{what}: {wrong} of {all}");
    assert!(
        bright * 1000 > all * least,
        "{what}: {bright} of {all} are bright"
    );
}

#[test]
fn pictures_equal_the_reference() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    for name in ["Straight", "Tilted"] {
        let tab = open(&mut p, 4000, name);
        for mode in Mode::ALL {
            for perspective in [false, true] {
                let s = scene(&mut p, tab);
                s.mode = mode;
                // The smallest value is nearly always that of air.
                s.look.invert = mode == Mode::MinIp;
                // And the mean is mostly that of air.
                s.look.window = match mode {
                    Mode::Mean => viewer_types::Window {
                        center: -700.0,
                        width: 700.0,
                    },
                    _ => Look::of(&s.volume).window,
                };
                s.set_perspective(perspective);
                s.turn([50.0, 35.0]);
                s.crop.on ^= perspective;
                s.set_side(
                    Side {
                        axis: 1,
                        high: false,
                    },
                    0.2,
                );
                p.step();
                until(&mut p, "the full picture", settled);
                compare(&mut p, tab, &format!("{name}, {mode:?}, {perspective}"));
            }
        }
        close(&mut p, tab);
    }
}

/// Horos never draws the last two slices of a volume and puts the others one slice too far.
/// Here a marker that is only in the first slice and one only in the last are both on the
/// screen, where their DICOM positions are.
#[test]
fn the_first_and_the_last_slice_are_drawn_in_their_places() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    // Fractions of a millimetre need small pixels.
    p.set_size(vec2(1200.0, 800.0));
    let tab = open(&mut p, 4000, "Straight");
    for mode in [Mode::Mip, Mode::Volume] {
        for from in [
            ViewFrom::Anterior,
            ViewFrom::Left,
            ViewFrom::Feet,
            ViewFrom::Head,
        ] {
            let s = scene(&mut p, tab);
            s.mode = mode;
            s.look_from(from);
            // Only the markers are as bright as that.
            (s.look.window.center, s.look.window.width) = (2000.0, 200.0);
            s.curve.set_window(viewer_types::Window {
                center: 2000.0,
                width: 1000.0,
            });
            s.curve.shading = false;
            p.step();
            until(&mut p, "the full picture", settled);
            let (pixels, [width, _]) = screen(&mut p, tab);
            let s = scene(&mut p, tab);
            let mm = s.pixel_mm().unwrap();
            let markers = [data::FIRST, data::LAST].map(|m| pixel_of(s, m));
            let mut spots = [(0.0, [0.0; 2]); 2];
            for (i, rgba) in pixels.chunks(4).enumerate().filter(|(_, c)| c[0] > 100) {
                let at = [(i as u32 % width) as f64, (i as u32 / width) as f64];
                let far = markers.map(|m| (m[0] - at[0]).hypot(m[1] - at[1]) * mm);
                let nearest = usize::from(far[1] < far[0]);
                assert!(
                    far[nearest] < 6.0,
                    "{mode:?} {from:?}: {} mm off",
                    far[nearest]
                );
                let weight = f64::from(rgba[0]);
                spots[nearest].0 += weight;
                for k in 0..2 {
                    spots[nearest].1[k] += weight * at[k];
                }
            }
            for (name, (sum, at), marker) in [
                ("first", spots[0], markers[0]),
                ("last", spots[1], markers[1]),
            ] {
                assert!(sum > 0.0, "{mode:?} {from:?}: the {name} slice is missing");
                // Half of the outermost slices is drawn beyond their centres and fades to the
                // inside, so the middle of a spot is up to half a slice of 2 mm off. The
                // markers are drawn on whole pixels of 1.6 mm.
                let off = [0, 1].map(|k| (at[k] / sum - marker[k]) * mm);
                println!("{mode:?} {from:?}, {name} slice: {off:.2?} mm");
                assert!(
                    off.iter().all(|d| d.abs() < 1.0),
                    "{mode:?} {from:?} {name}: {off:?}"
                );
            }
        }
    }
}

#[test]
fn drafts_never_stay_and_letters_belong_to_the_picture() {
    move_and_rest(SLOW);
}

/// The same with drafts that are handed out in one go.
#[test]
fn drafts_that_are_timed_never_stay_either() {
    move_and_rest(Pace {
        moving: Pace::HARDWARE.moving,
        ..SLOW
    });
}

fn move_and_rest(pace: Pace) {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, pace) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let mark = |p: &mut Program| p.query_by_label_contains("Draft").is_some();
    for mode in [Mode::Mip, Mode::Volume] {
        let s = scene(&mut p, tab);
        s.mode = mode;
        s.look_from(ViewFrom::Anterior);
        let middle = at(s, s.size().map(|n| f64::from(n) / 2.0));
        p.step();
        until(&mut p, "the full picture", settled);
        assert!(!mark(&mut p));
        let press = |p: &mut Program, pos, pressed| {
            p.event(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            p.step();
        };
        p.hover_at(middle);
        press(&mut p, middle, true);
        let field = scene(&mut p, tab).camera().field;
        let (mut drafts, mut cameras) = (0, Vec::new());
        // It moves with the mouse, though the adapter gets little work. How many frames there
        // are from one picture to the next is up to the adapter, so the mouse goes on and on,
        // and never waits.
        let (began, mut moves) = (Instant::now(), 0);
        let mut last = middle;
        while moves < 25 || drafts <= 5 || cameras.len() <= 3 {
            let late = began.elapsed() > Duration::from_secs(120);
            let state = scene(&mut p, tab).state();
            assert!(!late, "{moves} moves, {} pictures: {state}", cameras.len());
            moves += 1;
            // There and back again, inside the window.
            let part = (moves + 24) % 48 - 24_i32;
            last = middle + vec2(9.0, 2.0) * part.abs() as f32;
            p.hover_at(last);
            p.step();
            let s = scene(&mut p, tab);
            let shown = s.picture.shown().expect("always a picture");
            drafts += u32::from(!shown.is_full());
            let camera = shown.wanted.camera;
            assert_eq!(s.seen(), camera);
            // Nothing but the mouse asks for another picture.
            assert_eq!((shown.wanted.size, camera.field), (s.size(), field));
            assert_eq!(s.letters(), super::eye::letters(&camera).unwrap());
            if cameras.last() != Some(&camera) {
                cameras.push(camera);
            }
        }
        println!("{mode:?}: {} pictures in {moves} frames", cameras.len());
        // The button is still down, but nothing moves.
        until(&mut p, "the full picture", settled);
        assert!(!mark(&mut p));
        let s = scene(&mut p, tab);
        assert_eq!(s.seen(), s.camera());
        assert!(s.picture.shown().is_some_and(Shown::is_full));
        compare(&mut p, tab, "after a drag");
        press(&mut p, last, false);
    }
    // A window needs no new picture.
    let s = scene(&mut p, tab);
    s.mode = Mode::Mip;
    p.step();
    until(&mut p, "the full picture", settled);
    scene(&mut p, tab).look.window.width *= 2.0;
    p.step();
    assert!(app(&mut p).features.volume3d.settled());
}

/// A thread hands out the full picture when nothing moves. It ends when something does, and
/// then no picture of the view before is taken for the present one.
#[test]
fn a_full_picture_at_rest_gives_way_to_the_next_view() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let pace = Pace {
        least: 0.01,
        work: Duration::from_millis(12),
        quiet: 1.5,
        ..SLOW
    };
    let Some(_guard) = gfx(&mut p, pace) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    for mode in [Mode::Mip, Mode::Volume] {
        scene(&mut p, tab).mode = mode;
        p.step();
        until(&mut p, "the full picture", settled);
        let mut interrupted = 0;
        for i in 0..200 {
            if interrupted == 5 {
                break;
            }
            scene(&mut p, tab).turn([20.0 + f64::from(i), 7.0]);
            let camera = scene(&mut p, tab).camera();
            let begun = Instant::now();
            loop {
                p.step();
                let picture = &scene(&mut p, tab).picture;
                let (rests, shown) = (picture.rests(), picture.shown().unwrap());
                if shown.is_full() && shown.wanted.camera == camera {
                    break;
                }
                // The first draft is there, and the thread is at work.
                if rests {
                    assert!(!shown.is_full() && shown.wanted.camera == camera);
                    interrupted += 1;
                    break;
                }
                assert!(begun.elapsed() < Duration::from_secs(60));
            }
        }
        assert_eq!(interrupted, 5, "{mode:?}");
        until(&mut p, "the full picture", settled);
        let s = scene(&mut p, tab);
        assert_eq!(s.seen(), s.camera());
        compare(&mut p, tab, "handed out by a thread");
    }
}

#[test]
fn a_full_adapter_closes_nothing_and_offers_less() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let empty = memory::used();
    // The volume has 104 x 104 x 70 values of four bytes.
    memory::set_budget(Some(empty + 1_500_000));
    let tab = open(&mut p, 4000, "Straight");
    assert!(p.query_by_label_contains("MB of graphics memory").is_some());
    memory::set_budget(Some(empty + 12_000_000));
    click(&mut p, "Use half the resolution");
    until(&mut p, "the coarser volume", settled);
    let s = scene(&mut p, tab);
    assert_eq!((s.detail, s.gpu_error()), (Detail::Coarser, None));
    assert!(s.marks().contains(&"Half resolution".to_owned()));
    p.step();
    p.step();
    let text = "half the resolution, because";
    assert!(p.query_by_label_contains(text).is_some());

    // Closed while the volume is on its way, everything comes back.
    memory::set_budget(None);
    close(&mut p, tab);
    for steps in [3, 10, 30] {
        let tab = start(&mut p, 4000, "Straight");
        for _ in 0..steps {
            p.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        close(&mut p, tab);
    }
    let started = Instant::now();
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
    let tab = open(&mut p, 4000, "Straight");
    assert!(!window(&mut p, tab).lost_device());
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    gfx.device.destroy();
    scene(&mut p, tab).turn([100.0, 0.0]);
    until(&mut p, "the loss", |a| {
        a.features.volume3d.window(tab).unwrap().lost_device()
    });
    assert!(p.query_by_label_contains("cannot be").is_some());
}

#[test]
fn a_click_finds_the_point_and_moves_mpr() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let id = series(&mut p, 4000, "Straight");
    let study = app(&mut p).with_features(|_, cx| {
        let library = cx.services.library;
        let uid = "2.25.301794261948172.4000";
        library.studies_by_study_instance_uid(uid).unwrap()[0].id
    });
    app(&mut p).request(Request::OpenStudy(study.unwrap(), Some(id)));
    until(&mut p, "the 2D viewer", |a| {
        let active = testing::view(a).and_then(|v| v.active());
        active.is_some_and(|c| c.row.id == id && c.is_placed())
    });
    // From the plane of the image that the 2D viewer shows.
    let off_image = |p: &mut Program, at: Vec3| {
        let content = testing::view(app(p)).unwrap().active().unwrap();
        let geometry = content.geometry();
        let plane = geometry.slices[content.viewport.state().frame].unwrap();
        plane.plane.patient_to_pixel(at).2.abs()
    };
    app(&mut p).request(Request::To(Kind::Mpr, Command::OpenSeries(id)));
    let ready = |a: &App| {
        a.features
            .mpr
            .window(1)
            .is_some_and(|w| w.scene().is_some())
    };
    until(&mut p, "the MPR window", ready);
    let crosshair = |p: &mut Program| {
        let scene = app(p).features.mpr.window(1).and_then(|w| w.scene());
        scene.unwrap().planes.get().crosshair()
    };
    let tab = open(&mut p, 4000, "Straight");
    // Nothing floats above the points.
    p.key_press(Key::J);
    p.run_steps(3);
    let press = |p: &mut Program, point| {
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
        p.step();
        scene(p, tab).marked.clone().expect("an answer")
    };
    let near = |a: Vec3, b: Vec3, mm: f64| (0..3).all(|i| (a[i] - b[i]).abs() < mm);
    for perspective in [false, true] {
        for from in [ViewFrom::Anterior, ViewFrom::Left, ViewFrom::Feet] {
            let s = scene(&mut p, tab);
            s.look_from(from);
            s.set_perspective(perspective);
            let back = s.camera().direction;
            // The front of the sphere, where the ray to its middle enters it.
            s.mode = Mode::Volume;
            s.curve = Curve::of(viewer_render::Preset::ALL[0], s.look.window).unwrap();
            s.curve.set_window(viewer_types::Window {
                center: 470.0,
                width: 20.0,
            });
            p.step();
            until(&mut p, "the picture", settled);
            let Marked::Point(at, _) = press(&mut p, data::SPHERE) else {
                panic!("the sphere was not found from {from:?}");
            };
            let depth: Vec3 = std::array::from_fn(|i| at[i] - data::SPHERE[i]);
            let depth = -viewer_types::dot(depth, back);
            assert!(
                (depth - data::SPHERE_RADIUS).abs() < 2.5,
                "{from:?} {perspective}: {depth}"
            );
            // A maximum is found inside, wherever that is on the ray.
            scene(&mut p, tab).mode = Mode::Mip;
            p.step();
            until(&mut p, "the picture", settled);
            for marker in [data::FIRST, data::LAST] {
                let Marked::Point(at, value) = press(&mut p, marker) else {
                    panic!("no marker from {from:?}");
                };
                assert!(near(at, marker, 3.6), "{from:?}: {at:?} {marker:?}");
                // At most half a voxel from it, when it is in the outermost ones.
                assert!(near(crosshair(&mut p), at, 1.1), "{from:?}: {at:?}");
                assert!(value.starts_with("3000"), "{value}");
                let off = off_image(&mut p, at);
                assert!(off < 1.1, "the 2D viewer is {off} mm away");
            }
        }
    }
    // Where nothing is, and where nothing can be said.
    let s = scene(&mut p, tab);
    s.look_from(ViewFrom::Anterior);
    s.set_perspective(false);
    p.step();
    until(&mut p, "the picture", settled);
    let beside = [96.0, 0.0, 70.0];
    let marked = press(&mut p, beside);
    assert!(matches!(marked, Marked::Nothing(_)), "{marked:?}");
    scene(&mut p, tab).mode = Mode::Mean;
    p.step();
    until(&mut p, "the picture", settled);
    assert!(matches!(press(&mut p, data::SPHERE), Marked::Nothing(_)));
    // It is offered with the other controls.
    p.key_press(Key::J);
    p.run_steps(4);
    click(&mut p, "Remove the mark");
    assert_eq!(scene(&mut p, tab).marked, None);
}

/// A curve or a crop box that shows more is more work, and that is known before the first draft of
/// it. The speed of a picture in which nearly everything was clear says nothing about it.
#[test]
fn a_curve_that_shows_more_is_known_to_be_more_work() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, SLOW) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let mut cost = |center| {
        let s = scene(&mut p, tab);
        s.mode = Mode::Volume;
        s.curve = Curve::of(viewer_render::Preset::ALL[0], s.look.window).unwrap();
        let width = 20.0;
        s.curve.set_window(viewer_types::Window { center, width });
        until(&mut p, "the picture", settled);
        let shown = scene(&mut p, tab).picture.shown().unwrap().wanted.clone();
        let costs = |w: &Wanted| [FULL, DRAFTS[0], DRAFTS[DRAFTS.len() - 1]].map(|q| w.cost(q));
        // It is the same when asked again.
        let again = scene(&mut p, tab).wanted(&gfx).unwrap();
        assert_eq!(costs(&shown), costs(&again));
        costs(&shown)
    };
    let (clear, dense) = (cost(1e6), cost(-1e6));
    eprintln!("samples with nothing and with all of it: {clear:?} {dense:?}");
    for (clear, dense) in clear.iter().zip(dense) {
        assert!(dense > 5 * clear, "{clear} {dense}");
    }
}

/// A click moves the crosshair of MPR, so it must never be answered from another picture than
/// the one that was clicked: not while shaders are made, not from a draft, not between two.
#[test]
fn a_click_belongs_to_the_picture_that_was_clicked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, SLOW) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let button = |p: &mut Program, pos, pressed| {
        p.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    };
    let place = |p: &mut Program| {
        let s = scene(p, tab);
        spot(s, pixel_of(s, data::SPHERE))
    };
    let answer = |p: &mut Program| {
        until(p, "the point", |a| {
            let scene = a.features.volume3d.window(tab).and_then(|w| w.scene());
            scene.is_some_and(|s| s.marked.is_some())
        });
        scene(p, tab).marked.take().unwrap()
    };
    let from_middle = |marked| match marked {
        Marked::Point(at, _) => std::array::from_fn::<f64, 3, _>(|i| at[i] - data::SPHERE[i]),
        Marked::Nothing(why) => panic!("{why}"),
    };
    // To the left is +x and to the back +y, so this is the front side of the sphere.
    let is_front =
        |d: Vec3| d[0].abs() < 1.0 && (d[1] + data::SPHERE_RADIUS).abs() < 2.5 && d[2].abs() < 1.0;
    let is_left =
        |d: Vec3| (d[0] - data::SPHERE_RADIUS).abs() < 2.5 && d[1].abs() < 1.0 && d[2].abs() < 1.0;

    // From the left as volume rendering, but its shader is not there yet.
    gfx.no_rendering.store(true, Ordering::Relaxed);
    let s = scene(&mut p, tab);
    let front = s.camera();
    s.look_from(ViewFrom::Left);
    s.mode = Mode::Volume;
    s.curve = Curve::of(viewer_render::Preset::ALL[0], s.look.window).unwrap();
    s.curve.set_window(viewer_types::Window {
        center: 470.0,
        width: 20.0,
    });
    for _ in 0..5 {
        p.step();
        assert!(!settled(app(&mut p)), "the picture is still the one before");
        assert!(!app(&mut p).features.volume3d.answered());
        let s = scene(&mut p, tab);
        assert_eq!(s.seen(), front);
        assert_eq!(s.title(), "MIP. From the front");
        assert_eq!(letters(s), ["R", "L", "H", "F"]);
    }
    // The answer is that of the picture which everybody still sees.
    let to = place(&mut p);
    p.hover_at(to);
    button(&mut p, to, true);
    button(&mut p, to, false);
    let found = from_middle(answer(&mut p));
    println!("seen from the left its depth would be {}", found[0]);
    assert!(is_front(found), "{found:?}");

    // The button goes down on this picture and up on the next one.
    // Not with events, as egui takes a long press for no click.
    let pixel = pixel_of(scene(&mut p, tab), data::SPHERE);
    scene(&mut p, tab).press(Some(pixel));
    gfx.no_rendering.store(false, Ordering::Relaxed);
    until(&mut p, "the picture", settled);
    assert_eq!(
        scene(&mut p, tab).title(),
        "Volume rendering. From the patient's left"
    );
    scene(&mut p, tab).pick(&gfx);
    assert!(matches!(answer(&mut p), Marked::Nothing(_)));

    // On a draft, while something else is wanted already.
    scene(&mut p, tab).look_from(ViewFrom::Anterior);
    until(&mut p, "a draft", |a| {
        let scene = a.features.volume3d.window(tab).and_then(|w| w.scene());
        scene.is_some_and(|s| s.seen() == front)
    });
    let s = scene(&mut p, tab);
    assert!(s.marks().iter().any(|m| m.starts_with("Draft")));
    s.look_from(ViewFrom::Left);
    let to = place(&mut p);
    p.hover_at(to);
    let pixel = pixel_of(scene(&mut p, tab), data::SPHERE);
    scene(&mut p, tab).press(Some(pixel));
    scene(&mut p, tab).pick(&gfx);
    let found = from_middle(answer(&mut p));
    assert!(is_front(found), "{found:?}");

    // And then the present one.
    until(&mut p, "the picture", settled);
    let to = place(&mut p);
    p.hover_at(to);
    button(&mut p, to, true);
    button(&mut p, to, false);
    let found = from_middle(answer(&mut p));
    assert!(is_left(found), "{found:?}");
}

/// The volume can get another place while the picture for it is still being made. A click then
/// belongs to what was under the pointer when the button went down.
#[test]
fn a_click_is_where_the_picture_was() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, SLOW) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let event = |p: &mut Program, pos, pressed| {
        p.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    };
    let found = |p: &mut Program| {
        until(p, "the point", |a| {
            let scene = a.features.volume3d.window(tab).and_then(|w| w.scene());
            scene.is_some_and(|s| s.marked.is_some())
        });
        match scene(p, tab).marked.take().unwrap() {
            Marked::Point(at, _) => [at[0], at[2]],
            Marked::Nothing(why) => panic!("{why}"),
        }
    };
    let is_there = |what: &str, [x, z]: [f64; 2]| {
        let [to_x, _, to_z] = data::SPHERE;
        assert!((x - to_x).hypot(z - to_z) < 1.0, "{what}: {x} {z}");
    };
    // No other picture can come from here on.
    gfx.no_rendering.store(true, Ordering::Relaxed);
    let s = scene(&mut p, tab);
    let then = s.size();
    s.mode = Mode::Volume;
    // The panel takes a part of the width: the old picture is smaller now, and in the middle.
    p.key_press(Key::X);
    p.run_steps(4);
    let to = |p: &mut Program| {
        let s = scene(p, tab);
        spot(s, pixel_of(s, data::SPHERE))
    };
    let s = scene(&mut p, tab);
    assert!(
        s.size() != then && s.seen_size() == then,
        "{:?} {then:?}",
        s.size()
    );
    s.tool = super::scene::Tool::Turn;
    // On the old picture at its new place.
    let pos = to(&mut p);
    p.hover_at(pos);
    event(&mut p, pos, true);
    p.step();
    event(&mut p, pos, false);
    p.step();
    is_there("moved before", found(&mut p));

    // The place changes between down and up.
    let pos = to(&mut p);
    event(&mut p, pos, true);
    p.step();
    p.set_size(SMALL - vec2(80.0, 30.0));
    p.step();
    assert!(to(&mut p).distance(pos) > 10.0);
    event(&mut p, pos, false);
    p.step();
    is_there("moved between", found(&mut p));

    // And in the frame in which the button goes down.
    let pos = to(&mut p);
    p.hover_at(pos);
    p.step();
    p.set_size(SMALL);
    event(&mut p, pos, true);
    p.step();
    assert!(to(&mut p).distance(pos) > 10.0);
    event(&mut p, pos, false);
    p.step();
    is_there("moved at the same time", found(&mut p));
    assert_eq!(scene(&mut p, tab).seen_size(), then);
    gfx.no_rendering.store(false, Ordering::Relaxed);
}

/// Until there is a picture for the new size, the old one is shown in its own shape, and all
/// that is drawn over it lies where it belongs in that.
#[test]
fn a_window_that_changes_keeps_its_picture() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    // Not even a draft fits into a frame.
    let slower = Pace {
        piece: 1 << 17,
        large: 1 << 17,
        frame: 1 << 16,
        ..SLOW
    };
    let Some(_guard) = gfx(&mut p, slower) else {
        return;
    };
    let size = vec2(500.0, 440.0);
    p.set_size(size);
    let tab = open(&mut p, 4000, "Straight");
    let old = scene(&mut p, tab).size();
    scene(&mut p, tab).mode = Mode::Volume;
    p.step();
    until(&mut p, "the picture", settled);
    let mut scaled = 0;
    for i in 1..=30 {
        p.set_size(size - vec2(2.0, 1.0) * i as f32);
        p.step();
        let s = scene(&mut p, tab);
        let then = s.picture.shown().expect("never black").wanted.size;
        let camera = s.seen();
        // The scale is that of the picture in both directions.
        let mm = s.pixel_mm().unwrap();
        assert!((mm - camera.field[1] / f64::from(then[1])).abs() < 1e-9);
        if then != s.size() {
            scaled += 1;
            assert!(
                s.marks()
                    .contains(&"Draft: small structures can be missing".to_owned())
            );
            let rect = eframe::egui::Rect::from_min_size(Pos2::ZERO, {
                let [w, h] = s.size();
                vec2(w as f32, h as f32)
            });
            let place = super::draw::shown_in(s, rect, 1.0);
            assert!(rect.expand(0.01).contains_rect(place));
            let shape = |w: f32, h: f32| w / h;
            let [w, h] = then.map(|n| n as f32);
            assert!((shape(place.width(), place.height()) / shape(w, h) - 1.0).abs() < 0.01);
        }
    }
    println!("{scaled} of 30 frames showed a picture of another size");
    assert!(scaled > 0);
    until(&mut p, "the picture", settled);
    let s = scene(&mut p, tab);
    assert_ne!(s.size(), old);
    assert_eq!(s.seen_size(), s.size());
    compare(&mut p, tab, "after a change of the size");
}

#[test]
fn presets_of_the_user_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    tool(&mut p, "Mode");
    click(&mut p, "VR");
    let s = scene(&mut p, tab);
    s.curve.drag(40.0, 25.0);
    s.curve.add_opacity(0.41);
    let mine = s.curve.clone();
    open_presets(&mut p, tab);
    p.get_by_label("Save as preset…").click();
    p.run_steps(3);
    p.event(Event::Text("Thin bone".into()));
    p.step();
    assert_eq!(scene(&mut p, tab).naming.as_deref(), Some("Thin bone"));
    click(&mut p, "Save");
    assert_eq!(scene(&mut p, tab).naming, None);
    // They are in the file, and nothing of the patient is.
    let library = folder.path().join("library");
    let file = library.join("viewer-settings.json");
    let saved = |_: &App| std::fs::read_to_string(&file).is_ok_and(|t| t.contains("Thin bone"));
    until(&mut p, "the settings", saved);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("Example") && !text.contains("EX-4000"));
    let again = crate::settings::Settings::load(&library).volume3d.presets;
    assert_eq!(again.len(), 1);

    preset(&mut p, tab, "Skin");
    assert_eq!(scene(&mut p, tab).curve.name, "Skin");
    preset(&mut p, tab, "Thin bone");
    let mut theirs = mine;
    theirs.name = "Thin bone".into();
    assert_eq!(scene(&mut p, tab).curve, theirs);
    // The same name replaces it.
    scene(&mut p, tab).naming = Some("Thin bone".into());
    preset(&mut p, tab, "Replace");
    let own = |p: &mut Program| {
        let own = app(p).with_features(|_, cx| cx.settings.volume3d.presets.len());
        own.unwrap()
    };
    assert_eq!(own(&mut p), 1);
    // It is of no use for other values than HU.
    let other = &crate::settings::Settings::load(&library).volume3d.presets[0];
    assert!(!other.is_for(false));
}

/// The images were seen with a window of soft tissues, with which vessels and bone would be
/// hidden in a rendering of CT.
#[test]
fn a_rendering_of_ct_takes_no_window_of_soft_tissues() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    tool(&mut p, "Mode");
    click(&mut p, "VR");
    let s = scene(&mut p, tab);
    let first = s.curve.clone();
    let of_images = |center, width, set| {
        let mut images = crate::feature::Planes::of(viewer_library::SeriesId(0));
        let window = viewer_types::Window { center, width };
        images.window = Some(viewer_engine::Windowing {
            window,
            function: viewer_types::VoiFunction::Linear,
        });
        images.set = set;
        (images, window)
    };
    let (soft, tissue) = of_images(40.0, 400.0, true);
    s.begin_with(&soft);
    assert_eq!((s.look.window, &s.curve), (tissue, &first));
    // The curve begins at 100 HU: vessels with contrast medium and bone are left.
    let (vessels, narrow) = of_images(350.0, 500.0, true);
    s.begin_with(&vessels);
    assert_eq!(s.curve.window(), narrow);
    // Not of the user, but of the files.
    s.curve = first.clone();
    s.begin_with(&of_images(350.0, 500.0, false).0);
    assert_eq!(s.curve, first);

    s.begin_with(&soft);
    // The tool opens what is set for it.
    click(&mut p, "Window Level (W, or hold Alt)");
    click(&mut p, "Use the window of the images");
    assert_eq!(scene(&mut p, tab).curve.window(), tissue);
    // Only the window has changed.
    assert_eq!(scene(&mut p, tab).curve.name, first.name);
}

/// The usual one lights nearly every sample.
#[test]
fn without_a_graphics_card_a_ct_begins_with_bone() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let usual = open(&mut p, 4000, "Straight");
    assert_eq!(scene(&mut p, usual).curve.name, "Muscles, vessels, bone");
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    crate::look::set_software(&p.ctx, true);
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    assert_eq!(s.curve.name, "Bone");
    // Another one can be chosen, and the beginning is bone again.
    s.look_at(viewer_render::Preset::CtMuscles).unwrap();
    assert_eq!(s.curve.name, "Muscles, vessels, bone");
    s.begin_afresh();
    assert_eq!(s.curve.name, "Bone");
}

/// The name of the preset is known until its form changes.
#[test]
fn the_preset_in_use_is_marked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    tool(&mut p, "Mode");
    click(&mut p, "VR");
    let marked = |p: &mut Program| {
        open_presets(p, tab);
        let names = ["Muscles, vessels, bone", "Bone", "Skin"];
        names.map(|n| {
            let node = p.get_by_label(n).accesskit_node();
            node.toggled() == Some(Toggled::True)
        })
    };
    assert_eq!(marked(&mut p), [true, false, false]);
    preset(&mut p, tab, "Skin");
    scene(&mut p, tab).drag_window(20.0, 5.0);
    assert_eq!(marked(&mut p), [false, false, true]);
    // It is there for the next time too.
    let saved = serde_json::to_string(&scene(&mut p, tab).save()).unwrap();
    let again = serde_json::from_str(&saved).unwrap();
    let s = scene(&mut p, tab);
    s.curve = super::curve::Curve::of(viewer_render::Preset::CtBone, s.look.window).unwrap();
    s.restore(&again);
    assert_eq!(s.curve.name, "Skin");
    s.curve.add_opacity(0.37);
    assert_eq!(marked(&mut p), [false; 3]);
}

/// What went well is said for some seconds, or until it is closed. What failed stays. The box
/// is as high as its text.
#[test]
fn messages_go_away_and_errors_stay() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    let there = |p: &Program, text: &str| p.query_by_label(text).is_some();
    let done = "The movie is saved.";
    let say = |p: &mut Program| {
        scene(p, tab).turning.said = Some(Ok(done.into()));
        p.run_steps(2);
        assert!(there(p, done));
    };
    say(&mut p);
    let told = crate::toolbar::floating::id(super::bar::NAME, tab).with("told");
    let box_of = |p: &Program| p.ctx.memory(|m| m.area_rect(told)).unwrap();
    p.run_steps(3);
    let text = p.get_by_label(done).rect();
    assert!(
        box_of(&p).height() < text.height() + 40.0,
        "{:?}",
        box_of(&p)
    );

    let wait = |p: &mut Program| {
        let from = p.ctx.input(|i| i.time);
        while p.ctx.input(|i| i.time) < from + 9.0 {
            p.step();
        }
    };
    wait(&mut p);
    assert!(!there(&p, done));
    // The same once more.
    scene(&mut p, tab).turning.said = None;
    p.step();
    say(&mut p);
    p.get_by_label("Close message").click();
    p.run_steps(3);
    assert!(!there(&p, done));

    let failed = "The disk is full.";
    scene(&mut p, tab).saving.said = Some(Err(failed.into()));
    p.run_steps(2);
    wait(&mut p);
    assert!(there(&p, failed));
}

/// Draws with the scissor. The tests' own `drag` has only two points.
fn draw_around(p: &mut Program, tab: u32, pixels: &[[f64; 2]]) {
    let s = scene(p, tab);
    let points: Vec<Pos2> = pixels.iter().map(|q| at(s, *q)).collect();
    let press = |p: &mut Program, pos, pressed| {
        p.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    };
    p.hover_at(points[0]);
    press(p, points[0], true);
    for point in &points[1..] {
        p.hover_at(*point);
        p.step();
    }
    press(p, points[points.len() - 1], false);
}

/// Even-odd, written once more. `None` for a point nearly on an edge.
fn inside(outline: &[[f64; 2]], p: [f64; 2]) -> Option<bool> {
    let mut hit = false;
    for (i, a) in outline.iter().enumerate() {
        let b = outline[(i + 1) % outline.len()];
        let (d, e) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
        let part = (d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-12);
        let part = part.clamp(0.0, 1.0);
        if (e[0] - part * d[0]).hypot(e[1] - part * d[1]) < 1e-6 {
            return None;
        }
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + d[0] * (p[1] - a[1]) / d[1] {
            hit = !hit;
        }
    }
    Some(hit)
}

fn hidden(p: &mut Program, tab: u32) -> u64 {
    scene(p, tab).cuts.state.voxels
}

#[test]
fn a_cut_hides_what_lies_under_the_outline() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    // With all tools of the side in reach.
    p.set_size(vec2(560.0, 800.0));
    let tab = open(&mut p, 4000, "Tilted");
    let mark = "Cut away: parts are hidden";
    for (perspective, mode, cropped) in [
        (false, Mode::Mip, false),
        (true, Mode::Volume, false),
        (false, Mode::Mean, true),
        (true, Mode::MinIp, true),
    ] {
        let s = scene(&mut p, tab);
        s.reset();
        s.set_perspective(perspective);
        s.mode = mode;
        s.look.invert = mode == Mode::MinIp;
        s.turn([60.0, 25.0]);
        s.crop.on = cropped;
        let side = Side {
            axis: 0,
            high: true,
        };
        s.set_side(side, 0.6);
        s.tool = super::scene::Tool::Scissor;
        p.step();
        until(&mut p, "the picture", settled);
        let s = scene(&mut p, tab);
        assert!(!s.marks().iter().any(|m| m == mark));
        let (view, [w, h]) = (s.view(), s.size().map(f64::from));
        // A hook, and an edge that crosses another one.
        let around = [
            [0.42, 0.3],
            [0.6, 0.35],
            [0.58, 0.62],
            [0.5, 0.45],
            [0.44, 0.7],
            [0.52, 0.72],
            [0.4, 0.5],
        ];
        draw_around(&mut p, tab, &around.map(|q| [q[0] * w, q[1] * h]));
        let s = scene(&mut p, tab);
        assert_eq!(s.view(), view, "nothing was turned");
        let outline = s.outline.as_ref().expect("an outline").points.clone();
        assert!(outline.len() >= 6, "{}", outline.len());
        p.key_press(Key::Delete);
        p.step();
        until(&mut p, "the cut", settled);
        p.step();
        assert!(p.query_all_by_label_contains(mark).count() > 0);

        let s = scene(&mut p, tab);
        assert_eq!(s.outline, None);
        let (grid, dims) = (*s.volume.grid(), s.dims());
        let edit = s.cuts.edit().expect("cuts");
        let (mut cut, mut wrong) = (0u64, 0);
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let voxel = [x, y, z].map(f64::from);
                    // A voxel of which a part is in the crop box can be seen.
                    let seen = !cropped || voxel[0] - 0.5 < 0.6 * f64::from(dims[0]) - 0.5 - 1e-6;
                    let to = grid.to_patient(voxel);
                    let pixel = view.camera.pixel_of(view.size, to).unwrap().unwrap();
                    let Some(under) = inside(&outline, pixel) else {
                        continue;
                    };
                    cut += u64::from(under && seen);
                    wrong += usize::from(edit.is_shown([x, y, z]) == (under && seen));
                }
            }
        }
        assert!(cut > 5000, "{cut}");
        assert_eq!(wrong, 0, "{mode:?} {perspective} {cropped}");
        // On the screen, too.
        compare_with(&mut p, tab, &format!("{mode:?} with a cut"), 5);

        p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        p.step();
        until(&mut p, "undo", settled);
        assert_eq!(hidden(&mut p, tab), 0);
        assert!(!scene(&mut p, tab).marks().iter().any(|m| m == mark));
        compare(&mut p, tab, &format!("{mode:?} after undo"));
        p.key_press_modifiers(Modifiers::COMMAND, Key::Y);
        p.step();
        until(&mut p, "redo", settled);
        assert!(hidden(&mut p, tab) >= cut);
        tool(&mut p, "Show everything");
        until(&mut p, "everything", settled);
        assert_eq!(hidden(&mut p, tab), 0);
    }
}

/// The keys of the scissor are those of Horos, and the buttons name them.
#[test]
fn keys_of_the_scissor() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    p.set_size(vec2(1000.0, 800.0));
    let tab = open(&mut p, 4000, "Straight");
    let [middle, side] = [[0.0, 0.0, 70.0], [40.0, 0.0, 70.0]];
    let outline = |p: &mut Program| {
        let s = scene(p, tab);
        s.tool = super::scene::Tool::Scissor;
        let [x, y] = pixel_of(s, middle);
        let points = [[-20.0, -20.0], [20.0, -20.0], [20.0, 20.0], [-20.0, 20.0]];
        s.outline = Some(super::scene::Outline {
            seen: s.view(),
            points: points.map(|q| [x + q[0], y + q[1]]).to_vec(),
        });
        p.run_steps(3);
    };
    let shown = |p: &mut Program, key: Key| {
        until(p, "the cut", |a| {
            let window = a.features.volume3d.window(tab).and_then(|w| w.scene());
            window.is_some_and(|s| !s.cuts.is_busy())
        });
        let s = scene(p, tab);
        assert!(s.outline.is_none(), "{key:?}: {:?}", s.cuts.said);
        let grid = *s.volume.grid();
        [middle, side].map(|at| {
            let voxel = grid.to_voxel(at).map(|v| v.round() as u32);
            s.cuts.edit().expect("cuts").is_shown(voxel)
        })
    };
    for (key, name, after) in [
        (Key::Delete, "Delete", [false, true]),
        (Key::Tab, "Tab", [true, true]),
        (Key::Backspace, "Delete", [false, true]),
        (Key::Enter, "Enter", [false, false]),
        (Key::Tab, "Tab", [true, false]),
    ] {
        outline(&mut p);
        assert!(p.query_all_by_label_contains(name).count() > 0, "{name}");
        p.key_press(key);
        p.run_steps(3);
        assert_eq!(shown(&mut p, key), after, "{key:?}");
        // Tab goes to no button, which Enter would then press.
        assert_eq!(p.ctx.memory(|m| m.focused()), None);
    }
}

#[test]
fn a_click_removes_bone_and_only_that() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    // With all tools of the side in reach.
    p.set_size(vec2(560.0, 800.0));
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    s.mode = Mode::Volume;
    s.look_from(ViewFrom::Anterior);
    s.turn([50.0, 40.0]);
    s.tool = super::scene::Tool::Connected;
    s.cutting.low = 600.0;
    p.step();
    until(&mut p, "the picture", settled);
    let press = |p: &mut Program, point| {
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
        until(p, "the answer", settled);
        // The answer begins the cut.
        p.step();
        until(p, "the cut", settled);
    };
    let shown = |p: &mut Program, point: Vec3| {
        let s = scene(p, tab);
        let voxel = s.volume.grid().to_voxel(point).map(|v| v.round() as u32);
        s.cuts.edit().unwrap().is_shown(voxel)
    };
    // The cube is 24 mm wide, and one voxel of 1.6 or 2 mm around it goes with it.
    press(&mut p, data::CUBE);
    let ml = scene(&mut p, tab).cuts.state.ml;
    assert!((13.0..24.0).contains(&ml), "{ml} ml");
    assert!(!shown(&mut p, data::CUBE) && shown(&mut p, data::SPHERE));
    assert!(shown(&mut p, data::FIRST) && shown(&mut p, data::LAST));
    compare(&mut p, tab, "without the cube");
    // What is too soft is not taken, and says why.
    press(&mut p, data::SPHERE);
    assert!(
        scene(&mut p, tab)
            .notices()
            .iter()
            .any(|n| n.contains("at any depth"))
    );
    assert_eq!(scene(&mut p, tab).cuts.state.ml, ml);
    // Only the sphere stays.
    scene(&mut p, tab).cutting.low = 450.0;
    p.step();
    click(&mut p, "Keep only this part");
    press(&mut p, data::SPHERE);
    assert!(shown(&mut p, data::SPHERE));
    assert!(!shown(&mut p, data::FIRST) && !shown(&mut p, [0.0, 30.0, 70.0]));
    assert_eq!(scene(&mut p, tab).cuts.state.undo, 2);
    // It covers half a percent of the picture.
    compare_with(&mut p, tab, "only the sphere", 3);
}

/// With a window in which soft tissue is half transparent, the click meets that first.
#[test]
fn a_click_goes_through_soft_tissue_to_the_bone_behind() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    p.set_size(vec2(560.0, 800.0));
    let tab = open(&mut p, 4000, "Straight");
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let s = scene(&mut p, tab);
    s.mode = Mode::Volume;
    s.look_from(ViewFrom::Anterior);
    s.curve.set_window(viewer_types::Window {
        center: 100.0,
        width: 400.0,
    });
    p.step();
    until(&mut p, "the picture", settled);
    let click_on = |p: &mut Program, point: Vec3| {
        let s = scene(p, tab);
        let pixel = pixel_of(s, point);
        s.press(Some(pixel));
        s.pick(&gfx);
        until(p, "the answer", settled);
        p.step();
        until(p, "the cut", settled);
        p.step();
    };
    // What a plain click marks is the skin.
    scene(&mut p, tab).tool = super::scene::Tool::Turn;
    click_on(&mut p, data::CUBE);
    let Some(Marked::Point(skin, _)) = scene(&mut p, tab).marked.clone() else {
        panic!("nothing was marked");
    };
    let front = data::CUBE[1] - 12.0;
    assert!(skin[1] < front - 10.0, "{skin:?}");

    let s = scene(&mut p, tab);
    s.tool = super::scene::Tool::Connected;
    s.cutting.low = 600.0;
    click_on(&mut p, data::CUBE);
    let s = scene(&mut p, tab);
    assert_eq!(s.notices(), [""; 0]);
    let ml = s.cuts.state.ml;
    assert!((13.0..24.0).contains(&ml), "{ml} ml");
    // The mark is on the first voxel of the cube, and that is what went.
    let Some(Marked::Point(at, value)) = s.marked.clone() else {
        panic!("nothing was marked");
    };
    assert!((at[1] - front).abs() < 2.0, "{at:?}");
    assert!((at[0] - data::CUBE[0]).abs() < 2.0 && (at[2] - data::CUBE[2]).abs() < 2.0);
    assert_eq!(value, "700.0 HU");
    let voxel = s.volume.grid().to_voxel(at).map(|v| v.round() as u32);
    assert!(!s.cuts.edit().unwrap().is_shown(voxel));
    // How much is hidden is said once.
    assert_eq!(p.query_all_by_label_contains("Hidden").count(), 1);

    // There is nothing like that behind the sphere, and what is outside the crop box or hidden
    // already does not count.
    click_on(&mut p, data::CUBE);
    let refused = |p: &mut Program| {
        let s = scene(p, tab);
        let told = s.notices().iter().any(|n| n.contains("at any depth"));
        assert!(told && s.marked.is_none() && s.cuts.state.ml == ml);
    };
    refused(&mut p);
    click_on(&mut p, data::SPHERE);
    refused(&mut p);
}

/// A thread hides something, so that no adapter is needed.
fn cut_middle(p: &mut Program, tab: u32) {
    let s = scene(p, tab);
    let (seen, [w, h]) = (s.view(), s.size().map(f64::from));
    let outline = [[0.4, 0.4], [0.6, 0.4], [0.6, 0.6], [0.4, 0.6]];
    s.cut(super::cuts::Action::Cut {
        seen,
        outline: outline.map(|q| [q[0] * w, q[1] * h]).to_vec(),
        cut: super::cuts::Cut::RemoveInside,
        deepest: None,
    });
    until(p, "the cut", settled);
    p.step();
}

#[test]
fn cuts_survive_a_new_start_or_say_that_they_did_not() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    cut_middle(&mut p, tab);
    let before = hidden(&mut p, tab);
    assert!(before > 1000);
    let file = window(&mut p, tab).cuts_file.clone();
    let bytes = std::fs::read(&file).unwrap();
    let again = |p: &mut Program| {
        let saved = app(p).features.volume3d.save();
        app(p).with_features(|f, cx| {
            f.volume3d.windows.clear();
            f.volume3d.restore(&saved, cx);
        });
        until(p, "the window", settled);
        p.step();
    };
    again(&mut p);
    assert_eq!(hidden(&mut p, tab), before);
    assert!(scene(&mut p, tab).notices().is_empty());

    // The same in a file of the user, and what is no such file.
    let own = folder.path().join("own.cuts");
    scene(&mut p, tab).cut(super::cuts::Action::Save(own.clone()));
    until(&mut p, "the file", settled);
    assert_eq!(std::fs::read(&own).unwrap(), bytes);
    tool(&mut p, "Show everything");
    until(&mut p, "everything", settled);
    assert_eq!(hidden(&mut p, tab), 0);
    assert!(!file.exists(), "there is nothing to keep");
    scene(&mut p, tab).cut(super::cuts::Action::Load(own.clone()));
    until(&mut p, "the file", settled);
    assert_eq!(hidden(&mut p, tab), before);
    let mut damaged = bytes.clone();
    damaged[60] ^= 1;
    std::fs::write(&own, &damaged).unwrap();
    scene(&mut p, tab).cut(super::cuts::Action::Load(own.clone()));
    until(&mut p, "the answer", settled);
    assert_eq!(hidden(&mut p, tab), before, "nothing was changed");
    let notices = scene(&mut p, tab).notices();
    assert!(notices[0].contains("damaged"), "{notices:?}");
    let other = open(&mut p, 4000, "Tilted");
    std::fs::write(&own, &bytes).unwrap();
    scene(&mut p, other).cut(super::cuts::Action::Load(own));
    until(&mut p, "the answer", settled);
    let notices = scene(&mut p, other).notices();
    assert!(
        notices.iter().any(|n| n.contains("another series")),
        "{notices:?}"
    );
    close(&mut p, other);

    // Damaged on the way: everything is shown, and that is said.
    std::fs::write(&file, &damaged).unwrap();
    again(&mut p);
    assert_eq!(hidden(&mut p, tab), 0);
    let notices = scene(&mut p, tab).notices();
    assert!(notices[0].contains("Everything is shown"), "{notices:?}");

    // It goes with its window, also when that was in an earlier run.
    cut_middle(&mut p, tab);
    assert!(file.exists());
    close(&mut p, tab);
    assert!(!file.exists());
    std::fs::write(&file, "old").unwrap();
    open(&mut p, 4000, "Straight");
    assert!(!file.exists());
}

#[test]
fn without_room_for_the_mask_nothing_hidden_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    memory::set_budget(Some(memory::used() + 1000));
    cut_middle(&mut p, tab);
    let title = "The cuts cannot be sent to the graphics device";
    assert!(p.query_by_label(title).is_some());
    assert!(hidden(&mut p, tab) > 0);
    memory::set_budget(None);
    click(&mut p, "Try again");
    until(&mut p, "the picture", settled);
    compare(&mut p, tab, "with the mask");
    // Half the resolution has a mask of its own.
    scene(&mut p, tab).send_again(Detail::Coarser);
    p.step();
    until(&mut p, "the coarser volume", settled);
    let s = scene(&mut p, tab);
    assert!(s.marks().contains(&"Cut away: parts are hidden".to_owned()));
    let (middle, corner) = (s.size().map(|n| n as usize / 2), 0);
    let (pixels, [w, _]) = screen(&mut p, tab);
    assert_eq!(
        pixels[(middle[1] * w as usize + middle[0]) * 4],
        pixels[corner]
    );
}

// Surfaces and pictures as files

/// What a file says and holds, read without `viewer-surface`.
struct Triangles {
    says: String,
    corners: Vec<[Vec3; 3]>,
}

impl Triangles {
    fn stl(bytes: &[u8]) -> Self {
        let number = |b: &[u8]| f64::from(f32::from_le_bytes(b.try_into().unwrap()));
        let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap());
        assert_eq!(bytes.len(), 84 + 50 * count as usize);
        let corner = |b: &[u8]| std::array::from_fn(|i| number(&b[4 * i..4 * i + 4]));
        let records = bytes[84..].as_chunks::<50>().0.iter();
        Self {
            says: String::from_utf8_lossy(&bytes[..80]).into_owned(),
            corners: records
                .map(|r| std::array::from_fn(|i| corner(&r[12 + 12 * i..])))
                .collect(),
        }
    }

    fn obj(text: &str) -> Self {
        let words = |start: &str| {
            let lines = text.lines().filter_map(|l| l.strip_prefix(start));
            let split = |l: &str| l.split(' ').map(|w| w.parse().unwrap()).collect();
            lines.map(split).collect::<Vec<Vec<f64>>>()
        };
        let places = words("v ");
        let corner = |n: &f64| std::array::from_fn(|i| places[*n as usize - 1][i]);
        Self {
            says: text.lines().take(2).collect::<Vec<_>>().join(" "),
            corners: words("f ")
                .iter()
                .map(|f| std::array::from_fn(|i| corner(&f[i])))
                .collect(),
        }
    }

    /// Every edge belongs to two triangles that run along it in opposite directions.
    fn is_closed(&self) -> bool {
        let mut edges = std::collections::HashMap::new();
        for t in &self.corners {
            let bits = t.map(|c| c.map(|v| (v as f32).to_bits()));
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                *edges.entry((bits[a], bits[b])).or_insert(0) += 1;
            }
        }
        let paired = |(e, n): (&([u32; 3], [u32; 3]), &i32)| edges.get(&(e.1, e.0)) == Some(n);
        !edges.is_empty() && edges.iter().all(paired)
    }

    /// In mm³. Negative when the triangles were inside out or the body mirrored.
    fn volume(&self) -> f64 {
        let each = |[a, b, c]: &[Vec3; 3]| viewer_types::dot(*a, viewer_types::cross(*b, *c));
        self.corners.iter().map(each).sum::<f64>() / 6.0
    }

    fn bounds(&self) -> [Vec3; 2] {
        let all = || self.corners.iter().flatten();
        [f64::min, f64::max].map(|f| {
            std::array::from_fn(|i| all().map(|c| c[i]).reduce(f).expect("there are triangles"))
        })
    }
}

fn make_surface(p: &mut Program, tab: u32) {
    scene(p, tab).make_surface();
    until(p, "the surface", settled);
    let s = scene(p, tab);
    assert!(s.surface.made.is_some(), "{:?}", s.surface.said);
}

/// As both kinds of files, which must hold the same.
fn written(p: &mut Program, tab: u32, folder: &Path) -> Triangles {
    let mesh = std::sync::Arc::clone(&scene(p, tab).surface.made.as_ref().unwrap().mesh);
    let [stl, obj] =
        [("a.stl", Format::StlBinary), ("a.obj", Format::Obj)].map(|(name, format)| {
            let path = folder.join(name);
            let control = viewer_surface::Control::default();
            mesh.export(&path, format, viewer_surface::Axes::Lps, &control)
                .unwrap();
            std::fs::read(path).unwrap()
        });
    let stl = Triangles::stl(&stl);
    let obj = Triangles::obj(std::str::from_utf8(&obj).unwrap());
    for file in [&stl, &obj] {
        assert!(file.says.contains("unit mm") && file.says.contains("LPS"));
        assert!(!file.says.contains("Example"), "{}", file.says);
        assert!(file.is_closed());
    }
    assert_eq!(stl.corners.len(), obj.corners.len());
    assert!((stl.volume() / obj.volume() - 1.0).abs() < 1e-6);
    stl
}

/// A box of 48 x 48 x 68 mm whose faces lie between voxels, so its surface is known exactly.
#[test]
fn a_surface_has_the_size_and_the_place_of_the_body() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = start(&mut p, 4001, "Diffusion");
    until(&mut p, "the choice", settled);
    p.step();
    p.get_by_label_contains("800").click();
    p.step();
    until(&mut p, "the volume", |a| {
        let window = a.features.volume3d.window(tab);
        window.is_some_and(|w| w.scene().is_some())
    });
    let s = scene(&mut p, tab);
    // Half of the 200 inside, with nothing outside.
    s.how.value = 100.0;
    make_surface(&mut p, tab);
    let file = written(&mut p, tab, folder.path());
    let [low, high] = file.bounds();
    let expected: [Vec3; 2] = [[-16.0, -32.0, 14.0], [32.0, 16.0, 82.0]];
    for i in 0..3 {
        assert!((low[i] - expected[0][i]).abs() < 1e-3, "{low:?}");
        assert!((high[i] - expected[1][i]).abs() < 1e-3, "{high:?}");
    }
    // Its edges are cut off by half a voxel, which is a third of a percent.
    let body = 48.0 * 48.0 * 68.0;
    println!("box: {:.0} mm3 of {body} in the file", file.volume());
    assert!((-0.005..=0.0).contains(&(file.volume() / body - 1.0)));
    let made = scene(&mut p, tab).surface.made.as_ref().unwrap();
    assert!((made.stats.volume_mm3.unwrap() / file.volume() - 1.0).abs() < 1e-5);
    assert!(made.is_exact() && made.stats.closed);
}

/// Of a real cube and a real ball in slices of 2 mm, straight and with a leaning gantry.
#[test]
fn surfaces_of_leaning_slices_are_not_bent() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let ball = 4.0 / 3.0 * std::f64::consts::PI * data::SPHERE_RADIUS.powi(3);
    for name in ["Straight", "Tilted"] {
        let tab = open(&mut p, 4000, name);
        for (what, middle, half, volume) in [
            ("cube", data::CUBE, 12.0, 24f64.powi(3)),
            ("ball", data::SPHERE, data::SPHERE_RADIUS, ball),
        ] {
            // Only what is near it, by the crop box.
            let s = scene(&mut p, tab);
            let slices = std::sync::Arc::clone(&s.volume);
            let grid = slices.grid();
            let (at, dims) = (grid.to_voxel(middle), grid.dims());
            s.crop = Crop::whole(true);
            for axis in 0..3 {
                let n = f64::from(dims[axis]);
                let reach = half + 9.0;
                let mut step = [0.0; 3];
                step[axis] = 1.0;
                let (a, b) = (grid.to_patient([0.0; 3]), grid.to_patient(step));
                let mm = (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
                for (high, sign) in [(false, -1.0), (true, 1.0)] {
                    let to = (at[axis] + 0.5 + sign * reach / mm) / n;
                    s.set_side(Side { axis, high }, to);
                }
            }
            s.how.value = 270.0;
            s.how.parts = Parts::Largest;
            // The sliders round the crop box.
            p.step();
            p.step();
            make_surface(&mut p, tab);
            let file = written(&mut p, tab, folder.path());
            let [low, high] = file.bounds();
            let part = file.volume() / volume - 1.0;
            println!(
                "{name} {what}: {:.1} % of its volume, {low:.1?} to {high:.1?}",
                100.0 * part
            );
            assert!(part.abs() < 0.12, "{name} {what}: {part}");
            for i in 0..3 {
                // Within a voxel, which is 2 mm at most.
                assert!(
                    (low[i] - middle[i] + half).abs() < 2.0,
                    "{name} {what} {low:?}"
                );
                assert!(
                    (high[i] - middle[i] - half).abs() < 2.0,
                    "{name} {what} {high:?}"
                );
                assert!(((low[i] + high[i]) / 2.0 - middle[i]).abs() < 1.0);
            }
            assert!(scene(&mut p, tab).surface.made.as_ref().unwrap().part);
        }
        close(&mut p, tab);
    }
}

#[test]
fn a_surface_is_of_what_is_shown_and_says_when_it_is_not_exact() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    assert_eq!(scene(&mut p, tab).how.value, 300.0);
    scene(&mut p, tab).panel = Some(super::scene::Panel::Surface);
    make_surface(&mut p, tab);
    let made = scene(&mut p, tab).surface.made.as_ref().unwrap();
    let (triangles, exact) = (made.stats.triangles, made.warning());
    assert!(!exact.contains("not true"), "{exact}");
    // Another value, and it is of the past.
    scene(&mut p, tab).how.value = 400.0;
    p.step();
    assert!(scene(&mut p, tab).surface.made.is_none());
    let s = scene(&mut p, tab);
    s.how.value = 300.0;
    s.how.smooth = true;
    s.how.reduce = Some(0.2);
    make_surface(&mut p, tab);
    let made = scene(&mut p, tab).surface.made.as_ref().unwrap();
    assert!(made.stats.triangles < triangles / 2);
    assert!(made.stats.closed && made.warning().contains("not true to measure"));
    p.step();
    // Beside the choice and beside the result.
    assert_eq!(
        p.query_all_by_label_contains("not true to measure").count(),
        2
    );
    // The crop box counts as well.
    let s = scene(&mut p, tab);
    s.crop.on = true;
    s.set_side(
        Side {
            axis: 0,
            high: true,
        },
        0.5,
    );
    p.step();
    assert!(scene(&mut p, tab).surface.made.is_none());
    // Nothing is that dense.
    scene(&mut p, tab).how.value = 3000.5;
    scene(&mut p, tab).make_surface();
    until(&mut p, "the answer", settled);
    let said = scene(&mut p, tab).surface.said.clone();
    assert!(matches!(said, Some(Err(_))), "{said:?}");
    // It stops when told.
    let s = scene(&mut p, tab);
    s.how.value = 300.0;
    s.make_surface();
    s.surface.cancel();
    until(&mut p, "the end", settled);
    let s = scene(&mut p, tab);
    assert!(s.surface.made.is_some() || matches!(s.surface.said, Some(Ok(_))));
}

#[test]
fn no_file_is_replaced_without_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let there = folder.path().join("mine.stl");
    std::fs::write(&there, "mine").unwrap();
    // The dialog has asked about this one.
    assert_eq!(with_extension(&there, "stl"), Ok(there.clone()));
    assert_eq!(
        with_extension(&folder.path().join("A.STL"), "stl"),
        Ok(folder.path().join("A.STL"))
    );
    // And about `mine`, but not about `mine.stl`.
    let e = with_extension(&folder.path().join("mine"), "stl").unwrap_err();
    assert!(e.contains("already") && !e.contains("mine"), "{e}");
    let new = with_extension(&folder.path().join("v1.2"), "stl");
    assert_eq!(new, Ok(folder.path().join("v1.2.stl")));
    assert_eq!(std::fs::read(&there).unwrap(), b"mine");
}

/// A film and a file are written while the window goes on to other pictures.
#[test]
fn a_picture_that_is_being_saved_stays_as_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    scene(&mut p, tab).mode = Mode::Volume;
    for how in [super::stereo::How::Off, super::stereo::How::SideBySide] {
        scene(&mut p, tab).stereo.how = how;
        let mut waiting = Vec::new();
        for from in [
            ViewFrom::Left,
            ViewFrom::Anterior,
            ViewFrom::Head,
            ViewFrom::Right,
            ViewFrom::Posterior,
        ] {
            scene(&mut p, tab).look_from(from);
            p.step();
            until(&mut p, "the picture", settled);
            let drawing = scene(&mut p, tab).drawing(&gfx, 1.0, None).unwrap();
            // For a page that writes the text itself, and with the text.
            let now = [drawing.bare(), drawing.pixels(&gfx)].map(|p| p.unwrap().rgb);
            waiting.push((from, drawing, now));
        }
        assert!(waiting[0].2 != waiting[1].2);
        for (from, drawing, then) in waiting {
            let late = [drawing.bare(), drawing.pixels(&gfx)].map(|p| p.unwrap().rgb);
            assert!(late == then, "{from:?}, {how:?}");
        }
    }
}

#[test]
fn pictures_are_saved_with_letters_and_warnings_and_names_only_by_choice() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    // A picture that is of the past or a draft is not saved.
    let s = scene(&mut p, tab);
    s.look_from(ViewFrom::Left);
    s.mode = Mode::Volume;
    // It would be in the corner of the names.
    s.appearance.cube = false;
    assert!(s.drawing(&gfx, 1.0, None).is_none());
    p.step();
    until(&mut p, "the picture", settled);

    let (bare, [width, height]) = screen(&mut p, tab);
    let s = scene(&mut p, tab);
    let plain = s.drawing(&gfx, 1.0, None).unwrap();
    let named = s.drawing(&gfx, 1.0, Some("Example Solid")).unwrap();
    assert!(!plain.about.named && named.about.named);
    assert!(
        plain
            .about
            .marks
            .contains(&"Not for diagnostic use".to_owned())
    );
    assert_eq!(plain.about.directions, Some(["P", "F"].map(str::to_owned)));
    let [plain_pixels, named_pixels] = [&plain, &named].map(|d| d.pixels(&gfx).unwrap());
    assert_eq!(plain_pixels.size, [width, height]);
    // How many pixels of a part differ from the picture alone.
    let written = |pixels: &Pixels, [x, y, w, h]: [u32; 4]| {
        let same = |i: usize| (0..3).all(|c| pixels.rgb[i * 3 + c].abs_diff(bare[i * 4 + c]) <= 1);
        let all = (y..y + h).flat_map(|y| (x..x + w).map(move |x| (y * width + x) as usize));
        all.filter(|i| !same(*i)).count()
    };
    let (mx, my) = (width / 2, height / 2);
    for (what, part) in [
        ("left letter", [0, my - 12, 24, 24]),
        ("right letter", [width - 24, my - 12, 24, 24]),
        // Below the title and the window, which reach the middle of this narrow picture.
        ("upper letter", [mx - 6, 34, 12, 16]),
        ("lower letter", [mx - 12, height - 26, 24, 26]),
        ("title", [0, 0, 120, 24]),
        ("not for diagnostic use", [mx - 60, 40, 120, 24]),
    ] {
        assert!(written(&plain_pixels, part) > 8, "{what}");
    }
    // Names are in the corner at the right, or nothing is.
    let corner = [width - 120, 0, 120, 26];
    assert_eq!(written(&plain_pixels, corner), 0);
    assert!(written(&named_pixels, corner) > 100);
    // The picture itself is that of the screen.
    let middle = [mx - 60, my - 60, 120, 120];
    assert_eq!(written(&plain_pixels, middle), 0);

    let file = folder.path().join("picture.png");
    write_png(&file, &plain_pixels).unwrap();
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut back = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut back).unwrap();
    assert_eq!(back, plain_pixels.rgb);
    if let Some(folder) = std::env::var_os("VIEWER_3D_SAVED") {
        for (name, pixels) in [("plain.png", &plain_pixels), ("named.png", &named_pixels)] {
            write_png(&Path::new(&folder).join(name), pixels).unwrap();
        }
    }

    // Two of them in the study are one series.
    let study = scene(&mut p, tab).ids.unwrap().0;
    let pictures = |p: &mut Program| {
        let library = app(p).library().unwrap().clone();
        let all = library.series(study).unwrap();
        all.into_iter()
            .filter(|s| s.description == "3D pictures")
            .collect::<Vec<_>>()
    };
    assert!(pictures(&mut p).is_empty());
    for (i, named) in [false, true].into_iter().enumerate() {
        let gfx = gfx.clone();
        let saved = app(&mut p).with_features(|f, cx| {
            let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
            let ids = scene.ids.unwrap();
            let drawing = scene.drawing(&gfx, 1.0, named.then_some("Example Solid"));
            scene.save_in_study(drawing.unwrap(), &gfx, &cx.services, ids)
        });
        assert_eq!(saved, Some(Ok(())));
        until(&mut p, "the picture in the study", settled);
        let said = scene(&mut p, tab).saving.said.clone();
        assert!(matches!(said, Some(Ok(_))), "{said:?}");
        let series = pictures(&mut p);
        assert_eq!((series.len(), series[0].image_count as usize), (1, i + 1));
        let files = app(&mut p)
            .library()
            .unwrap()
            .clone()
            .series_files(series[0].id)
            .unwrap();
        let mut found = Vec::new();
        for file in &files {
            let file = DicomFile::open(&file.path).unwrap();
            super::save::is_complete(&file);
            let text = |tag| {
                let element = file.data_set().get(tag);
                element.map(|e| e.to_str().unwrap().trim().to_owned())
            };
            assert_eq!(
                text(tags::IMAGE_TYPE).as_deref(),
                Some("DERIVED\\SECONDARY")
            );
            assert_eq!(text(tags::PATIENT_ID).as_deref(), Some("EX-4000"));
            assert_eq!(text(tags::PATIENT_ORIENTATION).as_deref(), Some("P\\F"));
            let about = text(tags::DERIVATION_DESCRIPTION).unwrap();
            assert!(about.contains("Not for diagnostic use"), "{about}");
            // Nobody can measure in it.
            assert_eq!(text(tags::PIXEL_SPACING), None);
            found.push(text(tags::BURNED_IN_ANNOTATION).unwrap_or_default());
        }
        found.sort();
        // The images do not say whether there are names in them.
        assert_eq!(found, if named { vec!["", "YES"] } else { vec![""] });
    }
}

/// The volume fills the window at the start, and would have another size from each side.
#[test]
fn a_turning_film_keeps_the_size_of_a_volume_that_fills_the_window() {
    use crate::movie::Format;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    p.set_size(vec2(560.0, 800.0));
    let tab = open(&mut p, 4000, "Straight");
    until(&mut p, "the picture", settled);
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let to = folder.path().join("films");
    std::fs::create_dir(&to).unwrap();
    let s = scene(&mut p, tab);
    let (eye, size, body) = (s.eye, s.size(), s.body);
    let field = |part: f64| {
        let mut eye = eye;
        eye.turn_by(part * std::f64::consts::TAU, false, &body);
        eye.camera(&body, size).field[0]
    };
    assert!(
        (field(0.125) / field(0.0) - 1.0).abs() > 0.05,
        "the size of the window decides nothing here"
    );
    let done = app(&mut p).with_features(|f, cx| {
        let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
        scene.turning.count = 8;
        scene.film(
            (Goal::File(to.clone(), Format::Png), Route::Turn),
            1.0,
            None,
            &gfx,
            &cx.services,
        )
    });
    assert_eq!(done, Some(Ok(())));
    until(&mut p, "the movie", |a| {
        let window = a.features.volume3d.window(tab).unwrap();
        !window.scene().unwrap().turning.is_busy()
    });
    let s = scene(&mut p, tab);
    assert_eq!(s.turning.said, Some(Ok("The movie is saved.".into())));
    assert_eq!(s.eye, eye);
    assert_eq!(std::fs::read_dir(to.join("Movie")).unwrap().count(), 8);
}

#[test]
fn a_turning_film_has_full_pictures_and_ends_where_it_began() {
    use crate::movie::Format;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    until(&mut p, "the picture", settled);
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let to = folder.path().join("films");
    std::fs::create_dir(&to).unwrap();
    let begin = |p: &mut Program| {
        let done = app(p).with_features(|f, cx| {
            let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
            scene.turning.count = 8;
            scene.turning.slow = Duration::from_millis(100);
            scene.film(
                (Goal::File(to.clone(), Format::Png), Route::Turn),
                1.0,
                None,
                &gfx,
                &cx.services,
            )
        });
        assert_eq!(done, Some(Ok(())));
    };
    let s = scene(&mut p, tab);
    let (eye, drawing) = (s.eye, s.drawing(&gfx, 1.0, None).unwrap());
    let first = drawing.pixels(&gfx).unwrap();
    begin(&mut p);
    let idle = |a: &App| {
        let window = a.features.volume3d.window(tab).unwrap();
        !window.scene().unwrap().turning.is_busy()
    };
    until(&mut p, "the movie", idle);
    let s = scene(&mut p, tab);
    assert_eq!(s.turning.said, Some(Ok("The movie is saved.".into())));
    assert_eq!(s.eye, eye);
    let read = |n: usize| {
        let path = to.join("Movie").join(format!("{n:04}.png"));
        let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut rgb).unwrap();
        rgb
    };
    let all: Vec<_> = (1..=8).map(read).collect();
    assert_eq!(std::fs::read_dir(to.join("Movie")).unwrap().count(), 8);
    if first.size.iter().all(|n| n % 2 == 0) {
        assert!(
            all[0] == first.rgb,
            "the first one is what was on the screen"
        );
    }
    for i in 1..8 {
        assert!(all[i] != all[i - 1], "picture {i} is turned");
    }
    // Each is the one of its angle, with its text, although the disk was slower than the window.
    let mut held = eye;
    held.hold(&scene(&mut p, tab).body, first.size);
    for (i, film) in all.iter().enumerate() {
        let s = scene(&mut p, tab);
        s.eye = held;
        let angle = i as f64 / 8.0 * std::f64::consts::TAU;
        s.eye.turn_by(angle, false, &s.body);
        until(&mut p, "the picture", settled);
        let drawing = scene(&mut p, tab).drawing(&gfx, 1.0, None).unwrap();
        let wanted = super::turning::even(drawing.pixels(&gfx).unwrap());
        assert!(*film == wanted.rgb, "picture {i} is another one");
    }
    scene(&mut p, tab).eye = eye;
    until(&mut p, "the picture", settled);
    if let Some(folder) = std::env::var_os("VIEWER_3D_SAVED") {
        for n in [1, 2, 3, 5] {
            let name = format!("{n:04}.png");
            let from = to.join("Movie").join(&name);
            std::fs::copy(from, Path::new(&folder).join(name)).unwrap();
        }
    }

    testing::open_menu(&mut p, "Movie Export");
    p.run_steps(3);
    assert!(p.query_by_label_contains("Save as movie").is_some());
    for text in ["180°", "Vertical"] {
        p.get_by_label(text).click();
        p.run_steps(3);
    }
    let way = super::turning::Way {
        half: true,
        vertical: true,
    };
    assert_eq!(scene(&mut p, tab).turning.way, way);
    // The fewest that can be chosen.
    scene(&mut p, tab).turning.count = 12;
    p.run_steps(2);
    p.get_by_label("Add turning to the study").click();
    p.run_steps(2);
    until(&mut p, "the series", idle);
    let s = scene(&mut p, tab);
    let said = s.turning.said.clone().unwrap().unwrap();
    assert!(said.contains("in the study"), "{said}");
    assert_eq!(s.eye, eye);
    until(&mut p, "the study", |a| a.browser.settled());
    let made = series(&mut p, 4000, "3D turning");
    let images = app(&mut p).with_features(|_, cx| cx.services.library.frames(made).unwrap().len());
    assert_eq!(images, Some(12));
    scene(&mut p, tab).turning.way = Default::default();

    // Another look in the middle of it: no film rather than a wrong one.
    until(&mut p, "the picture", settled);
    begin(&mut p);
    let two = |a: &App| {
        let window = a.features.volume3d.window(tab).unwrap();
        let progress = window.scene().unwrap().turning.progress();
        progress.is_none_or(|p| p[0] >= 2)
    };
    until(&mut p, "two pictures", two);
    assert!(p.query_by_label("Stop the movie").is_some());
    scene(&mut p, tab).mode = Mode::Mean;
    until(&mut p, "the end", idle);
    let s = scene(&mut p, tab);
    let said = s.turning.said.clone().unwrap().unwrap_err();
    assert!(said.contains("was changed"), "{said}");
    assert_eq!(s.eye, eye);
    assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1);
}

#[test]
fn the_ruler_is_as_long_as_its_label_says() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    for scale in [1.0, 2.0] {
        p.set_pixels_per_point(scale);
        for zoom in [1.0, 5.0, 0.1] {
            let s = scene(&mut p, tab);
            s.reset();
            s.look_from(ViewFrom::Left);
            let [w, h] = s.size().map(|n| f64::from(n) / 2.0);
            s.zoom_at(zoom, [w, h]);
            p.run_steps(4);
            let all = p.ctx.content_rect();
            let rulers = testing::rulers(&p, all);
            assert_eq!(rulers.len(), 1, "{rulers:?}");
            let (ends, label) = rulers[0];
            let s = scene(&mut p, tab);
            // Two points of the patient, across the direction of view.
            let center = s.whole.center;
            let ahead = [center[0], center[1] + 10.0, center[2]];
            let [a, b] = [center, ahead].map(|c| pixel_of(s, c));
            let pixels = (a[0] - b[0]).hypot(a[1] - b[1]);
            let mm = f64::from(ends[0].distance(ends[1]) * scale) / pixels * 10.0;
            println!("{mm:.3} mm, label {label} mm");
            assert!((mm / label - 1.0).abs() < 2e-3, "{mm} and {label}");
        }
    }
}

/// The page for the paper writes names and warnings itself, so the picture comes without text.
#[test]
fn a_picture_for_the_paper_is_that_of_the_screen_without_text() {
    use crate::made::To;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 4000, "Straight");
    let s = scene(&mut p, tab);
    // Not while a picture is on its way.
    s.look_from(ViewFrom::Left);
    s.mode = Mode::Volume;
    let ask = Command::HandOn(tab, To::Paper);
    app(&mut p).request(Request::To(Kind::Volume3d, ask));
    p.step();
    let refused = scene(&mut p, tab).saving.said.clone();
    assert!(refused.unwrap().unwrap_err().contains("not finished"));
    assert!(app(&mut p).features.print.pages.is_empty());
    until(&mut p, "the picture", settled);

    let (screen, [width, height]) = screen(&mut p, tab);
    let ask = Command::HandOn(tab, To::Paper);
    app(&mut p).request(Request::To(Kind::Volume3d, ask));
    until(&mut p, "the pages", |a| {
        let pages = &a.features.print.pages;
        pages.values().last().is_some_and(|p| p.settled())
    });
    let library = app(&mut p).library().unwrap().clone();
    let page = app(&mut p).features.print.pages.values().last().unwrap();
    assert_eq!((page.trouble(), page.pages()), (None, 1));
    let made = page.made.clone().unwrap();
    let all = made.collect(&library, &Default::default()).unwrap();
    let picture = &all.pictures[0];
    let header = &picture.header;
    assert_eq!([header.width, header.height], [width, height]);
    // A length in a projection is not one in the patient.
    assert_eq!((header.pixel_spacing, header.geometry), (None, None));
    let maker = picture.maker.as_ref().unwrap();
    let frame = maker.make(&viewer_engine::DicomSource::default(), &Default::default());
    let viewer_types::Pixels::Rgba8(rgba) = &frame.unwrap().frame.pixels else {
        panic!("no colours");
    };
    let same = |(a, b): (&[u8], &[u8])| (0..3).all(|i| a[i].abs_diff(b[i]) <= 1);
    assert!(rgba.chunks(4).zip(screen.chunks(4)).all(same));
    assert!(rgba.chunks(4).any(|v| v[0] > 100));
}

/// As in Horos a series is as it was left: view, curve, crop, cuts and path. Rendering and
/// projection have their own, and "Begin afresh" forgets all of it.
#[test]
fn a_series_is_as_it_was_left() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let rendering = |p: &mut Program| {
        let command = Command::OpenRendering(series(p, 4000, "Straight"));
        app(p).request(Request::To(Kind::Volume3d, command));
        p.step();
        let tab = app(p).features.volume3d.last;
        until(p, "3D", |a| {
            let volumes = &a.features.volume3d;
            let window = volumes.window(tab).and_then(Window::scene);
            volumes.answered() && window.is_some_and(|s| !s.cuts.is_busy())
        });
        p.run_steps(3);
        tab
    };
    let first = rendering(&mut p);
    let fresh = scene(&mut p, first).save_kept();
    assert!(!scene(&mut p, first).as_left);

    let s = scene(&mut p, first);
    s.look_from(ViewFrom::Left);
    s.zoom_at(2.0, [100.0, 80.0]);
    s.curve.set_window(viewer_types::Window {
        center: 321.0,
        width: 456.0,
    });
    s.crop.on = true;
    s.set_side(
        Side {
            axis: 0,
            high: false,
        },
        0.2,
    );
    s.add_key();
    s.turn([50.0, 0.0]);
    s.add_key();
    let [x, y] = pixel_of(s, [0.0, 0.0, 70.0]);
    p.run_steps(3);
    let s = scene(&mut p, first);
    let square = [[-9.0, -9.0], [9.0, -9.0], [9.0, 9.0], [-9.0, 9.0]];
    s.outline = Some(super::scene::Outline {
        seen: s.view(),
        points: square.map(|q| [x + q[0], y + q[1]]).to_vec(),
    });
    s.cut_outline(Cut::RemoveInside);
    until(&mut p, "the cut", |a| {
        let window = a.features.volume3d.window(first).and_then(Window::scene);
        window.is_some_and(|s| !s.cuts.is_busy())
    });
    let s = scene(&mut p, first);
    let hidden = s.cuts.state.voxels;
    assert!(hidden > 0);
    let left = s.save_kept();
    assert_ne!(left, fresh);
    close(&mut p, first);

    // The projection has nothing of that.
    let other = open(&mut p, 4000, "Straight");
    assert!(!scene(&mut p, other).as_left);
    assert!(!scene(&mut p, other).crop.hides());
    close(&mut p, other);

    let again = rendering(&mut p);
    assert_eq!(scene(&mut p, again).save_kept(), left);
    assert_eq!(scene(&mut p, again).cuts.state.voxels, hidden);
    p.get_by_label("As you left this series.");
    p.get_by_label("Begin afresh").click();
    until(&mut p, "all of it", |a| {
        let window = a.features.volume3d.window(again).and_then(Window::scene);
        window.is_some_and(|s| !s.cuts.is_busy() && !s.as_left)
    });
    assert_eq!(scene(&mut p, again).save_kept(), fresh);
    assert_eq!(scene(&mut p, again).cuts.state.voxels, 0);
    close(&mut p, again);
    let kept = folder.path().join("library/3d-kept");
    let files = std::fs::read_dir(&kept).map_or(0, |f| f.count());
    assert_eq!(files, 0, "nothing was changed, so nothing is kept");
}

fn picture_and_dock(p: &mut Program, tab: u32) -> (Rect, Rect) {
    let id = crate::toolbar::floating::id(super::bar::NAME, tab);
    let dock = p.ctx.memory(|m| m.area_rect(id.with("dock")));
    let [x, y, w, h] = scene(p, tab).place.map(|n| n as f32);
    let picture = Rect::from_min_size(pos2(x, y), vec2(w, h));
    (picture, dock.expect("a dock"))
}

/// The tools have names, and are in the window with what is not rare.
#[test]
fn the_tools_have_room_for_their_names() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    scene(&mut p, tab).mode = Mode::Volume;
    let rare = ["Stereo", "Text on images", "Surface:", "Perspective:"];
    for (wide, high, control) in [
        (500.0, 640.0, 40.0),
        (1000.0, 700.0, 40.0),
        (1600.0, 960.0, 52.0),
        (2752.0, 1100.0, 52.0),
    ] {
        p.set_size(vec2(wide, high));
        p.run_steps(8);
        let (picture, dock) = picture_and_dock(&mut p, tab);
        assert!(picture.contains_rect(dock), "{wide}: {dock:?}");
        // As high as without the names.
        assert!((dock.height() - control - 20.0).abs() < 1.0, "{dock:?}");
        let more = p.get_by_label(crate::overflow::MORE).rect();
        assert!(dock.contains_rect(more), "{wide}: {more:?}");
        // The names have room: nothing lies over what is beside it.
        let nodes = p.query_all_by_role(eframe::egui::accesskit::Role::Button);
        let mut buttons: Vec<Rect> = nodes.map(|n| n.rect()).collect();
        buttons.retain(|r| dock.contains_rect(*r));
        buttons.sort_by(|a, b| a.left().total_cmp(&b.left()));
        assert!(buttons.windows(2).all(|b| b[0].right() <= b[1].left()));
        assert!(buttons.len() >= 8, "{wide}: {}", buttons.len());
        let shown = |p: &Program, name: &str| {
            let mut all = p.query_all_by_role(eframe::egui::accesskit::Role::Button);
            all.any(|n| {
                let label = n.accesskit_node().label().unwrap_or_default();
                label.starts_with(name)
            })
        };
        for name in rare {
            assert_eq!(shown(&p, name), wide > 2000.0, "{wide}: {name}");
        }
        for name in ["Mode", "3D Presets", "Reset", "View as at the start"] {
            let known = shown(&p, name) || name == "Reset" || wide < 600.0;
            assert!(known, "{wide}: {name}");
        }
    }
    // What is not in the dock comes first in the menu, below the names of the groups.
    p.set_size(vec2(1000.0, 700.0));
    p.run_steps(8);
    p.get_by_label(crate::overflow::MORE).click();
    p.run_steps(6);
    let top = |p: &Program, name: &str| p.get_by_label(name).rect().top();
    let surface = "Surface: triangles for other programs, as STL or OBJ";
    assert!(top(&p, "Save") < top(&p, surface));
    assert!(top(&p, surface) < top(&p, "Mouse"));
    p.key_press(Key::Escape);
    p.run_steps(4);
    // A rare one that is in use is in the dock.
    scene(&mut p, tab).panel = Some(Panel::Surface);
    p.run_steps(6);
    assert!(p.query_by_label(surface).is_some());
    // And its panel can be closed without it.
    click(&mut p, "Close the panel");
    assert_eq!(scene(&mut p, tab).panel, None);
}

/// What is chosen among the presets is seen at once: they are beside the picture.
#[test]
fn the_presets_are_beside_the_picture() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    scene(&mut p, tab).mode = Mode::Volume;
    for (wide, high) in [(1000.0, 700.0), (1600.0, 960.0), (2752.0, 1100.0)] {
        p.set_size(vec2(wide, high));
        open_presets(&mut p, tab);
        let (picture, _) = picture_and_dock(&mut p, tab);
        let bone = p.get_by_label("Bone").rect();
        assert!((110.0..=120.0).contains(&bone.width()), "{bone:?}");
        assert!(bone.right() < picture.left(), "{wide}: {picture:?}");
        assert!(picture.width() > 0.65 * wide, "{wide}: {picture:?}");
    }
    preset(&mut p, tab, "Skin");
    preset(&mut p, tab, "Bone");
    assert_eq!(scene(&mut p, tab).curve.name, "Bone");
    // There are none for a projection.
    scene(&mut p, tab).mode = Mode::Mip;
    p.run_steps(4);
    assert!(p.query_by_label("Skin").is_none());
}

/// Below the picture with all of the width, or in the panel at the side.
#[test]
fn the_curve_has_the_width_of_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 4000, "Straight");
    scene(&mut p, tab).mode = Mode::Volume;
    for (wide, high) in [(1000.0, 700.0), (1600.0, 960.0), (2752.0, 1100.0)] {
        p.set_size(vec2(wide, high));
        scene(&mut p, tab).panel = None;
        p.run_steps(8);
        let alone = picture_and_dock(&mut p, tab).0.height();
        scene(&mut p, tab).panel = Some(Panel::Editor);
        p.run_steps(8);
        let field = p.get_by_label("Opacity curve").rect();
        let (picture, dock) = picture_and_dock(&mut p, tab);
        assert!(field.width() > 0.65 * wide, "{wide}: {field:?}");
        assert!(field.top() > picture.bottom() && dock.bottom() <= picture.bottom());
        assert!(picture.height() > 0.6 * alone, "{high}: {picture:?}");
    }
    // Nothing but a drag changes its height, however often it is opened.
    let height = |p: &mut Program| {
        let height = app(p).with_features(|_, cx| cx.settings.mpr.editor_height);
        height.unwrap()
    };
    assert_eq!(
        height(&mut p),
        crate::mpr::Settings::default().editor_height
    );
    // It has a handle, which can be dragged.
    let before = p.get_by_label("Opacity curve").rect();
    let (picture, _) = picture_and_dock(&mut p, tab);
    let edge = pos2(picture.center().x, picture.bottom() + 8.0);
    drag(&mut p, PointerButton::Primary, edge, vec2(0.0, -120.0));
    p.run_steps(6);
    let field = p.get_by_label("Opacity curve").rect();
    assert!(
        field.height() > before.height() + 60.0,
        "{field:?} {before:?}"
    );

    assert!(height(&mut p) > 270.0);

    // Without a mouse: from point to point, and the arrows move it.
    let old = scene(&mut p, tab).curve.clone();
    click(&mut p, "Next point");
    click(&mut p, "Next point");
    assert_eq!(scene(&mut p, tab).chosen, Some(Chosen::Opacity(1)));
    p.get_by_label("Opacity curve").focus();
    p.run_steps(2);
    p.key_press(Key::ArrowRight);
    p.run_steps(2);
    p.key_press(Key::ArrowUp);
    p.run_steps(2);
    let s = scene(&mut p, tab);
    let (was, is) = (old.opacity()[1], s.curve.opacity()[1]);
    assert!(is.at > was.at && is.opacity > was.opacity, "{was:?} {is:?}");
    let node = p.get_by_label("Opacity curve");
    let text = node.accesskit_node().value().unwrap_or_default();
    assert!(
        text.starts_with("Point 2 of ") && text.contains("HU"),
        "{text}"
    );
    let focus = p.ctx.memory(|m| m.focused()).expect("the curve");
    p.ctx.memory_mut(|m| m.surrender_focus(focus));
    p.run_steps(2);
    click(&mut p, "Add");
    let s = scene(&mut p, tab);
    assert_eq!(s.curve.opacity().len(), old.opacity().len() + 1);
    assert_eq!(s.chosen, Some(Chosen::Opacity(2)));

    click(&mut p, "Move to the side");
    p.run_steps(4);
    let (picture, _) = picture_and_dock(&mut p, tab);
    let field = p.get_by_label("Opacity curve").rect();
    assert!(field.right() < picture.left() && field.height() > 180.0);
    click(&mut p, "Wide, below the picture");
    p.run_steps(4);
    let (picture, _) = picture_and_dock(&mut p, tab);
    assert!(p.get_by_label("Opacity curve").rect().top() > picture.bottom());
    click(&mut p, "Close the panel");
    assert!(p.query_by_label("Opacity curve").is_none());
}
