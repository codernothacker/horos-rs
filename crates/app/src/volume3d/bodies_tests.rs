//! ROIs as bodies in the 3D window, against the size and the place that they were drawn with.

use super::draw::spot;
use super::gpu::Pace;
use super::tests::{close, gfx, open, pixel_of, program, scene, screen, series, settled};
use super::*;
use crate::testing::{Program, app, texts, until};
use eframe::egui::{Event, Key, Modifiers, PointerButton, Rect};
use egui_kittest::kittest::Queryable;
use viewer_library::StudyId;
use viewer_render::ViewFrom;
use viewer_roi::{Point, Roi, Shape};
use viewer_types::Vec3;

/// Of the images of the test data.
const SPACING: f64 = 1.6;
const CORNER: f64 = -(104.0 - 1.0) / 2.0 * SPACING;

/// A cylinder from the image at z = 96 to that at 116, in front of the body of the test data.
const AXIS: [f64; 2] = [20.0, -55.0];
const RADIUS: f64 = 8.0;

fn round(name: &str, [x, y]: [f64; 2], mm: f64) -> Roi {
    let mut roi = Roi::new(Shape::Oval {
        center: Point::new((x - CORNER) / SPACING, (y - CORNER) / SPACING),
        rx: mm / SPACING,
        ry: mm / SPACING,
    });
    roi.name = name.into();
    roi.color = [0.1, 0.9, 0.2];
    roi
}

/// Saves ROIs on the images with these numbers, from 0. They are 2 mm apart and begin at 2.
fn save(p: &mut Program, on: impl Fn(usize) -> Vec<Roi>) -> (StudyId, SeriesId) {
    let series = series(p, 4000, "Straight");
    let study = app(p).with_features(|_, cx| {
        let library = cx.services.library;
        let frames = library.frames(series).unwrap();
        let study = library.series_files(series).unwrap()[0].study;
        crate::roi::save_on_images(library, study, |file| {
            let at = frames.iter().position(|f| f.path == file.path);
            at.map(&on).unwrap_or_default()
        });
        study
    });
    (study.unwrap(), series)
}

fn show(p: &mut Program, series: SeriesId, name: &str) -> u32 {
    let command = Command::ShowBody(series, name.into());
    app(p).request(Request::To(Kind::Volume3d, command));
    p.step();
    until(p, "the body", settled);
    p.run_steps(3);
    app(p).features.volume3d.last
}

pub fn picture_texts(p: &mut Program, tab: u32) -> String {
    let [x, y, w, h] = scene(p, tab).place.map(|v| v as f32);
    let rect = Rect::from_min_size(eframe::egui::pos2(x, y), eframe::egui::vec2(w, h));
    texts(p, rect).join("\n")
}

pub fn press(p: &mut Program, tab: u32, point: Vec3) {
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

pub fn pixel(p: &mut Program, tab: u32, point: Vec3) -> [u8; 3] {
    let (pixels, [width, _]) = screen(p, tab);
    let [x, y] = pixel_of(scene(p, tab), point).map(|v| v.round() as usize);
    let i = 4 * (y * width as usize + x);
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

/// 8 mm round and 20 mm long: 4021 cubic millimetres.
#[test]
fn saved_rois_are_a_body_that_can_be_measured() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let (_, series) = save(&mut p, |i| match i {
        47 | 49..=57 => vec![round("Ring", AXIS, RADIUS)],
        10 => vec![round("Single", AXIS, RADIUS)],
        _ => Vec::new(),
    });
    let tab = show(&mut p, series, "Ring");
    let s = scene(&mut p, tab);
    assert_eq!((s.mode, s.panel), (Mode::Volume, Some(Panel::Bodies)));
    let [ring, single] = s.bodies.list() else {
        panic!("two names");
    };
    let exact = std::f64::consts::PI * RADIUS * RADIUS * 20.0;
    let found = ring.volume.as_ref().unwrap();
    assert!((found.mm3 - exact).abs() < 1.0, "{} {exact}", found.mm3);
    // One of the images in between has none, which is said.
    assert_eq!((found.slices, &found.missing[..]), (10, &[48][..]));
    let lines = ring.lines().join(" ");
    assert!(lines.contains("in between: 49."), "{lines}");
    assert!(!single.is_solid() && single.lines()[0].starts_with("No volume: "));
    assert!(picture_texts(&mut p, tab).contains("Ring  4.021 cm\u{b3}"));

    // It is green, and in front of everything there.
    let middle = [AXIS[0], AXIS[1], 106.0];
    let s = scene(&mut p, tab);
    s.look_from(ViewFrom::Anterior);
    s.curve.light = super::curve::Light::default();
    p.step();
    until(&mut p, "the picture", settled);
    let [r, g, b] = pixel(&mut p, tab, middle);
    assert!(g > 200 && r < 110 && b < 130, "{r} {g} {b}");
    let [r, g, _] = pixel(&mut p, tab, [AXIS[0] + 11.0, AXIS[1], 106.0]);
    assert!(g < 200 || r > 150, "beside it: {r} {g}");

    // An end is on its near side.
    p.key_press(Key::X);
    p.run_steps(3);
    press(&mut p, tab, middle);
    let measured = scene(&mut p, tab).measured();
    let y = AXIS[1] - RADIUS;
    let [point] = &measured[..] else {
        panic!("{measured:?}");
    };
    assert!((point.points[0][1] - y).abs() < 1.0, "{point:?}");
    assert!(point.sight.is_none(), "{point:?}");
    // Through a transparent one the reader sees both sides, and no longer knows where it is.
    scene(&mut p, tab).bodies.seen[0].opacity = 0.35;
    scene(&mut p, tab).bodies.alone = true;
    p.step();
    until(&mut p, "the picture", settled);
    press(&mut p, tab, middle);
    let measured = scene(&mut p, tab).measured();
    let [near, far] = measured[1].sight.as_ref().unwrap().reach[0];
    assert!((near[1] - y).abs() < 1.0, "{near:?}");
    assert!((far[1] - near[1] - 2.0 * RADIUS).abs() < 1.5, "{far:?}");
    p.run_steps(2);
    assert!(picture_texts(&mut p, tab).contains("Only the ROI volumes are shown"));

    // A saved picture says what it shows, without the name that somebody typed.
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let drawing = scene(&mut p, tab).drawing(&gfx, 1.0, None).unwrap();
    let marks = drawing.about.marks.join(" ");
    assert!(marks.contains("ROI 1  4.021 cm\u{b3}"), "{marks}");
    assert!(!marks.contains("Ring"), "{marks}");

    // So do paper and e-mail, which write the text beside the picture themselves.
    let marks = |names| -> Vec<(Vec<[f64; 2]>, String)> {
        let marks = drawing.drawings.iter().flat_map(|d| d.marks(names));
        let label = |m| match m {
            viewer_film::Mark::Label { around, lines, .. } => Some((around, lines.join("|"))),
            _ => None,
        };
        marks.flatten().filter_map(label).collect()
    };
    assert_eq!(marks(false)[0].1, "ROI 1|4.021 cm\u{b3}");
    let named = marks(true);
    assert_eq!(named[0].1, "Ring|4.021 cm\u{b3}");
    let point = marks(false)[1].1.clone();
    assert!(named.len() == 3 && point.contains("HU"), "{named:?}");
    // The text of the body lies around its outlines, which end 8 mm beside its axis.
    let s = scene(&mut p, tab);
    let sides = [-RADIUS, RADIUS].map(|by| pixel_of(s, [AXIS[0] + by, AXIS[1], 106.0])[0]);
    let columns = named[0].0.iter().map(|p| p[0]);
    let ends = [
        columns.clone().fold(f64::MAX, f64::min),
        columns.fold(0.0, f64::max),
    ];
    for (found, wanted) in ends.iter().zip(sides) {
        assert!((found - wanted).abs() < 1.0, "{ends:?} {sides:?}");
    }
    let measured = drawing.about.measured.clone().unwrap();
    assert!(measured.contains("Point") && measured.contains(&point.replace("|", ", ")));
    let made = crate::made::Made::of_volume(drawing, StudyId(1), series);
    assert!(made.is_measured);

    // In a projection there is none, and the picture says so.
    scene(&mut p, tab).mode = Mode::Mip;
    p.step();
    until(&mut p, "the picture", settled);
    p.run_steps(2);
    let said = picture_texts(&mut p, tab);
    assert!(said.contains("in volume rendering only"), "{said}");
    assert!(!said.contains("4.021"), "{said}");
    close(&mut p, tab);
}

#[test]
fn no_more_bodies_than_a_picture_can_have() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let (_, series) = save(&mut p, |i| match i {
        40 | 41 => (0..6)
            .map(|n| {
                round(
                    &format!("Name {n}"),
                    [-60.0 + 20.0 * f64::from(n), 0.0],
                    5.0,
                )
            })
            .collect(),
        _ => Vec::new(),
    });
    let tab = open(&mut p, 4000, "Straight");
    p.key_press(Key::V);
    p.step();
    until(&mut p, "the bodies", settled);
    p.run_steps(3);
    let seen = |p: &mut Program| -> Vec<String> {
        let all = scene(p, tab).bodies.seen.iter();
        all.map(|s| s.name.clone()).collect()
    };
    assert_eq!(seen(&mut p), ["Name 0", "Name 1", "Name 2", "Name 3"]);
    assert_eq!(scene(&mut p, tab).mode, Mode::Volume);
    assert!(!scene(&mut p, tab).bodies.show("Name 5", true));
    p.get_by_label("Show Name 1 in the picture").click();
    p.run_steps(2);
    until(&mut p, "the bodies", settled);
    p.get_by_label("Show Name 5 in the picture").click();
    p.run_steps(2);
    assert_eq!(seen(&mut p), ["Name 0", "Name 2", "Name 3", "Name 5"]);
    // The one that is asked for by its name takes the place of the oldest.
    let again = show(&mut p, series, "Name 1");
    assert_eq!(again, tab, "the window that is open");
    assert_eq!(seen(&mut p), ["Name 2", "Name 3", "Name 5", "Name 1"]);
}

/// While the study is open its ROIs count as they are, saved or not.
#[test]
fn rois_that_change_change_their_body() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let (_, series) = save(&mut p, |i| match i {
        40..=42 => vec![round("Cyst", AXIS, RADIUS)],
        _ => Vec::new(),
    });
    crate::testing::open(&mut p, "Solid");
    until(&mut p, "the ROIs", |a| {
        crate::testing::view(a).is_some_and(|v| v.rois().version().is_some())
    });
    let id = crate::testing::view(app(&mut p)).unwrap().id;
    // One more, on the first image, which nobody has saved.
    let rois = app(&mut p).view_mut(id).unwrap().rois_mut();
    rois.put(0, [round("Cyst", AXIS, RADIUS)]).unwrap();
    let tab = show(&mut p, series, "Cyst");
    let of = |p: &mut Program| {
        let list = scene(p, tab).bodies.list();
        list.first().map(|s| s.volume.clone().unwrap()).unwrap()
    };
    let area = std::f64::consts::PI * RADIUS * RADIUS;
    let near = |found: f64, wanted: f64| (found - wanted).abs() < 0.5;
    // From the first image to that at 86 mm.
    let with_it = of(&mut p);
    assert_eq!(with_it.slices, 4, "{with_it:?}");
    assert!(near(with_it.mm3, area * 84.0), "{with_it:?}");

    app(&mut p).view_mut(id).unwrap().rois_mut().undo(true);
    p.step();
    until(&mut p, "the volume", settled);
    let without = of(&mut p);
    assert_eq!(without.slices, 3, "{without:?}");
    assert!(near(without.mm3, area * 4.0), "{without:?}");
}

/// The ROIs of the open study can come after the question for one of them.
#[test]
fn a_body_that_is_not_known_yet_is_shown_when_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let (_, series) = save(&mut p, |i| match i {
        // On one image it has no volume yet.
        2 => vec![round("Late", AXIS, RADIUS)],
        _ => Vec::new(),
    });
    crate::testing::open(&mut p, "Solid");
    until(&mut p, "the ROIs", |a| {
        crate::testing::view(a).is_some_and(|v| v.rois().version().is_some())
    });
    let id = crate::testing::view(app(&mut p)).unwrap().id;
    // Drawn and taken back, so that it can come while the study is behind the 3D window.
    let rois = app(&mut p).view_mut(id).unwrap().rois_mut();
    rois.put(0, [round("Late", AXIS, RADIUS)]).unwrap();
    rois.undo(true);
    let tab = show(&mut p, series, "Late");
    assert!(!scene(&mut p, tab).bodies.list()[0].is_solid());
    assert!(scene(&mut p, tab).bodies.seen.is_empty());
    app(&mut p).view_mut(id).unwrap().rois_mut().undo(false);
    p.step();
    until(&mut p, "the body", settled);
    let bodies = &scene(&mut p, tab).bodies;
    let seen: Vec<&str> = bodies.seen.iter().map(|s| &*s.name).collect();
    assert_eq!(
        (seen, bodies.chosen.as_deref()),
        (vec!["Late"], Some("Late"))
    );
}
