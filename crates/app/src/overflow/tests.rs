use super::*;
use crate::feature::{Command, Feature, Kind, Request};
use crate::testing::*;
use eframe::egui;
use eframe::egui::{Key, Rect};
use egui_kittest::kittest::{NodeT, Queryable};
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
        "100 % (pixel by pixel)",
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
    tools: &[
        "Window Level (or hold Alt)",
        "Measure",
        "Views one below the other",
        "Planes as at the start (R)",
        "Axis: lines of the other planes in the active view (space, in all views). With Shift: in the others",
        "Mouse position: the place under the pointer as a dot in the other views",
        "Sync zoom: all planes with the same magnification",
        "Redo (Ctrl+Y)",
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
    tools: &[
        "3D Rotate (T, or hold Ctrl and Alt)",
        "VR",
        "Add to the study",
        "Movie Export",
        "Crop box: drag its handles in the picture",
        "Perspective: near parts are larger",
        "Front",
        "View as at the start (R)",
        "Show everything",
        "Surface: triangles for other programs, as STL or OBJ",
        "Text on images",
    ],
    active: &["3D Rotate (T, or hold Ctrl and Alt)"],
    last: &["3D Rotate (T, or hold Ctrl and Alt)"],
};

const PATH: &str = "Curved path (P): click sets a point, or puts one on the path; drag moves one; \
                    Delete removes the chosen one";

const CURVED: Bar = Bar {
    make: make_test_data::cpr::make,
    studies: make_test_data::cpr::STUDIES,
    patient: "",
    series: "Curved tube",
    kind: Some(Kind::Cpr),
    tools: &[
        "Length (M): in the curved view and in the cross sections",
        "Straightened",
        "Automatic path (A): click both ends inside a bright vessel",
        "All views",
        "Planes as at the start, and everything in sight (R)",
        "Undo the change of the path (Ctrl+Z)",
        "DICOM File",
        "Axis: lines of the other planes in the active view (space, in all views). With Shift: in the others",
        "CPR axis: path and cross sections in the curved view",
        "Mouse position: the place under the pointer as a dot in the other views",
        "Sync zoom: all planes with the same magnification",
        "Text on images",
    ],
    active: &[PATH],
    last: &[PATH],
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

/// The tools are in the dock and in the menu of that. What floats never meets.
fn look(bar: &Bar, back: &str) {
    let (_folder, mut p) = show(bar);
    for scale in [1.0, 2.0] {
        for width in [1920.0, 1400.0, 1000.0, 700.0, 420.0] {
            size(&mut p, width, scale);
            let window = Rect::from_min_size(Pos2::ZERO, vec2(width, 800.0));
            let always = bar.active.iter().chain(bar.last);
            for name in always.chain([&MORE, &back]) {
                let rect = p.get_by_label(name).rect();
                assert!(window.contains_rect(rect), "{name} at {width}: {rect:?}");
            }
            let floats = crate::viewer::floating_places(&p.ctx);
            assert!(floats.len() >= 3, "{floats:?}");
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
            for name in bar.tools {
                assert!(!places(&p, name).is_empty(), "{name} at {width}");
            }
            p.key_press(Key::Escape);
            p.run_steps(3);
        }
    }
}

const LIST: &str = "Back to the list of studies";

#[test]
fn the_viewer_fits_into_windows_of_any_width() {
    look(&VIEWER, "Database: the list of studies");
}

#[test]
fn mpr_fits_into_windows_of_any_width() {
    look(&MPR, LIST);
}

#[test]
fn volumes_fit_into_windows_of_any_width() {
    look(&VOLUME, LIST);
}

#[test]
fn curved_mpr_fits_into_windows_of_any_width() {
    look(&CURVED, LIST);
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
fn a_tool_in_use_comes_back_into_the_dock() {
    let (_folder, mut p) = show(&VOLUME);
    size(&mut p, 700.0, 1.0);
    let surface = "Surface: triangles for other programs, as STL or OBJ";
    assert!(places(&p, surface).is_empty());
    p.get_by_label(MORE).click();
    p.run_steps(4);
    p.get_by_label(surface).scroll_to_me();
    p.run_steps(4);
    p.get_by_label(surface).click();
    p.run_steps(4);
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert_eq!(places(&p, surface).len(), 1);
}

/// Who it is stands on every image, and what has to be visible stays, also without the controls.
#[test]
fn every_picture_says_who_it_is_with_and_without_controls() {
    for (bar, count) in [(&MPR, 3), (&VOLUME, 1), (&CURVED, 3)] {
        let (_folder, mut p) = show(bar);
        for width in [1600.0, 1000.0] {
            size(&mut p, width, 1.0);
            for hidden in [false, true] {
                let window = Rect::from_min_size(Pos2::ZERO, vec2(width, 800.0));
                let all = texts(&p, window);
                let about = all.iter().filter(|t| t.starts_with("EX-")).count();
                assert_eq!(about, count, "{:?} at {width}, {hidden}: {all:?}", bar.kind);
                let notes = all.iter().filter(|t| *t == "Not for diagnostic use");
                assert_eq!(notes.count(), 1, "{all:?}");
                assert_eq!(places(&p, MORE).is_empty(), hidden);
                assert_eq!(places(&p, "Show controls (J)").is_empty(), !hidden);
                p.key_press(Key::J);
                p.run_steps(4);
            }
        }
    }
}

/// Pictures alone say nothing to a screen reader, and little to others.
#[test]
fn every_tool_of_a_dock_has_a_name_and_shows_it() {
    for bar in [&CURVED, &MPR, &VOLUME] {
        let (_folder, mut p) = show(bar);
        size(&mut p, 1920.0, 1.0);
        p.ctx.all_styles_mut(|s| {
            s.interaction.tooltip_delay = 0.0;
            s.interaction.show_tooltips_only_when_still = false;
        });
        let dock = p.get_by_label(MORE).rect().center().y;
        let role = egui::accesskit::Role::Button;
        let tools: Vec<(Rect, String)> = p
            .query_all_by_role(role)
            .filter(|n| (n.rect().center().y - dock).abs() < 2.0)
            .map(|n| (n.rect(), n.accesskit_node().label().unwrap_or_default()))
            .collect();
        assert!(tools.len() > 12, "{tools:?}");
        for (rect, name) in tools {
            assert!(name.trim().len() > 1, "{rect:?} has no name");
            p.hover_at(rect.center());
            p.run_steps(4);
            let is_tip = |l: &egui::LayerId| l.order == egui::Order::Tooltip;
            let tips = p
                .ctx
                .memory(|m| m.areas().visible_layer_ids().iter().any(is_tip));
            assert!(tips, "{name} says nothing");
            p.hover_at(Pos2::new(600.0, 300.0));
            p.run_steps(3);
        }
    }
}

/// Of the part of a triangle that is inside a rectangle.
fn area_inside(triangle: [Pos2; 3], clip: Rect) -> f32 {
    let mut polygon = triangle.to_vec();
    for (axis, limit, sign) in [
        (0, clip.left(), 1.0),
        (0, clip.right(), -1.0),
        (1, clip.top(), 1.0),
        (1, clip.bottom(), -1.0),
    ] {
        let inside = |p: Pos2| (p[axis] - limit) * sign;
        let mut kept = Vec::new();
        for (i, a) in polygon.iter().enumerate() {
            let b = polygon[(i + 1) % polygon.len()];
            let (from, to) = (inside(*a), inside(b));
            if from >= 0.0 {
                kept.push(*a);
            }
            if (from >= 0.0) != (to >= 0.0) {
                kept.push(*a + (b - *a) * (from / (from - to)));
            }
        }
        polygon = kept;
    }
    let edges = (0..polygon.len()).map(|i| {
        let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
        a.x * b.y - b.x * a.y
    });
    edges.sum::<f32>().abs() / 2.0
}

/// What the adapter fills for one frame, as a part of the window, with the largest shapes.
fn filled(p: &Program) -> (f32, Vec<(f32, String)>) {
    let window = p.ctx.content_rect();
    let mut each = Vec::new();
    // The first one is the ground of the test, which the program does not have.
    for shape in &p.output().shapes[1..] {
        let what = format!("{:.90}", format!("{:?}", shape.shape));
        let parts = p
            .ctx
            .tessellate(vec![shape.clone()], p.ctx.pixels_per_point());
        let area = parts.iter().map(|part| {
            let clip = part.clip_rect.intersect(window);
            match &part.primitive {
                egui::epaint::Primitive::Mesh(mesh) => {
                    let corners = mesh.indices.as_chunks::<3>().0.iter();
                    let triangles =
                        corners.map(|t| [0, 1, 2].map(|i| mesh.vertices[t[i] as usize].pos));
                    triangles.map(|t| area_inside(t, clip)).sum()
                }
                egui::epaint::Primitive::Callback(c) => c.rect.intersect(clip).area(),
                egui::epaint::Primitive::Clear(_) => 0.0,
            }
        });
        each.push((area.sum::<f32>() / window.area(), what));
    }
    each.sort_by(|a, b| b.0.total_cmp(&a.0));
    (each.iter().map(|e| e.0).sum(), each)
}

/// A software adapter needs its time for the pixels, and on it every layer over the whole
/// window is one that the user waits for.
#[test]
fn a_window_is_filled_hardly_more_than_once() {
    for bar in [&CURVED, &MPR, &VOLUME, &VIEWER] {
        let (_folder, mut p) = show(bar);
        size(&mut p, 1400.0, 1.0);
        if bar.kind == Some(Kind::Cpr) {
            let tab = app(&mut p).features.cpr.last;
            let window = app(&mut p).features.cpr.window_mut(tab).unwrap();
            assert!(window.curve.replace(&make_test_data::cpr::path()));
            p.run_steps(2);
            until(&mut p, "the curved picture", |a| a.features.cpr.settled());
        }
        p.run_steps(5);
        let (whole, each) = filled(&p);
        println!("{:?}: {whole:.2} times the window", bar.kind);
        let each = &each[..10];
        assert!(whole < 1.6, "{:?}: {whole:.2} times: {each:#?}", bar.kind);
    }
}

fn meet(a: Rect, b: Rect) -> bool {
    let both = a.intersect(b);
    both.width() > 0.5 && both.height() > 0.5
}

/// With the longest name of an adapter, and with one line of settings open or not. The scale
/// bars go out of the way of all that floats.
#[test]
fn notes_and_scale_bars_are_never_covered() {
    let long = "OpenGL graphics: Parallels using Apple M4 Max (Compat), with an older driver";
    for bar in [&VIEWER, &MPR, &VOLUME, &CURVED] {
        let (_folder, mut p) = show(bar);
        app(&mut p).graphics_note = Some((long.into(), "Everything works, but slower.".into()));
        for (wide, high) in [
            (420.0, 700.0),
            (700.0, 500.0),
            (1000.0, 640.0),
            (1376.0, 800.0),
            (1600.0, 940.0),
            (2752.0, 1600.0),
        ] {
            for (hidden, settings) in [(false, false), (false, true), (true, false)] {
                let what = format!("{:?} {wide}x{high} {hidden} {settings}", bar.kind);
                app(&mut p).settings_mut().viewer.controls_hidden = hidden;
                p.set_size(vec2(wide, high));
                let opens = match bar.kind {
                    Some(Kind::Volume3d) => "Orientations",
                    Some(_) => "Thick Slab",
                    None => "",
                };
                let click = |p: &mut Program| {
                    if let Some(tool) = p.query_all_by_label(opens).next().filter(|_| settings) {
                        tool.click();
                    }
                    p.run_steps(4);
                };
                click(&mut p);
                // Over the dock the row of the tool opens.
                let over = if settings { high - 40.0 } else { high / 2.0 };
                p.hover_at(Pos2::new(wide / 2.0, over));
                p.run_steps(8);
                let window = Rect::from_min_size(Pos2::ZERO, vec2(wide, high));
                let taken = crate::viewer::floating_places(&p.ctx);
                let note = |name: &str| {
                    let found = places(&p, name);
                    assert_eq!(found.len(), 1, "{what}: {name}");
                    found[0]
                };
                let notes = [note(long), note("Not for diagnostic use")];
                assert!(!meet(notes[0], notes[1]), "{what}: {notes:?}");
                for note in notes {
                    assert!(window.contains_rect(note), "{what}: {note}");
                    for other in &taken {
                        let own = notes.iter().any(|n| n.expand(2.5).contains_rect(*other));
                        assert!(own || !meet(note, *other), "{what}: {note} and {other}");
                    }
                }
                let bars = match wide < 1000.0 {
                    true => Vec::new(),
                    false => rulers(&p, window),
                };
                assert!(
                    !bars.is_empty() || bar.kind.is_some() || wide < 1000.0,
                    "{what}"
                );
                for (ends, _) in bars {
                    let line = Rect::from_two_pos(ends[0], ends[1]).expand(3.0);
                    for other in &taken {
                        assert!(!meet(line, *other), "{what}: bar {line} and {other}");
                    }
                }
                click(&mut p);
            }
        }
    }
}

/// A name that is wider than its plane goes on in the next line.
#[test]
fn the_whole_name_is_readable_above_planes_and_volumes() {
    let folder = tempfile::tempdir().unwrap();
    let data = make_test_data::body::STUDIES;
    let mut p = with_data(folder.path(), data, make_test_data::body::make);
    app(&mut p).report = None;
    let series = app(&mut p).with_features(|_, cx| {
        let library = cx.services.library;
        let rows = library.studies(&StudyQuery::default()).unwrap().rows;
        let study = rows.iter().find(|s| s.patient_id == "EX-20285").unwrap();
        library.series(study.id).unwrap()[0].id
    });
    let series = series.unwrap();
    for kind in [Kind::Mpr, Kind::Volume3d, Kind::Cpr] {
        app(&mut p).request(Request::To(kind, Command::OpenSeries(series)));
        p.run_steps(2);
        until(&mut p, "the window", |a| a.features.get(kind).settled());
        for (wide, high) in [(700.0, 700.0), (1000.0, 700.0), (1600.0, 940.0)] {
            p.set_size(vec2(wide, high));
            p.run_steps(5);
            let all = texts(&p, Rect::from_min_size(Pos2::ZERO, vec2(wide, high)));
            let all = all.join(" ").replace('\n', " ").replace("- ", "-");
            for part in [
                "Featherstonehaugh-Cholmondeley,",
                "Maximiliana",
                "Bartholomea",
            ] {
                assert!(all.contains(part), "{kind:?} at {wide}: {part} in {all}");
            }
        }
    }
}

/// As above, for both views of the start screen on a computer without an adapter.
#[test]
fn the_start_screen_is_filled_hardly_more_than_once() {
    use crate::browser::View;
    let folder = tempfile::tempdir().unwrap();
    let data = make_test_data::body::STUDIES;
    let mut p = with_data(folder.path(), data, make_test_data::body::make);
    app(&mut p).report = None;
    crate::look::set_software(&p.ctx, true);
    p.set_size(vec2(1600.0, 940.0));
    for view in [View::Table, View::Patients] {
        app(&mut p).settings_mut().browser.view = view;
        until(&mut p, "idle", |a| a.browser.idle());
        p.run_steps(5);
        let (whole, each) = filled(&p);
        println!("{view:?}: {whole:.2} times the window");
        let each = &each[..10];
        assert!(whole < 1.6, "{view:?}: {whole:.2} times: {each:#?}");
    }
}
