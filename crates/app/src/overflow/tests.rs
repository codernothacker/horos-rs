use super::*;
use crate::feature::{Command, Feature, Kind, Request};
use crate::testing::*;
use eframe::egui::{Key, Rect};
use egui_kittest::kittest::Queryable;
use viewer_engine::Clut;
use viewer_library::{StudyQuery, StudyRow};

const SPACING: Spacing = Spacing {
    between: 2.0,
    line: true,
    spring: None,
    height: 28.0,
};

#[test]
fn the_least_used_goes_first_and_what_is_in_use_stays() {
    let part = |(rank, active)| Part {
        what: (),
        group: 0,
        rank,
        active,
    };
    let parts = [(3, false), (0, true), (1, false), (2, false)].map(part);
    let widths = [30.0; 4];
    assert_eq!(hidden(&parts, &widths, SPACING, 128.0), [false; 4]);
    assert_eq!(
        hidden(&parts, &widths, SPACING, 127.0),
        [false, false, true, true]
    );
    assert_eq!(
        hidden(&parts, &widths, SPACING, 95.0),
        [true, false, true, true]
    );
    assert_eq!(
        hidden(&parts, &widths, SPACING, 10.0),
        [true, false, true, true]
    );
}

/// A window with tools, and how to know it.
struct Bar {
    make: fn(&std::path::Path) -> std::io::Result<usize>,
    studies: u32,
    patient: &'static str,
    series: &'static str,
    kind: Option<Kind>,
    /// At its right end.
    close: &'static str,
    /// In their order.
    tools: &'static [&'static str],
    /// In use when the window opens.
    active: &'static [&'static str],
    /// The last ones to go.
    last: &'static [&'static str],
}

const VIEWER: Bar = Bar {
    make: |data| make_test_data::base::make(data, SLICES),
    studies: 3,
    patient: "EX-0001",
    series: "",
    kind: None,
    close: "Close study",
    // One of each group.
    tools: &[
        "Database: the list of studies",
        "Windows",
        "Series",
        "None",
        "Previous Patient",
        "Window level and width (Alt + drag)",
        "WL/WW",
        "2D/3D",
        "Coronal",
        "Series on top",
        "Thick slab",
        "Movie Export: this series as MP4 or PNG images",
        "Sync: the other images of the study show the same position",
        "Play (space bar)",
        "Loop",
        "Meta-Data: all DICOM elements of this image",
        "Link",
        "Key images",
        "Reset (R)",
        "Fit (F)",
        "One screen pixel per image pixel",
        "Flip left to right (H)",
        "Flip top to bottom (V)",
        "Rotate clockwise",
        "Invert (I)",
        "Overlays (O)",
        "Smooth pixels (S)",
        "Print or save as PDF",
    ],
    active: &[],
    last: &["Window level and width (Alt + drag)"],
};

const MPR: Bar = Bar {
    make: make_test_data::mpr::make,
    studies: make_test_data::mpr::STUDIES,
    patient: "EX-3000",
    series: "Straight",
    kind: Some(Kind::Mpr),
    close: "Close MPR",
    tools: &[
        "Window Level (or hold Alt)",
        "Measure",
        "Views one below the other",
        "Planes as at the start (R)",
        "Axis: lines of the other planes in the active view. With Shift: in the others",
        "Mouse position: the place under the pointer as a dot in the other views",
        "Sync zoom: all planes with the same magnification",
        "Redo",
        "DICOM File",
        "patient",
        "Text on images",
    ],
    active: &["Window Level (or hold Alt)"],
    last: &["Window Level (or hold Alt)"],
};

const VOLUME: Bar = Bar {
    make: make_test_data::volume3d::make,
    studies: make_test_data::volume3d::STUDIES,
    patient: "EX-4000",
    series: "Straight",
    kind: Some(Kind::Volume3d),
    close: "Close 3D",
    tools: &[
        "3D Rotate (T, or hold Ctrl and Alt)",
        "VR",
        "Add to the study",
        "Movie Export",
        "Crop box: drag its handles in the picture",
        "Parallel",
        "Front",
        "View as at the start (R)",
        "Show everything",
        "Surface: triangles for other programs, as STL or OBJ",
        "Text on images",
    ],
    active: &["3D Rotate (T, or hold Ctrl and Alt)"],
    last: &["3D Rotate (T, or hold Ctrl and Alt)"],
};

const CURVED: Bar = Bar {
    make: make_test_data::cpr::make,
    studies: make_test_data::cpr::STUDIES,
    patient: "",
    series: "Curved tube",
    kind: Some(Kind::Cpr),
    close: "Close curved MPR",
    tools: &[
        "Length (M): in the curved view and in the cross sections",
        "Straightened",
        "Automatic path (A): click both ends inside a bright vessel",
        "All views",
        "Planes as at the start, and everything in sight (R)",
        "Undo the change of the path",
        "DICOM File",
        "Axis: lines of the other planes in the active view. With Shift: in the others",
        "CPR axis: path and cross sections in the curved view",
        "Mouse position: the place under the pointer as a dot in the other views",
        "Sync zoom: all planes with the same magnification",
        "Text on images",
    ],
    active: &["Length (M): in the curved view and in the cross sections"],
    last: &["Length (M): in the curved view and in the cross sections"],
};

fn show(bar: &Bar) -> (tempfile::TempDir, Program) {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), bar.studies, bar.make);
    let Some(kind) = bar.kind else {
        open(&mut p, bar.patient);
        return (folder, p);
    };
    let found = app(&mut p).with_features(|_, cx| {
        let library = cx.services.library;
        let rows = library.studies(&StudyQuery::default()).unwrap().rows;
        let of = |s: &StudyRow| s.patient_id.contains(bar.patient);
        let series = rows.iter().filter(|s| of(s));
        let mut series = series.flat_map(|s| library.series(s.id).unwrap());
        series.find(|s| s.description.contains(bar.series) && s.frame_count > 8)
    });
    let series = found.flatten().expect("a series").id;
    app(&mut p).request(Request::To(kind, Command::OpenSeries(series)));
    p.run_steps(2);
    until(&mut p, "the window", move |a| {
        let f = &a.features;
        f.mpr.settled() && f.volume3d.settled() && f.cpr.settled()
    });
    p.run_steps(3);
    (folder, p)
}

fn places(p: &Program, name: &str) -> Vec<Rect> {
    p.query_all_by_label(name).map(|n| n.rect()).collect()
}

fn size(p: &mut Program, width: f32, scale: f32) {
    p.set_pixels_per_point(scale);
    p.run_steps(2);
    p.set_size(vec2(width, 800.0));
    p.run_steps(5);
    assert_eq!(p.ctx.content_rect().width(), width);
}

/// What of the tools is in the line. All of it has one line of text and a place of its own.
fn in_line(p: &Program, bar: &Bar, width: f32) -> Vec<&'static str> {
    let end = p.get_by_label(bar.close).rect();
    // Large tools, with groups of small ones.
    let in_line = |r: &Rect| (r.center().y - end.center().y).abs() < 34.0;
    let mut right = 0.0;
    let mut found = Vec::new();
    for name in bar.tools.iter().chain([&MORE]) {
        let Some(rect) = places(p, name).into_iter().find(in_line) else {
            continue;
        };
        // The font of Windows is a little higher.
        assert!(rect.height() <= 66.0, "{name}: {rect:?}");
        assert!(rect.left() >= right, "{name} is over the one before it");
        found.push(*name);
        // The menu is after everything else.
        if *name != MORE {
            right = rect.right();
        }
    }
    // Three more buttons are before the last one in the viewer, and one in the others.
    let others = if bar.kind.is_none() { 3.0 } else { 1.0 };
    let room = end.left() - others * 32.0;
    assert!(right <= room + 0.5, "{right} is after {room}");
    assert!(end.right() <= width);
    found
}

fn look(bar: &Bar) {
    let (_folder, mut p) = show(bar);
    for scale in [1.0, 2.0] {
        for width in [1400.0, 1000.0, 700.0, 420.0] {
            size(&mut p, width, scale);
            let shown = in_line(&p, bar, width);
            for name in bar.active.iter().chain(bar.last) {
                assert!(shown.contains(name), "{name} at {width}");
            }
            let hidden: Vec<_> = bar.tools.iter().filter(|t| !shown.contains(t)).collect();
            assert_eq!(!hidden.is_empty(), shown.contains(&MORE), "{hidden:?}");
            if hidden.is_empty() {
                continue;
            }
            let count =
                |p: &Program| -> Vec<usize> { hidden.iter().map(|n| places(p, n).len()).collect() };
            let closed = count(&p);
            p.get_by_label(MORE).click();
            p.run_steps(4);
            let opened = count(&p);
            for (i, name) in hidden.iter().enumerate() {
                assert_eq!(opened[i], closed[i] + 1, "{name} at {width}");
            }
            p.key_press(Key::Escape);
            p.run_steps(3);
            assert_eq!(count(&p), closed);
        }
    }
}

/// Its tools are in the dock and in the menu of that. What floats never meets.
#[test]
fn the_viewer_fits_into_windows_of_any_width() {
    let (_folder, mut p) = show(&VIEWER);
    for scale in [1.0, 2.0] {
        for width in [1920.0, 1400.0, 1000.0, 700.0, 420.0] {
            size(&mut p, width, scale);
            let window = Rect::from_min_size(Pos2::ZERO, vec2(width, 800.0));
            let always = VIEWER.active.iter().chain(VIEWER.last);
            for name in always.chain([&MORE, &"Database: the list of studies"]) {
                let rect = p.get_by_label(name).rect();
                assert!(window.contains_rect(rect), "{name} at {width}: {rect:?}");
            }
            let floats = crate::viewer::floating_places(&p.ctx);
            assert!(floats.len() >= 5, "{floats:?}");
            for (i, a) in floats.iter().enumerate() {
                assert!(window.expand(0.5).contains_rect(*a), "{a:?} at {width}");
                for b in &floats[i + 1..] {
                    let both = a.intersect(*b);
                    let apart = both.width() < 1.0 || both.height() < 1.0;
                    assert!(apart, "{a:?} and {b:?} at {width}");
                }
            }
            p.get_by_label(MORE).click();
            p.run_steps(4);
            for name in VIEWER.tools {
                assert!(!places(&p, name).is_empty(), "{name} at {width}");
            }
            p.key_press(Key::Escape);
            p.run_steps(3);
        }
    }
}

#[test]
fn mpr_fits_into_windows_of_any_width() {
    look(&MPR);
}

#[test]
fn volumes_fit_into_windows_of_any_width() {
    look(&VOLUME);
}

#[test]
fn curved_mpr_fits_into_windows_of_any_width() {
    look(&CURVED);
}

#[test]
fn tools_in_the_menu_work_with_mouse_and_keys() {
    let (_folder, mut p) = show(&VIEWER);
    size(&mut p, 700.0, 1.0);
    assert!(p.query_by_label("Smooth pixels (S)").is_none());
    p.get_by_label(MORE).click();
    p.run_steps(4);
    // A menu in the menu.
    entry_with_menu(&mut p, "CLUT");
    p.run_steps(4);
    p.get_by_label("GEcolor").click();
    p.run_steps(4);
    let clut = |p: &mut Program| {
        let content = view(app(p)).unwrap().active().unwrap();
        content.viewport.state().clut.clone()
    };
    assert_eq!(clut(&mut p), Clut::Named("GEcolor".into()));
    if p.query_by_label("Smooth pixels (S)").is_none() {
        p.get_by_label(MORE).click();
        p.run_steps(4);
    }
    let smooth = |p: &mut Program| view(app(p)).unwrap().active().unwrap().is_smooth();
    let before = smooth(&mut p);
    // The menu is longer than the window and scrolls.
    p.get_by_label("Smooth pixels (S)").scroll_to_me();
    p.run_steps(4);
    p.get_by_label("Smooth pixels (S)").click();
    p.run_steps(2);
    assert_eq!(smooth(&mut p), !before);
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(p.query_by_label("Smooth pixels (S)").is_none());

    // The same without a mouse.
    p.get_by_label(MORE).focus();
    p.run_steps(2);
    p.key_press(Key::Enter);
    p.run_steps(4);
    for _ in 0..90 {
        if p.get_by_label("Smooth pixels (S)").is_focused() {
            break;
        }
        p.key_press(Key::Tab);
        p.run_steps(2);
    }
    assert!(p.get_by_label("Smooth pixels (S)").is_focused());
    p.key_press(Key::Enter);
    p.run_steps(2);
    assert_eq!(smooth(&mut p), before);
}

#[test]
fn a_tool_in_use_comes_back_into_the_line() {
    let (_folder, mut p) = show(&VOLUME);
    size(&mut p, 700.0, 1.0);
    let surface = "Surface: triangles for other programs, as STL or OBJ";
    assert!(!in_line(&p, &VOLUME, 700.0).contains(&surface));
    p.get_by_label(MORE).click();
    p.run_steps(4);
    p.get_by_label(surface).scroll_to_me();
    p.run_steps(4);
    p.get_by_label(surface).click();
    p.run_steps(4);
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(in_line(&p, &VOLUME, 700.0).contains(&surface));
}
