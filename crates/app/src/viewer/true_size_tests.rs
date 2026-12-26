//! Images in true size. The monitor of these tests has no name, as on a remote desktop, so the
//! user has to measure it.

use super::true_size::Measured;
use super::{StudyView, ViewId};
use crate::testing::make_test_data::phases as data;
use crate::testing::*;
use eframe::egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use viewer_engine::{Command, Zoom};

fn start(folder: &std::path::Path) -> (Program, ViewId) {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, "EX-3701");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 1);
    show(&mut p, "Half millimetres");
    (p, id)
}

fn show(p: &mut Program, name: &str) {
    let v = view(app(p)).unwrap();
    let rows = v.series_rows();
    let row = rows.iter().find(|r| r.description == name).unwrap().id;
    let id = v.id;
    app(p).with_view(id, |v, s| v.show_series(0, row, s));
    until(p, "image", |a| {
        view(a).is_some_and(|v| v.settled() && v.active().is_some_and(|c| c.shown().is_some()))
    });
}

fn ask(p: &mut Program) {
    p.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
    p.run_steps(4);
}

fn zoom(p: &mut Program) -> Zoom {
    view(app(p))
        .unwrap()
        .active()
        .unwrap()
        .viewport
        .state()
        .zoom
}

fn text(p: &mut Program) -> Option<&'static str> {
    view(app(p)).unwrap().active().unwrap().true_size_text()
}

fn measuring(p: &mut Program) -> bool {
    view(app(p)).is_some_and(StudyView::is_measuring)
}

/// The side of the square on the screen in pixels, and what a ruler shows on a monitor with
/// pixels of `mm`.
fn measure(p: &mut Program, mm: f64) {
    let side = p.get_by_label("Square to be measured").rect().width();
    let side = f64::from(side * p.ctx.pixels_per_point());
    assert!(
        side >= 200.0 && (side / 100.0).fract().abs() < 0.01,
        "{side}"
    );
    for name in ["Width", "Height"] {
        p.get_by_label(name).focus();
        p.run_steps(2);
        // With a comma, as many keyboards write it.
        let text = format!("{:.1}", side * mm).replace('.', ",");
        p.get_by_label(name).type_text(&text);
        p.run_steps(2);
    }
}

#[test]
fn a_monitor_is_measured_and_images_keep_their_true_size() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path());
    ask(&mut p);
    assert!(measuring(&mut p));
    assert_eq!((zoom(&mut p), text(&mut p)), (Zoom::Fit, None));
    measure(&mut p, 0.2);
    p.get_by_label("Save").click();
    p.run_steps(4);
    assert!(!measuring(&mut p));
    // Half a millimetre is two and a half pixels of 0.2 mm.
    assert_eq!(zoom(&mut p), Zoom::Scale(2.5));
    assert_eq!(text(&mut p), Some("True size, monitor calibrated by hand"));
    // A monitor without a name is not remembered.
    assert_eq!(app(&mut p).settings_mut().viewer.monitors, []);

    app(&mut p).with_view(id, |v, _| v.apply(Command::Scroll(1)));
    p.run_steps(4);
    assert!(text(&mut p).is_some());
    app(&mut p).with_view(id, |v, _| v.apply(Command::SetZoom(Zoom::Scale(2.0))));
    p.run_steps(2);
    assert_eq!(text(&mut p), None);
    app(&mut p).with_view(id, |v, _| v.apply(Command::SetZoom(Zoom::Scale(2.5))));
    p.run_steps(2);
    // It is only said of what was asked for.
    assert_eq!(text(&mut p), None);

    show(&mut p, "Millimetres");
    ask(&mut p);
    assert!(!measuring(&mut p));
    assert_eq!(zoom(&mut p), Zoom::Scale(5.0));
}

#[test]
fn images_without_a_true_size_say_so() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, _) = start(folder.path());
    for (name, words) in [
        ("At the detector", "enlarged by an unknown factor"),
        ("Without a size", "does not say how large"),
    ] {
        show(&mut p, name);
        let before = zoom(&mut p);
        ask(&mut p);
        // Nobody has to measure the monitor for that.
        assert!(!measuring(&mut p), "{name}");
        assert_eq!((zoom(&mut p), text(&mut p)), (before, None), "{name}");
        p.get_by_label_contains(words);
    }
}

#[test]
fn lengths_that_cannot_be_right_are_not_saved() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, _) = start(folder.path());
    ask(&mut p);
    // Centimetres.
    measure(&mut p, 0.02);
    p.get_by_label_contains("No monitor has pixels of this size");
    p.get_by_label("Save").click();
    p.run_steps(3);
    assert!(measuring(&mut p));
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(!measuring(&mut p));
    assert_eq!((zoom(&mut p), text(&mut p)), (Zoom::Fit, None));
}

#[test]
fn each_monitor_and_resolution_has_its_own_calibration() {
    use super::monitor::Monitor;
    let monitor = |id: &str, pixels| Monitor {
        id: id.into(),
        pixels,
        copies: 1,
    };
    let hd = [1920, 1080];
    let kept = Measured {
        id: "left".into(),
        pixels: hd,
        pixel: 0.25,
    };
    // As after the next start.
    let text = serde_json::to_string(&kept).unwrap();
    let kept: Measured = serde_json::from_str(&text).unwrap();
    assert!(kept.is_of(&monitor("left", hd)));
    assert!(!kept.is_of(&monitor("right", hd)));
    assert!(!kept.is_of(&monitor("left", [1280, 720])));
}

/// The system may wait for a monitor for ever.
#[test]
fn a_monitor_that_does_not_answer_is_measured_and_may_still_answer() {
    use super::monitor::Monitor;
    use super::true_size::Report;
    use std::sync::atomic::{AtomicBool, Ordering};
    use viewer_engine::{Cable, Reported};
    static ANSWERS: AtomicBool = AtomicBool::new(false);
    fn report(monitor: &Monitor) -> Option<Reported> {
        while !ANSWERS.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // 0.25 mm for each pixel.
        Some(Reported {
            mm: monitor.pixels.map(|p| f64::from(p) * 0.25),
            native: monitor.pixels,
            cable: Cable::Direct,
            copies: 1,
        })
    }

    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path());
    let window = p.ctx.input(|i| i.viewport().inner_rect);
    let monitor = Monitor {
        id: "slow".into(),
        pixels: [1920, 1080],
        copies: 1,
    };
    app(&mut p).with_view(id, |v, _| {
        v.true_size.report = Report(report);
        v.true_size.here = Some((f64::INFINITY, window, monitor));
    });
    ask(&mut p);
    assert!(!measuring(&mut p));
    // Everything else goes on: this asks the library.
    show(&mut p, "Millimetres");
    let start = p.ctx.input(|i| i.time);
    while !measuring(&mut p) {
        p.run_steps(1);
        assert!(p.ctx.input(|i| i.time) < start + 4.0, "it still waits");
    }
    assert_eq!(text(&mut p), None);

    ANSWERS.store(true, Ordering::Release);
    until(&mut p, "answer", |a| {
        view(a).is_some_and(|v| !v.is_measuring())
    });
    // A millimetre is four pixels.
    assert_eq!(zoom(&mut p), Zoom::Scale(4.0));
    assert_eq!(text(&mut p), Some("True size"));
}
