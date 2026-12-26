//! PET over CT in the viewer, on the made-up study of the MPR part.

use super::fusion::Laid;
use super::slab::Slab;
use super::{State, StudyView, Tile};
use crate::app::App;
use crate::feature::Feature;
use crate::mpr::look::PET as PET_COLOURS;
use crate::testing::make_test_data::mpr::{self as data, HOT, HOT_SUV, SUV_FACTOR};
use crate::testing::*;
use eframe::egui;
use eframe::egui::{PointerButton, Pos2, vec2};
use egui::accesskit::Toggled;
use egui_kittest::kittest::{NodeT, Queryable};
use std::path::Path;
use viewer_engine::{Command, Refusal, SlabKind};
use viewer_library::SeriesId;
use viewer_mpr::View;

fn program(folder: &Path) -> Program {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    app(&mut p).settings_mut().viewer.pet.fuse = false;
    open(&mut p, "EX-3001");
    let a = app(&mut p);
    let id = view(a).unwrap().id;
    a.set_layout(id, 1, 1);
    let ct = series(&mut p, "CT");
    let a = app(&mut p);
    a.with_view(id, |v, s| v.show_series(0, ct, s));
    settle(&mut p);
    p
}

fn study(p: &mut Program) -> &mut StudyView {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap()
}

fn series(p: &mut Program, description: &str) -> SeriesId {
    study(p).series_named(description).unwrap()
}

fn settle(p: &mut Program) {
    p.run_steps(2);
    until(p, "view", |a: &App| view(a).is_some_and(StudyView::settled));
    p.run_steps(2);
}

fn fuse(p: &mut Program, description: &str) {
    let over = series(p, description);
    let a = app(p);
    let id = view(a).unwrap().id;
    a.with_view(id, |v, s| v.fuse(0, over, s));
    settle(p);
}

/// Where a point of the patient is on the screen.
fn at(p: &mut Program, point: [f64; 3]) -> Pos2 {
    let content = study(p).active().unwrap();
    let plane = content.header().unwrap().geometry.unwrap();
    let (x, y, off) = plane.patient_to_pixel(point);
    assert!(off.abs() < 1.1, "{off}");
    let on = content.viewport.pixel_to_screen([x, y]).unwrap();
    let frame = content.viewport.state().frame + 1;
    let label = format!("Image {frame} of {}", content.viewport.frame_count());
    let rect = p.get_by_label(&label).rect();
    rect.min + vec2(on[0] as f32, on[1] as f32) / p.ctx.pixels_per_point()
}

fn go_to(p: &mut Program, z: f64) {
    // An image can be shown before the positions of all others are read, and then the nearest one
    // of those that are known is not always the right one.
    until(p, "positions", |a: &App| {
        let active = view(a).and_then(StudyView::active);
        active.is_some_and(super::Content::is_placed)
    });
    let geometry = study(p).active().unwrap().geometry();
    let places = geometry.slices.iter().enumerate();
    let places = places.filter_map(|(i, s)| Some((i, (s.as_ref()?.plane.origin[2] - z).abs())));
    let near = places.min_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
    study(p).apply(Command::GoTo(near));
    settle(p);
}

fn written(p: &mut Program) -> Vec<String> {
    let cells = study(p).active().unwrap().cells();
    let all = cells.iter().flat_map(|c| &c.written);
    all.map(|(text, _)| text.clone()).collect()
}

fn laid(p: &mut Program) -> Option<Laid> {
    let cell = &study(p).active().unwrap().cells()[0];
    cell.slice().map(|s| s.laid())
}

#[test]
fn both_values_are_under_the_pointer() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    choose(&mut p, "Series on top", "PT 2  PET");
    settle(&mut p);
    go_to(&mut p, HOT[2]);
    assert_eq!(laid(&mut p), Some(Laid::Shown));
    let place = at(&mut p, HOT);
    p.hover_at(place);
    p.run_steps(2);
    let texts = written(&mut p);
    let value = format!("PT {HOT_SUV:.2} SUVbw ({:.0} Bq/ml)", HOT_SUV / SUV_FACTOR);
    let probe = |t: &String| t.contains(" HU") && t.contains(&value);
    assert!(texts.iter().any(probe), "{value}: {texts:?}");
    let mark = |t: &String| t == "PT PET on top, up to 100 % by value";
    assert!(texts.iter().any(mark), "{texts:?}");
    // Its window stands directly above that of the image, as large as that.
    let text_at = |p: &mut Program, start: &str| {
        let written = &study(p).active().unwrap().cells()[0].written;
        let found = written.iter().find(|w| w.0.starts_with(start));
        found.unwrap_or_else(|| panic!("{start}: {written:?}")).1
    };
    let theirs = text_at(&mut p, "PT WL: 3.00 WW: 6.00 SUVbw");
    let ours = text_at(&mut p, "WL: ");
    assert!(
        (theirs.bottom() - ours.top()).abs() < 1.0,
        "{theirs} {ours}"
    );
    assert_eq!(theirs.height(), ours.height());

    // Also without annotations.
    app(&mut p).settings_mut().viewer.annotations = false;
    p.run_steps(2);
    assert_eq!(written(&mut p).len(), 1);
    app(&mut p).settings_mut().viewer.annotations = true;

    // The window of one, then of the other.
    let window = |p: &mut Program| {
        let content = study(p).active().unwrap();
        let below = content.viewport.windowing().unwrap().window;
        (below, content.over().unwrap().look.clone().unwrap())
    };
    let before = window(&mut p);
    assert_eq!((before.1.clut, before.1.by_value), (PET_COLOURS, true));
    drag(&mut p, PointerButton::Primary, place, vec2(40.0, 10.0));
    let below = window(&mut p);
    assert!(below.0 != before.0 && below.1 == before.1);
    let over = study(&mut p).active_mut().unwrap().over_mut().unwrap();
    over.own_window = true;
    over.opacity = 0.7;
    drag(&mut p, PointerButton::Primary, place, vec2(40.0, 10.0));
    let above = window(&mut p);
    assert!(above.0 == below.0 && above.1 != below.1);

    // It comes back.
    let saved = study(&mut p).save();
    let text = serde_json::to_string(&saved).unwrap();
    let again: super::SavedView = serde_json::from_str(&text).unwrap();
    assert_eq!(again, saved);
    assert!(again.pictures()[0].as_ref().unwrap().fused);
    let a = app(&mut p);
    let id = view(a).unwrap().id;
    a.with_view(id, |v, s| v.read(s));
    settle(&mut p);
    until(&mut p, "fusion", |a| {
        let content = view(a).and_then(StudyView::active);
        content.is_some_and(|c| c.over().is_some() && c.settled())
    });
    p.run_steps(3);
    assert_eq!(window(&mut p), above);
    let over = study(&mut p).active().unwrap().over().unwrap();
    assert_eq!((over.opacity, over.own_window), (0.7, true));

    choose(&mut p, "Series on top", "Off");
    settle(&mut p);
    assert!(!written(&mut p).iter().any(|t| t.contains("PT")));
}

#[test]
fn another_frame_of_reference_needs_the_choice_of_the_user() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let refused = Refusal::DifferentFrameOfReference;
    fuse(&mut p, "PET moved");
    assert_eq!(laid(&mut p), Some(Laid::Refused(refused)));
    p.get_by_label("These series may not fit");
    p.get_by_label_contains("over \"CT\":");
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(study(&mut p).active().unwrap().over().is_none());

    fuse(&mut p, "PET moved");
    p.get_by_label("Lay over anyway").click();
    p.run_steps(3);
    settle(&mut p);
    let notice = format!("Fused by user choice: {refused}");
    for image in [0, 9, 20] {
        study(&mut p).apply(Command::GoTo(image));
        settle(&mut p);
        assert_eq!(laid(&mut p), Some(Laid::Despite(refused)));
        assert!(written(&mut p).contains(&notice), "{:?}", written(&mut p));
    }
    assert!(p.query_by_label("Lay over anyway").is_none());

    // The values of an ROI say it, too.
    let tool = viewer_roi_tools::Tool::Rect;
    study(&mut p).rois_mut().set_tool(Some(tool));
    until(&mut p, "description", |a| {
        view(a).unwrap().rois().is_described(0)
    });
    let points = [[20.0, 20.0], [40.0, 40.0]];
    study(&mut p)
        .rois_mut()
        .draw(0, tool, &points, false)
        .unwrap();
    until(&mut p, "values", |a| {
        let labels = view(a).unwrap().rois().labels();
        let lines = || labels.iter().flat_map(|l| &l.lines);
        lines().any(|l| l.starts_with("PT ")) && lines().any(|l| *l == notice)
    });
}

#[test]
fn a_series_dropped_on_another_asks_what_is_wanted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let pet = series(&mut p, "PET");
    let ct = series(&mut p, "CT");
    let drop = |p: &mut Program| {
        let a = app(p);
        let id = view(a).unwrap().id;
        let at = Pos2::new(600.0, 400.0);
        a.with_view(id, |v, s| v.drop_series(0, pet, Some(at), s));
        p.run_steps(3);
    };
    drop(&mut p);
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    let content = study(&mut p).active().unwrap();
    assert!(content.row.id == ct && content.over().is_none());

    drop(&mut p);
    p.get_by_label("Fusion: lay it over").click();
    settle(&mut p);
    let content = study(&mut p).active().unwrap();
    assert_eq!(content.row.id, ct);
    assert_eq!(content.over().map(|o| o.row.id), Some(pet));

    drop(&mut p);
    p.get_by_label("Show it here").click();
    settle(&mut p);
    let content = study(&mut p).active().unwrap();
    assert!(content.row.id == pet && content.over().is_none());
    assert_eq!(content.state(), State::Shown);
}

#[test]
fn other_planes_open_in_mpr_at_the_same_place_with_the_same_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    fuse(&mut p, "PET");
    go_to(&mut p, HOT[2]);
    study(&mut p).apply(Command::DragWindow { dx: 30.0, dy: 5.0 });
    p.run_steps(2);
    let window = study(&mut p).active().unwrap().viewport.windowing();
    let over = study(&mut p).active_mut().unwrap().over_mut().unwrap();
    over.opacity = 0.7;
    let above = over.look.as_mut().unwrap();
    above.window.width /= 2.0;
    above.invert = true;
    let above = above.clone();
    let id = study(&mut p).study;
    // The images are axial already.
    tool(&mut p, "Axial");
    assert!(app(&mut p).features.mpr.window(1).is_none());
    for (tab, view) in [(1, Some(View::Coronal)), (2, None)] {
        match view {
            Some(_) => tool(&mut p, "Coronal"),
            None => choose(&mut p, "2D/3D", "2D Orthogonal MPR"),
        }
        until(&mut p, "planes", |a| {
            let scene = a.features.mpr.window(tab).and_then(|w| w.scene());
            scene.is_some_and(|s| s.over.is_some())
        });
        p.run_steps(2);
        let scene = app(&mut p).features.mpr.window(tab).unwrap();
        let scene = scene.scene().unwrap();
        assert_eq!(scene.enlarged, view);
        let look = &scene.base.look;
        let now = window.unwrap();
        assert_eq!((look.window, look.voi), (now.window, now.function));
        let on_top = &scene.over.as_ref().unwrap();
        assert_eq!((&on_top.layer.look, on_top.opacity), (&above, 0.7));
        assert!((scene.planes.get().crosshair()[2] - HOT[2]).abs() < 1.1);
        app(&mut p).open(id, None);
        p.run_steps(3);
    }
}

/// 3D MPR, MIP and rendering show the window and the colours of the images, and begin with the
/// whole volume. A rendering of CT keeps its own window until the user has set one without soft tissues.
#[test]
fn volumes_open_with_the_window_and_colours_of_the_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, HOT[2]);
    let id = study(&mut p).study;
    let volume = |p: &mut Program, entry: &str| {
        choose(p, "2D/3D", entry);
        until(p, "3D", |a| {
            a.features.volume3d.settled() && !a.features.volume3d.is_empty()
        });
        let window = app(p).features.volume3d.newest().unwrap();
        let scene = window.scene().unwrap();
        let shown = (scene.look.clone(), scene.curve.clone());
        app(p).open(id, None);
        p.run_steps(3);
        shown
    };
    let (_, first) = volume(&mut p, "3D Volume Rendering");

    study(&mut p).apply(Command::DragWindow { dx: 30.0, dy: 5.0 });
    study(&mut p).apply(Command::SetClut(viewer_engine::Clut::Named("Hot".into())));
    study(&mut p).apply(Command::SetInvert(true));
    p.run_steps(2);
    let window = study(&mut p).active().unwrap().viewport.windowing();
    let window = window.unwrap();
    let same = |look: &crate::mpr::look::Look| {
        assert_eq!((look.window, look.voi), (window.window, window.function));
        assert_eq!(crate::mpr::look::CLUTS[look.clut].name, "Hot");
        assert!(look.invert);
    };
    let (look, _) = volume(&mut p, "3D MIP");
    same(&look);
    let (_, set) = volume(&mut p, "3D Volume Rendering");
    // This one begins below the soft tissues, which would hide vessels and bone.
    assert!(window.window.center - window.window.width / 2.0 < 100.0);
    assert_eq!(set.window(), first.window());
    // Of "Hot": from black over red to white.
    assert_eq!((set.color_at(0.0), set.color_at(1.0)), ([0.0; 3], [1.0; 3]));

    choose(&mut p, "2D/3D", "3D MPR");
    until(&mut p, "3D MPR", |a| {
        a.features
            .mpr
            .window(1)
            .is_some_and(|w| w.scene().is_some())
    });
    let scene = app(&mut p).features.mpr.window(1).unwrap().scene().unwrap();
    same(&scene.base.look);
    assert_eq!(scene.enlarged, None);
    let planes = scene.planes.get();
    assert_eq!(planes.crosshair(), planes.grid().center());

    let vessels = viewer_types::Window {
        center: 350.0,
        width: 500.0,
    };
    app(&mut p).open(id, None);
    p.run_steps(3);
    study(&mut p).apply(Command::SetWindowValues(vessels));
    p.run_steps(2);
    let (_, set) = volume(&mut p, "3D Volume Rendering");
    assert_eq!(set.window(), vessels);
}

/// What is on may push other tools into the menu, and they say there whether they are on.
#[test]
fn tools_in_the_menu_say_whether_they_are_on() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    p.set_size(vec2(1000.0, 668.0));
    fuse(&mut p, "PET");
    let slab = Slab {
        kind: SlabKind::Mean,
        images: 3,
    };
    study(&mut p).slab_in(0, Some(slab)).unwrap();
    settle(&mut p);
    let sync = "Sync: the other images of the study show the same position";
    let is_on = |p: &Program, name: &str| {
        let node = p.get_by_label(name);
        node.accesskit_node().toggled() == Some(Toggled::True)
    };
    for name in ["Full", "Series on top", "Thick slab", sync] {
        assert!(p.query_by_label(name).is_none(), "{name}");
    }
    p.get_by_label(crate::overflow::MORE).click();
    p.run_steps(4);
    for name in ["Annotations", "Series on top", "Thick slab"] {
        assert!(p.query_all_by_label_contains(name).count() > 0, "{name}");
    }
    assert!(is_on(&p, "Simple") && !is_on(&p, "None"));
    let before = app(&mut p).settings_mut().viewer.sync_position;
    assert_eq!(is_on(&p, sync), before);
    p.get_by_label(sync).scroll_to_me();
    p.run_steps(4);
    p.get_by_label(sync).click();
    p.run_steps(3);
    assert_eq!(app(&mut p).settings_mut().viewer.sync_position, !before);
    assert_eq!(is_on(&p, sync), !before);
}

#[test]
fn the_menu_bar_has_them_too() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, HOT[2]);
    show_menu_bar(&mut p);
    let pick = |p: &mut Program, menu: &str, sub: Option<&str>, entry: &str| {
        // Toolbars have some of the names, too, but below.
        let all = p.query_all_by_label(menu);
        let top = all.min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
        top.unwrap().click();
        p.run_steps(4);
        if let Some(sub) = sub {
            entry_with_menu(p, sub);
            p.run_steps(4);
        }
        let all = p.query_all_by_label(entry);
        all.last().expect(entry).click();
        p.run_steps(3);
    };
    pick(&mut p, "2D Viewer", Some("Fusion"), "PT 2  PET");
    settle(&mut p);
    let pet = series(&mut p, "PET");
    let over = |p: &mut Program| study(p).active().unwrap().over().map(|o| o.row.id);
    assert_eq!(over(&mut p), Some(pet));
    pick(&mut p, "2D Viewer", Some("Thick Slab"), "MIP - Maximum");
    settle(&mut p);
    let slab = study(&mut p).active().unwrap().slab().unwrap();
    assert_eq!(slab.kind, SlabKind::Max);
    pick(&mut p, "2D Viewer", Some("Fusion"), "Off");
    settle(&mut p);
    assert_eq!(over(&mut p), None);
    pick(&mut p, "2D Viewer", Some("Thick Slab"), "Off");
    settle(&mut p);
    assert_eq!(study(&mut p).active().unwrap().slab(), None);

    let id = study(&mut p).study;
    pick(&mut p, "2D Viewer", Some("Orientation"), "Sagittal");
    app(&mut p).open(id, None);
    p.run_steps(3);
    pick(&mut p, "3D Viewer", None, "2D Orthogonal MPR");
    for (tab, view) in [(1, Some(View::Sagittal)), (2, None)] {
        until(&mut p, "planes", |a| {
            a.features
                .mpr
                .window(tab)
                .is_some_and(|w| w.scene().is_some())
        });
        let scene = app(&mut p)
            .features
            .mpr
            .window(tab)
            .unwrap()
            .scene()
            .unwrap();
        assert_eq!(scene.enlarged, view);
        assert!((scene.planes.get().crosshair()[2] - HOT[2]).abs() < 1.1);
    }
}

/// PET is stored in Bq/ml here, and its usual windows are named by their SUV.
#[test]
fn windows_of_pet_are_in_suv() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let pet = series(&mut p, "PET");
    let a = app(&mut p);
    let id = view(a).unwrap().id;
    a.with_view(id, |v, s| v.show_series(0, pet, s));
    settle(&mut p);
    let (usual, _) = study(&mut p).presets();
    assert_eq!(
        study(&mut p).preset_text(&usual[0]),
        "SUV 0-5   2.50 / 5.00 SUVbw"
    );
    study(&mut p).apply(Command::SetWindowValues(usual[0].window()));
    settle(&mut p);
    let window = study(&mut p)
        .active()
        .unwrap()
        .viewport
        .windowing()
        .unwrap();
    assert!((window.window.width * SUV_FACTOR - 5.0).abs() < 1e-6);
    let texts = written(&mut p);
    let shown = |t: &String| t == "SUV 0-5, WL: 2.50 WW: 5.00 SUVbw";
    assert!(texts.iter().any(shown), "{texts:?}");
}

/// The values of a protocol for PET are SUV, and count only for PET.
#[test]
fn a_protocol_begins_with_its_window_in_suv() {
    use viewer_engine::{Grid, HangingProtocol, LayoutRule, OpeningWindow};
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = view(app(&mut p)).unwrap().id;
    let protocol = HangingProtocol {
        modalities: vec!["PT".into(), "CT".into()],
        layout: LayoutRule::Grid(Grid::new(2, 2)),
        window: OpeningWindow::Values {
            center: 4.0,
            width: 8.0,
        },
        ..HangingProtocol::named("PET first")
    };
    app(&mut p).with_view(id, |v, s| v.apply_protocol(&protocol, s));
    settle(&mut p);
    let mut seen = Vec::new();
    for content in study(&mut p).tiles().iter().filter_map(Tile::content) {
        let window = content.viewport.windowing().unwrap().window;
        // Values of the file are Bq/ml.
        let suv = [window.center, window.width].map(|v| v * SUV_FACTOR);
        let is_it = (suv[0] - 4.0).abs() < 1e-6 && (suv[1] - 8.0).abs() < 1e-6;
        seen.push((content.row.description.clone(), is_it));
    }
    seen.sort();
    // Without the weight there is no SUV, and the image keeps its own window.
    let wanted = [
        ("CT", false),
        ("PET", true),
        ("PET moved", true),
        ("PET no weight", false),
    ];
    assert_eq!(seen, wanted.map(|(name, is_it)| (name.to_owned(), is_it)));
}

/// As "AUTOMATIC FUSE" does it, and the values of an ROI on the CT are those of the PET too.
#[test]
fn a_pet_ct_opens_fused_and_an_roi_on_the_ct_has_the_uptake() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), data::STUDIES, data::make);
    app(&mut p).report = None;
    let over = |p: &mut Program| {
        let tiles = study(p).tiles().iter();
        let names = tiles.map(|t| {
            let c = t.content().unwrap();
            (c.row.modality.clone(), c.over().map(|o| o.name()))
        });
        names.collect::<Vec<_>>()
    };
    open(&mut p, "EX-3001");
    until(&mut p, "fusion", |a| {
        let v = view(a).unwrap();
        let first = v.tiles()[0].content();
        v.settled() && first.is_some_and(|c| c.over().is_some_and(|o| o.settled()))
    });
    let found = over(&mut p);
    assert_eq!(found[0].0, "CT");
    assert!(
        found[0].1.as_ref().is_some_and(|n| n.contains("PET")),
        "{found:?}"
    );
    assert_eq!(found[1], ("PT".to_owned(), None));

    // Around the hot sphere, which has a radius of 12 mm and an even uptake.
    go_to(&mut p, HOT[2]);
    let header = study(&mut p).active().unwrap().header().unwrap();
    let plane = header.geometry.unwrap();
    let (x, y, _) = plane.patient_to_pixel(HOT);
    let r = 6.0 / plane.col_spacing;
    study(&mut p)
        .rois_mut()
        .set_tool(Some(viewer_roi_tools::Tool::Rect));
    until(&mut p, "description", |a| {
        let a = view(a).unwrap().rois();
        a.is_described(0)
    });
    study(&mut p)
        .rois_mut()
        .draw(
            0,
            viewer_roi_tools::Tool::Rect,
            &[[x - r, y - r], [x + r, y + r]],
            false,
        )
        .unwrap();
    let wanted = format!("PT max {HOT_SUV:.2} ");
    until(&mut p, "values", |a| {
        let labels = view(a).unwrap().rois().labels();
        let mut lines = labels.iter().flat_map(|l| &l.lines);
        lines.any(|l| l.starts_with(&wanted))
    });

    // Without the setting nothing is laid over anything.
    app(&mut p).settings_mut().viewer.pet.fuse = false;
    let (v, row) = (study(&mut p).id, study(&mut p).study);
    app(&mut p).close_view(v);
    app(&mut p).open(row, None);
    settle(&mut p);
    until(&mut p, "places", |a| {
        let mut all = view(a).unwrap().tiles().iter().filter_map(Tile::content);
        all.all(super::Content::is_placed)
    });
    p.run_steps(4);
    assert!(over(&mut p).iter().all(|o| o.1.is_none()));
}
