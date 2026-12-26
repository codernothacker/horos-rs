//! Open studies, with clicks, keys and drags.

use super::{State, StudyView, Tile, Title};
use crate::app::App;
use crate::testing::*;
use eframe::egui::{self, Key, Modifiers, PointerButton, pos2, vec2};
use egui_kittest::kittest::Queryable;

#[test]
fn open_scroll_and_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0001");
    assert_eq!(shown(&mut p), (1, 400.0, true));

    for (key, number) in [
        (Key::End, 20),
        (Key::ArrowDown, 20),
        (Key::ArrowUp, 19),
        (Key::PageUp, 9),
        (Key::Home, 1),
        (Key::ArrowUp, 1),
    ] {
        p.key_press(key);
        p.step();
        assert_eq!(shown(&mut p), (number, 400.0, true), "{key:?}");
    }

    let image = p.get_by_label("Image 1 of 20").rect();
    p.hover_at(image.center());
    p.step();
    wheel(&mut p, -3.0, Modifiers::NONE);
    assert_eq!(shown(&mut p).0, 4);
    wheel(&mut p, 1.0, Modifiers::NONE);
    assert_eq!(shown(&mut p).0, 3);

    // Zooming keeps the slice, and the point under the pointer.
    let at = image.center() + vec2(60.0, -40.0);
    p.hover_at(at);
    p.step();
    let under = |p: &mut Program| {
        let v = &view(app(p)).unwrap().active().unwrap().viewport;
        let at = at - image.min;
        let map = v.view().unwrap().screen_to_pixel(v.size());
        (
            map.apply([at.x, at.y].map(f64::from)),
            v.view().unwrap().zoom,
        )
    };
    let (before, zoom) = under(&mut p);
    for _ in 0..5 {
        wheel(&mut p, 2.0, Modifiers::COMMAND);
    }
    // egui spreads zooming over several passes.
    p.run_steps(60);
    let (after, larger) = under(&mut p);
    assert!(larger > zoom * 1.05, "{zoom} {larger}");
    assert!((before[0] - after[0]).abs() < 0.01 && (before[1] - after[1]).abs() < 0.01);
    assert_eq!(shown(&mut p).0, 3);

    let center = image.center();
    drag(&mut p, PointerButton::Primary, center, vec2(80.0, 0.0));
    let (number, width, _) = shown(&mut p);
    assert!(number == 3 && width > 400.0, "{number} {width}");
    drag(&mut p, PointerButton::Middle, center, vec2(50.0, 30.0));
    let (moved, same) = under(&mut p);
    assert_eq!(same, larger);
    assert!(moved[0] < after[0] && moved[1] < after[1]);

    tool(&mut p, "Invert (I)");
    p.step();
    let state = |p: &mut Program| {
        let v = &view(app(p)).unwrap().active().unwrap().viewport;
        v.state().clone()
    };
    assert!(state(&mut p).invert);
    tool(&mut p, "Reset (R)");
    p.step();
    assert!(!state(&mut p).invert);
    assert_eq!(shown(&mut p).1, 400.0);
    assert!((under(&mut p).1 - zoom).abs() < 1e-9);
}

#[test]
fn layouts_windows_and_a_broken_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0003");
    choose(&mut p, "Windows", "Layout 2 x 2");
    p.step();
    until(&mut p, "tiles", |a| {
        let v = view(a).unwrap();
        v.tiles().len() == 4 && v.settled()
    });
    let four = |a: &App| {
        let v = view(a).unwrap();
        let series: Vec<_> = v.tiles().iter().filter_map(Tile::series).collect();
        let shown = v.tiles().iter().filter_map(Tile::content);
        (series, shown.filter(|c| c.shown().is_some()).count())
    };
    let (mut series, images) = four(app(&mut p));
    series.sort_by_key(|s| s.0);
    series.dedup();
    assert_eq!((series.len(), images), (4, 4));

    // The keys act on the tile that was clicked. Its third image is damaged.
    p.get_by_label("Image 1 of 5").click();
    p.step();
    for (number, good) in [(2, true), (3, false), (4, true)] {
        p.key_press(Key::ArrowDown);
        p.step();
        let (now, _, is_shown) = shown(&mut p);
        assert_eq!((now, is_shown), (number, good));
        let v = view(app(&mut p)).unwrap();
        let failed = matches!(v.active().unwrap().state(), State::Failed(_));
        assert_eq!(failed, !good);
        let others = v.tiles().iter().filter_map(Tile::content);
        assert!(others.filter(|c| c.state() == State::Shown).count() >= 3);
        if !good {
            p.get_by_label_contains("Image 3 of 5 cannot be shown");
        }
    }

    // A series from the list onto the first tile.
    let onto = p.get_by_label("Image 4 of 5").rect().center();
    let from = p.get_by_label_contains("Multi-frame").rect().center();
    drag(&mut p, PointerButton::Primary, from, onto - from);
    p.run_steps(3);
    // It could also be laid over the one that is there.
    p.get_by_label("Show it here").click();
    p.run_steps(3);
    until(&mut p, "dropped", |a| view(a).unwrap().settled());
    assert_eq!(p.query_all_by_label("Image 1 of 10").count(), 2);

    // Its own window and back keep what is shown.
    let id = view(app(&mut p)).unwrap().id;
    for _ in 0..3 {
        app(&mut p).tear_off(id);
        p.step();
        assert!(app(&mut p).is_torn_off(id));
        app(&mut p).dock(id);
        p.step();
        assert_eq!(view(app(&mut p)).unwrap().tiles().len(), 4);
    }
    assert_eq!(p.query_all_by_label("Image 1 of 10").count(), 2);
    app(&mut p).close_view(id);
    p.step();
    assert!(view(app(&mut p)).is_none());
}

#[test]
fn tiles_follow_each_other_when_linked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0100");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 2);
    // Tiles follow when the positions of all images are read, which can take longer.
    until(&mut p, "two series", |a| {
        let v = view(a).unwrap();
        let mut contents = v.tiles().iter().filter_map(Tile::content);
        v.settled() && contents.all(super::Content::is_placed)
    });
    assert_eq!(images(&mut p), [1, 1]);
    p.key_press(Key::ArrowDown);
    assert_eq!(images(&mut p), [2, 2]);
    // The follower has not changed by itself, so it does not pull the first one along.
    app(&mut p).settings_mut().viewer.sync_position = false;
    p.key_press(Key::ArrowDown);
    assert_eq!(images(&mut p), [3, 2]);
    app(&mut p).settings_mut().viewer.sync_position = true;
    p.step();
    assert_eq!(images(&mut p), [3, 2]);

    let state = |p: &mut Program, tile: usize| {
        let v = view(app(p)).unwrap();
        v.tiles()[tile].content().unwrap().viewport.clone()
    };
    let first = p.get_all_by_label("Image 3 of 12").next().unwrap().rect();
    for linked in [false, true] {
        let settings = &mut app(&mut p).settings_mut().viewer;
        (settings.sync_window, settings.sync_zoom) = (linked, linked);
        let before = state(&mut p, 1);
        drag(
            &mut p,
            PointerButton::Primary,
            first.center(),
            vec2(40.0, 0.0),
        );
        drag(
            &mut p,
            PointerButton::Middle,
            first.center(),
            vec2(30.0, 9.0),
        );
        let (a, b) = (state(&mut p, 0), state(&mut p, 1));
        assert_eq!(b.windowing() != before.windowing(), linked);
        assert_eq!(b.view() != before.view(), linked);
        if linked {
            assert_eq!(a.windowing(), b.windowing());
            let (a, b) = (a.free_view().unwrap(), b.free_view().unwrap());
            assert!((a.center[0] - b.center[0]).abs() < 1e-9 && (a.zoom - b.zoom).abs() < 1e-9);
        }
        // Following is not something to undo there.
        assert!(!b.can_undo());
    }
}

/// The number of the image that each tile really shows.
fn images(p: &mut Program) -> Vec<usize> {
    until(p, "images", |a| view(a).unwrap().settled());
    let tiles = view(app(p)).unwrap().record();
    tiles.iter().map(|t| t.shown.unwrap()).collect()
}

/// Of 12 axial slices from z = 10 to z = 120, numbered to the head and to the feet. Every pixel
/// has the value z, but the last one.
pub(crate) fn opposite(folder: &std::path::Path) -> std::io::Result<usize> {
    use make_test_data::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
    let mut files = Files::new(folder);
    for (series, name) in [(1, "To the head"), (2, "To the feet")] {
        for i in 1..=12_u32 {
            let z = f64::from(if series == 1 { i } else { 13 - i }) * 10.0;
            let mut picture = Canvas::new(32, 32, z as f32);
            // Not empty, or the series would be opened at its middle.
            picture.square(31, 31, 1, z as f32 + 1.0);
            let image = Dicom::new(190, series, i, CT_CLASS, "CT", name)
                .patient("Example^Opposite", "EX-0190", "19700101", "O")
                .study("20260402", "Opposite")
                .plane([-31.0, -31.0, z], "1\\0\\0\\0\\1\\0", [2.0, 2.0], 10.0)
                .signed(&picture, -1024.0, 1.0);
            files.write(&format!("{series}-{i:02}.dcm"), image.bytes(EXPLICIT))?;
        }
    }
    Ok(files.count)
}

/// Images have the numbers of their files in both, and all that depends on positions is as in a
/// series that runs the other way.
#[test]
fn series_that_run_in_opposite_directions() {
    use super::slab::Slab;
    use viewer_engine::{SlabKind, header_edge_labels};
    use viewer_types::Pixels;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, opposite);
    app(&mut p).report = None;
    open(&mut p, "EX-0190");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 2);
    let placed = |a: &App| {
        let v = view(a).unwrap();
        let mut contents = v.tiles().iter().filter_map(Tile::content);
        v.settled() && contents.all(super::Content::is_placed)
    };
    until(&mut p, "two series", placed);
    // The value, the number of the file, and the letters at the sides.
    let shown = |p: &mut Program, tile: usize| {
        until(p, "images", |a| view(a).unwrap().settled());
        let content = view(app(p)).unwrap().tiles()[tile].content().unwrap();
        let (_, loaded) = content.shown().unwrap();
        let Pixels::Gray(values) = &loaded.frame.pixels else {
            panic!("not grey")
        };
        let header = &loaded.header;
        let sides = header_edge_labels(header, &content.viewport.view().unwrap());
        (values[40], header.file.instance_number.unwrap(), sides)
    };
    // Each begins with its first image, until one is moved.
    assert_eq!(images(&mut p), [1, 1]);
    for (key, numbers) in [
        (Key::ArrowDown, [2, 11]),
        (Key::ArrowDown, [3, 10]),
        (Key::End, [12, 1]),
        (Key::ArrowUp, [11, 2]),
        (Key::Home, [1, 12]),
        (Key::End, [12, 1]),
        (Key::ArrowUp, [11, 2]),
    ] {
        p.key_press(key);
        p.step();
        assert_eq!(images(&mut p), numbers);
        let [a, b] = [0, 1].map(|tile| shown(&mut p, tile));
        assert_eq!([a.1, b.1].map(|n| n as usize), numbers);
        assert_eq!((a.0, a.2.clone()), (b.0, b.2));
        assert_eq!((a.2.left.as_str(), a.2.top.as_str()), ("R", "A"));
    }
    // The other one leads.
    app(&mut p).view_mut(id).unwrap().activate(1);
    p.key_press(Key::ArrowDown);
    p.step();
    assert_eq!(images(&mut p), [10, 3]);
    for cell in view(app(&mut p)).unwrap().tiles() {
        let written = &cell.content().unwrap().cells()[0].written;
        assert!(written.iter().all(|w| !w.0.starts_with("Instance")));
    }

    // The slabs begin at 100 and go on in the direction of each series.
    app(&mut p).settings_mut().viewer.sync_position = false;
    for (tile, kind, wanted) in [
        (0, SlabKind::Mean, 110.0),
        (1, SlabKind::Mean, 90.0),
        (0, SlabKind::Max, 120.0),
        (1, SlabKind::Max, 100.0),
        (0, SlabKind::Min, 100.0),
        (1, SlabKind::Min, 80.0),
    ] {
        let v = app(&mut p).view_mut(id).unwrap();
        v.activate(tile);
        let slab = Some(Slab { kind, images: 3 });
        v.active_mut().unwrap().set_slab(slab);
        p.run_steps(2);
        assert_eq!(shown(&mut p, tile).0, wanted, "{tile} {kind:?}");
    }

    // A view that a version before has saved shows the same images: it counted from the feet in
    // both. The slab was that of 80, 90 and 100.
    let saved = app(&mut p).view(id).unwrap().save();
    let mut old = serde_json::to_value(&saved).unwrap();
    assert_eq!(old["order"], 1);
    old.as_object_mut().unwrap().remove("order");
    old["tiles"][1]["image"] = 7.into();
    old["tiles"][1]["first"] = 7.into();
    let library = app(&mut p).library().unwrap().clone();
    let read = |value: &serde_json::Value| {
        let mut view: super::SavedView = serde_json::from_value(value.clone()).unwrap();
        view.follow_order(&library);
        serde_json::to_value(&view).unwrap()
    };
    let now = read(&old);
    let places = |v: &serde_json::Value| [0, 1].map(|i| v["tiles"][i]["image"].as_u64().unwrap());
    assert_eq!(places(&now), [9, 2]);
    // Only once.
    assert_eq!(read(&now), now);
    // Without the slab it is the image itself. What cannot be found begins at the first image.
    old["tiles"][1]["slab"] = serde_json::Value::Null;
    assert_eq!(places(&read(&old)), [9, 4]);
    old["tiles"][1]["image"] = 70.into();
    assert_eq!(places(&read(&old)), [9, 0]);
    // Among key images: the first of two is now the second one.
    let series = view(app(&mut p)).unwrap().tiles()[1].content().unwrap();
    let all = library.frame_entries(series.row.id).unwrap();
    for place in [2, 8] {
        library.set_key_image(all[place].image, 0, true).unwrap();
    }
    old["tiles"][1]["image"] = 0.into();
    old["tiles"][1]["only_key_images"] = true.into();
    assert_eq!(places(&read(&old)), [9, 1]);
}

/// A study with an axial, a sagittal, and a coronal series, and one that was moved.
fn planes(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 2, 2);
    until(&mut p, "four series", |a| {
        let v = view(a).unwrap();
        let placed = |t: &Tile| t.content().is_some_and(super::Content::is_placed);
        v.settled() && v.tiles().iter().all(placed)
    });
    p.step();
    p
}

#[test]
fn reference_lines_and_refusals() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = planes(folder.path());
    p.key_press(Key::PageDown);
    assert_eq!(images(&mut p), [11, 1, 1, 1]);
    let lines = |p: &mut Program| -> Vec<Vec<[[f64; 2]; 2]>> {
        let v = view(app(p)).unwrap();
        let marks = v.tiles().iter().map(|t| &t.content().unwrap().marks);
        let ends = |m: &super::link::Marks| m.lines.iter().map(|l| [l.1.from, l.1.to]).collect();
        marks.map(ends).collect()
    };
    // Slice 11 is at z = 45, and row r of the others is at z = 127 - 2 r.
    let all = lines(&mut p);
    assert!(all[0].is_empty() && all[3].is_empty());
    for line in [&all[1], &all[2]] {
        let [[a, b]] = line[..] else {
            panic!("{line:?}")
        };
        assert!((a[1] - 41.0).abs() < 1e-6 && (b[1] - 41.0).abs() < 1e-6);
        assert!((a[0] - b[0]).abs() > 127.9);
    }
    p.get_by_label_contains("Not linked: the series have different or unknown frames");
    assert_eq!(
        p.query_all_by_label("Not linked: the planes are not parallel")
            .count(),
        2
    );
    // The long reason leaves room for who it is, also in small tiles.
    p.set_size(vec2(1000.0, 640.0));
    p.run_steps(4);
    for tile in view(app(&mut p)).unwrap().tiles() {
        let written = &tile.content().unwrap().cells()[0].written;
        let has = |start: &str| written.iter().any(|w| w.0.starts_with(start));
        for text in ["Example, Planes", "EX-0101, 1 Jan 1970", "WL: "] {
            assert!(has(text), "{text}: {written:?}");
        }
    }
    let settings = &mut app(&mut p).settings_mut().viewer;
    (settings.sync_position, settings.reference_ends) = (false, true);
    settings.sync_zoom = false;
    p.step();
    // The planes of the first and the last slice too; no reason to say anything there.
    assert_eq!(
        lines(&mut p).iter().map(Vec::len).collect::<Vec<_>>(),
        [0, 3, 3, 0]
    );
    assert!(p.query_by_label_contains("not parallel").is_none());
    app(&mut p).settings_mut().viewer.reference_lines = false;
    p.step();
    assert!(lines(&mut p).iter().all(Vec::is_empty));
    assert!(p.query_by_label_contains("Not linked").is_none());
}

#[test]
fn the_same_point_in_all_tiles() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = planes(folder.path());
    let axial = p.get_all_by_label("Image 1 of 12").next().unwrap().rect();
    // Where x = 1, y = 1 is: beside the middle of the image, by half a pixel each. It is
    // fitted into what the controls leave free.
    let middle = {
        let content = view(app(&mut p)).unwrap().tiles()[0].content().unwrap();
        let at = content.viewport.pixel_to_screen([63.5, 63.5]).unwrap();
        axial.min + vec2(at[0] as f32, at[1] as f32) / p.ctx.pixels_per_point()
    };
    p.hover_at(middle);
    p.step();
    assert_eq!(images(&mut p), [1, 1, 1, 1]);
    let content = |p: &mut Program, i: usize| {
        let v = view(app(p)).unwrap();
        let c = v.tiles()[i].content().unwrap();
        let hit = c.marks.point.map(|h| (h.index + 1, h.pixel));
        (hit, c.marks.refused.clone())
    };
    p.event(egui::Event::ModifiersChanged(Modifiers::SHIFT));
    p.step();
    // x = 0 is between the slices at -5 and 5, both of which are there (6 is missing, at -5).
    let shown = images(&mut p);
    let (hit, _) = content(&mut p, 0);
    let (_, at) = hit.expect("a point on the image itself");
    assert!((at[0] - 63.5).abs() < 0.6 && (at[1] - 63.5).abs() < 0.6);
    let (sagittal, _) = content(&mut p, 1);
    let (number, pixel) = sagittal.unwrap();
    // Eleven images from x = 55 down: 1 to 6 to 5, and the rest from -15.
    assert_eq!((number, shown[1]), (6, 6));
    assert!((pixel[0] - at[1]).abs() < 1e-3, "{pixel:?}");
    // The axial slice is at z = -55, row (127 + 55) / 2.
    assert!((pixel[1] - 91.0).abs() < 1e-6);
    let (coronal, _) = content(&mut p, 2);
    let (number, pixel) = coronal.unwrap();
    assert!((number == 6 || number == 7) && shown[2] == number);
    assert!((pixel[0] - at[0]).abs() < 1e-3);
    let (moved, reason) = content(&mut p, 3);
    assert!(moved.is_none() && shown[3] == 1);
    assert!(
        reason
            .unwrap()
            .starts_with("Point not shown: the series have different")
    );
    p.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    p.step();
    assert!(content(&mut p, 0).0.is_none());
    assert_eq!(images(&mut p), shown);
}

/// Corner text with names longer than the tile, in the font of the program.
#[test]
fn corner_text_never_meets() {
    use super::Settings;
    use super::text::ImageText;
    use eframe::egui::{Rect, pos2};
    use std::sync::Arc;
    use viewer_engine::{FileHeader, FrameHeader, ImageInfo, LoadedFrame, Viewport};
    use viewer_types::{Frame, Pixels, PlaneGeometry, VoiFunction};

    let name = "Example-Wolfeschlegelstein^Maximiliane Alexandra Theodora";
    let text = |t: &str| Some(t.to_owned());
    let file = FileHeader {
        patient_name: text(name),
        patient_id: text("EXAMPLE-WITH-A-VERY-LONG-NUMBER-0123456"),
        patient_birth_date: text("19700101"),
        patient_sex: text("O"),
        accession_number: text("ACC-2026-0001234"),
        study_date: text("20260401"),
        study_time: text("101500"),
        study_description: text("Chest and abdomen with contrast, three phases"),
        series_description: text("Arterial phase, thin slices, soft tissue kernel"),
        modality: text("CT"),
        series_number: Some(1203),
        instance_number: Some(2048),
        ..FileHeader::default()
    };
    let frame = Frame {
        width: 8,
        height: 8,
        pixels: Pixels::Gray((0..64).map(|v| v as f32 * 60.0).collect()),
        inverted: false,
        geometry: None,
        pixel_spacing: Some([40.0; 2]),
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    let (sin, cos) = 0.6_f64.sin_cos();
    let header = Arc::new(FrameHeader {
        file: Arc::new(file),
        width: 8,
        height: 8,
        pixel_spacing: frame.pixel_spacing,
        slice_thickness: Some(0.625),
        geometry: Some(PlaneGeometry {
            origin: [0.0, 0.0, -1234.5],
            row_dir: [cos, sin, 0.0],
            col_dir: [-sin * 0.8, cos * 0.8, 0.6],
            col_spacing: 40.0,
            row_spacing: 40.0,
        }),
        ..FrameHeader::default()
    });
    let loaded = LoadedFrame::new(frame, Arc::clone(&header));
    // The date as in the corner of an image that is not below the name.
    let title = |hidden: bool| Title {
        title: "14 November 2025".into(),
        day: "14 Nov 2025".into(),
        who: (!hidden).then(|| {
            (
                "Example-Wolfes, Alexandra".into(),
                "EX-0123456, 1 Feb 1960, F".into(),
            )
        }),
        color: crate::look::NOW,
        other: 0.0,
        by_image: false,
        series_first: false,
    };
    let levels = [false, true].map(|hide| [false, true].map(|simple| (hide, simple)));
    for (hide_identity, simple) in levels.into_iter().flatten() {
        for side in [150.0, 250.0, 400.0] {
            let area = Rect::from_min_size(pos2(10.0, 10.0), vec2(side, side));
            let mut viewport = Viewport::new(2048, [f64::from(side); 2]);
            viewport.set_image(ImageInfo::of(&loaded));
            let header = Arc::clone(&header);
            let title = title(hide_identity);
            let no_suv = viewer_engine::AnnotationLine {
                text: "No SUV: missing PatientWeight or something else that is told here".into(),
                rank: 1,
            };
            let mut p = egui_kittest::Harness::new_ui_state(
                move |ui, written: &mut Vec<(String, Rect)>| {
                    crate::theme::apply(ui.ctx());
                    let text = ImageText {
                        title: simple.then_some(&title),
                        series: "Thorax with a long description".into(),
                        obstacles: Vec::new(),
                        line: f32::INFINITY,
                        above: area.top(),
                        width: f32::INFINITY,
                        free: area,
                        header: &header,
                        viewport: &viewport,
                        settings: &Settings {
                            hide_identity,
                            ..Settings::default()
                        },
                        repeated: false,
                        phase: None,
                        covered: true,
                        probe: Some("(3, 4)  1234.5 HU".into()),
                        pointed: Some("L 3.0  P 4.0  H 5.0".into()),
                        preset: None,
                        clut: Some("CLUT: Hot Iron".into()),
                        on_top: Some("PT WL: 3.00 WW: 6.00 SUVbw".into()),
                        more: vec![no_suv.clone()],
                        taken: Vec::new(),
                        right: 0.0,
                        scale: 1.0,
                    };
                    *written = text.draw(ui.painter(), area);
                },
                Vec::new(),
            );
            p.run();
            let written = p.state();
            for (i, (text, a)) in written.iter().enumerate() {
                assert!(area.contains_rect(*a), "{side}: {text}");
                // The rulers have no words, and may lie at the letter of a side.
                let words = |w: &&(String, Rect)| !text.is_empty() && !w.0.is_empty();
                for (other, b) in written[i + 1..].iter().filter(words) {
                    let both = a.intersect(*b);
                    let apart = both.width() < 0.01 || both.height() < 0.01;
                    assert!(apart, "{side}: {text} and {other}");
                }
            }
            let has = |start: &str| written.iter().any(|w| w.0.starts_with(start));
            let number = if simple { "1 of 2048" } else { "Im: 1/2048" };
            let numbers = has(number) && has("Instance: 2048");
            assert!(numbers && has("WL: "), "{side}: {written:?}");
            // All texts at once have room for it in every tile but the smallest.
            let room = simple || side > 200.0;
            let covered = has(viewer_engine::COVERED_BY_FILE);
            assert!(covered || !room, "{side}: {written:?}");
            // The whole name, over several lines where one is too short.
            let all: String = written.iter().map(|w| w.0.as_str()).collect();
            // The reason to its end, over several lines.
            assert!(
                all.contains("told here") || !room || side < 200.0,
                "{side}: {written:?}"
            );
            let last = if simple { "Alexandra" } else { "Theodora" };
            for part in ["Example-Wolfes", last] {
                assert_eq!(all.contains(part), !hide_identity, "{side}: {written:?}");
            }
            // Four letters and the lines above are never left out.
            assert!(written.len() >= 6, "{side}: {written:?}");
        }
    }
}

#[test]
fn every_image_says_whose_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    let id = view(app(&mut p)).unwrap().id;
    let check = |p: &mut Program, what: &str| {
        until(p, "images", |a| view(a).is_some_and(StudyView::settled));
        p.run_steps(3);
        let view = view(app(p)).unwrap();
        let mut seen = 0;
        for (i, tile) in view.tiles.iter().enumerate() {
            let Some(content) = tile.content().filter(|_| view.is_visible(i)) else {
                continue;
            };
            for cell in content.cells().iter().filter(|c| c.on_screen().is_some()) {
                let all: Vec<&str> = cell.written.iter().map(|w| w.0.as_str()).collect();
                let all = all.join("\n");
                for text in ["Example, Planes", "EX-0101", "1 Jan 1970"] {
                    assert!(all.contains(text), "{what}, tile {i}, {text}: {all}");
                }
                // The letters at the sides, and which image it is.
                assert!(all.contains(" of 1"), "{what}, tile {i}: {all}");
                seen += 1;
            }
        }
        assert!(seen > 0, "{what}");
    };
    for hidden in [false, true] {
        app(&mut p).settings_mut().viewer.controls_hidden = hidden;
        for (rows, columns) in [
            (1, 1),
            (1, 2),
            (2, 1),
            (2, 2),
            (1, 3),
            (2, 3),
            (3, 3),
            (3, 4),
        ] {
            app(&mut p).with_view(id, |view, services| {
                view.set_layout(rows, columns, services)
            });
            check(&mut p, &format!("{rows}x{columns}, hidden: {hidden}"));
        }
        app(&mut p).with_view(id, |view, services| {
            view.set_layout(1, 2, services);
            view.toggle_enlarged();
        });
        check(&mut p, &format!("one alone, hidden: {hidden}"));
        app(&mut p).with_view(id, |view, _| {
            view.toggle_enlarged();
            view.set_images(2, 3);
        });
        check(&mut p, &format!("six images, hidden: {hidden}"));
        app(&mut p).with_view(id, |view, _| view.set_images(1, 1));
        // In a window of its own.
        app(&mut p).tear_off(id);
        for (rows, columns) in [(1, 1), (2, 2), (3, 4)] {
            app(&mut p).with_view(id, |view, services| {
                view.set_layout(rows, columns, services)
            });
            check(
                &mut p,
                &format!("own window, {rows}x{columns}, hidden: {hidden}"),
            );
        }
        assert!(app(&mut p).is_torn_off(id));
        app(&mut p).dock(id);
    }
}

#[test]
fn a_loop_follows_the_clock_and_rests_when_stopped() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    // How long until the main window is drawn again.
    let rest = |p: &Program| p.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    let state = |p: &mut Program| {
        let time = super::cine::clock(&p.ctx).as_secs_f64();
        let content = view(app(p)).unwrap().active().unwrap();
        (time, content.viewport.state().frame, content.playing())
    };
    p.key_press(Key::ArrowDown);
    p.step();
    p.key_press(Key::Space);
    p.step();
    let (start, first, playing) = state(&mut p);
    assert!(playing);
    p.get_by_label("Stop (space bar)");
    // The files ask for 20 images per second, and a step here takes 0.25 s or so: images are
    // left out, and the loop keeps its speed.
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..40 {
        p.step();
        let (time, frame, _) = state(&mut p);
        assert_eq!(
            frame,
            (first + ((time - start) * 20.0 + 1e-3) as usize) % 12
        );
        assert!(rest(&p).as_secs_f64() <= 0.05, "{:?}", rest(&p));
        seen.insert(frame);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(seen.len() >= 4, "{seen:?}");

    p.key_press(Key::Space);
    p.step();
    let (_, stopped, playing) = state(&mut p);
    assert!(!playing);
    assert!(shown(&mut p).2);
    // Tooltips end first, and so do images that are still being read ahead: each may ask for one
    // more frame. After that it stays quiet. A loop that goes on would ask in every frame.
    let started = std::time::Instant::now();
    let mut quiet = 0;
    while quiet < 30 {
        let time = started.elapsed().as_secs();
        assert!(time < 20, "drawn all the time: {:?}", rest(&p));
        std::thread::sleep(std::time::Duration::from_millis(10));
        p.step();
        assert_eq!(state(&mut p).1, stopped);
        quiet = if rest(&p).as_secs() > 3600 {
            quiet + 1
        } else {
            0
        };
    }

    // Behind another tab nothing plays.
    p.key_press(Key::Space);
    p.step();
    assert!(state(&mut p).2);
    app(&mut p).show_studies();
    p.run_steps(3);
    assert!(!state(&mut p).2);
    // Going to an image by hand stops the loop too.
    let id = view(app(&mut p)).unwrap().id;
    let ctx = p.ctx.clone();
    let view = app(&mut p).view_mut(id).unwrap();
    view.toggle_cine(&ctx, 5.0);
    assert!(view.active().unwrap().playing());
    view.apply(viewer_engine::Command::Scroll(1));
    assert!(!view.active().unwrap().playing());
}

#[test]
fn layouts_images_side_by_side_and_one_tile_alone() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = planes(folder.path());
    // The chooser goes up to 4 x 4.
    choose(&mut p, "Windows", "Other Layout");
    p.get_by_label("Layout grid 4 x 4");
    p.get_by_label("Layout grid 1 x 3").click();
    p.run_steps(3);
    assert_eq!(images(&mut p), [1, 1, 1]);
    assert!(p.query_by_label("Layout grid 4 x 4").is_none());

    // Two rows of three images in the active tile. The wheel moves by a row.
    choose(&mut p, "Windows", "Image Tiling");
    p.get_by_label("Images grid 2 x 3").click();
    p.run_steps(3);
    images(&mut p);
    let cells = |p: &mut Program| {
        let content = view(app(p)).unwrap().tiles()[0].content().unwrap();
        let shown: Vec<_> = content.frames_on_screen().map(|(_, i)| i + 1).collect();
        (content.viewport.state().frame + 1, shown)
    };
    assert_eq!(cells(&mut p), (1, vec![1, 2, 3, 4, 5, 6]));
    let tile = p.get_all_by_label("Image 1 of 12").next().unwrap().rect();
    p.hover_at(tile.center());
    p.step();
    wheel(&mut p, -1.0, Modifiers::NONE);
    images(&mut p);
    assert_eq!(cells(&mut p), (4, vec![4, 5, 6, 7, 8, 9]));
    // A click makes the image under the pointer the current one, here the last.
    let last = tile.right_bottom() - vec2(tile.width() / 6.0, tile.height() / 4.0);
    p.drag_at(last);
    p.drop_at(last);
    p.run_steps(2);
    assert_eq!(cells(&mut p), (9, vec![4, 5, 6, 7, 8, 9]));
    p.run_steps(4);

    // A double-click shows one tile alone, and gives the images of the others back.
    let second = p.get_all_by_label("Image 1 of 11").next().unwrap().rect();
    let double = |p: &mut Program, at| {
        for _ in 0..2 {
            for pressed in [true, false] {
                // In one frame, because the time between frames here is too long.
                p.input_mut().events.push(egui::Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
        }
        p.run_steps(3);
    };
    p.hover_at(second.center());
    p.step();
    double(&mut p, second.center());
    until(&mut p, "one tile", |a| view(a).unwrap().settled());
    let large = p.get_by_label("Image 1 of 11").rect();
    assert!(large.width() > 2.9 * second.width());
    assert!(p.query_by_label_contains("of 12").is_none());
    let on_screen = |p: &mut Program| -> Vec<bool> {
        let v = view(app(p)).unwrap();
        let tiles = v.tiles().iter().filter_map(Tile::content);
        tiles.map(|c| c.frames_on_screen().count() > 0).collect()
    };
    assert_eq!(on_screen(&mut p), [false, true, false]);
    p.key_press(Key::Escape);
    p.run_steps(2);
    until(&mut p, "all tiles", |a| view(a).unwrap().settled());
    assert_eq!(p.get_by_label("Image 1 of 11").rect(), second);
    assert_eq!(on_screen(&mut p), [true; 3]);

    // Full screen, and back with Escape.
    p.key_press(Key::F11);
    p.run_steps(2);
    let id = view(app(&mut p)).unwrap().id;
    assert!(app(&mut p).covers_screen(id));
    assert!(p.query_by_label("Local Database").is_none());
    p.key_press(Key::Escape);
    p.run_steps(2);
    assert!(!app(&mut p).covers_screen(id));
}

#[test]
fn a_study_opens_as_its_kind_needs() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    for (name, tiles) in [("EX-0001", 1), ("EX-0002", 1), ("EX-0003", 2)] {
        open(&mut p, name);
        let v = view(app(&mut p)).unwrap();
        let shown = v.tiles().iter().filter(|t| t.series().is_some()).count();
        assert_eq!((v.tiles().len(), shown), (tiles, tiles), "{name}");
        let id = v.id;
        app(&mut p).close_view(id);
        p.run_steps(2);
    }
}

#[test]
fn key_images_are_marked_found_and_shown_alone() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    let series = view(app(&mut p)).unwrap().active().unwrap().row.id;
    let in_library = |p: &mut Program| -> Vec<usize> {
        let entries = app(p).library().unwrap().frame_entries(series).unwrap();
        let keys = entries.iter().enumerate().filter(|(_, e)| e.key_image);
        keys.map(|(i, _)| i + 1).collect()
    };
    let key = |a: &App| view(a).unwrap().active().unwrap().is_key();
    p.key_press(Key::ArrowDown);
    p.step();
    p.key_press(Key::K);
    p.step();
    // At once, before it is written.
    assert!(key(app(&mut p)));
    p.key_press(Key::End);
    p.step();
    tool(&mut p, "Key image (K)");
    p.step();
    let started = std::time::Instant::now();
    while in_library(&mut p) != [2, 12] {
        assert!(started.elapsed().as_secs() < 20);
        p.step();
    }
    p.key_press(Key::P);
    p.step();
    assert_eq!(shown(&mut p).0, 2);
    p.key_press(Key::P);
    p.step();
    assert_eq!(shown(&mut p).0, 2);
    p.key_press(Key::N);
    p.step();
    assert_eq!(shown(&mut p).0, 12);

    // Only these two, still at the same image, and all again.
    choose(&mut p, "Key images", "Key images only");
    assert_eq!(shown(&mut p), (2, 400.0, true));
    p.get_by_label("Image 2 of 2");
    // They come back after a new start, too.
    let saved = view(app(&mut p)).unwrap().save();
    let id = view(app(&mut p)).unwrap().id;
    let study = view(app(&mut p)).unwrap().study;
    app(&mut p).close_view(id);
    let id = app(&mut p).open(study, None).unwrap();
    app(&mut p).view_mut(id).unwrap().restore(saved);
    until(&mut p, "restored", |a| view(a).unwrap().settled());
    p.get_by_label("Image 2 of 2");
    choose(&mut p, "Key images", "Key images only");
    assert_eq!(shown(&mut p).0, 12);
    p.key_press(Key::Escape);
    p.run_steps(2);

    // The mark goes back when it cannot be written, and the reason is shown.
    let library = app(&mut p).library().unwrap().clone();
    library.delete_series(&[series]).unwrap();
    assert!(key(app(&mut p)));
    HOLD.set(true);
    p.key_press(Key::K);
    p.step();
    assert!(!key(app(&mut p)));
    HOLD.set(false);
    until(&mut p, "failure", key);
    p.get_by_label_contains("The key image was not saved");
    p.get_by_label("Close message").click();
    p.run_steps(2);
    assert!(p.query_by_label_contains("was not saved").is_none());
}

#[test]
fn keys_presets_and_typed_windows() {
    use egui::accesskit::Role;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    let state = |p: &mut Program| {
        let viewport = &view(app(p)).unwrap().active().unwrap().viewport;
        let window = viewport.windowing().unwrap().window;
        (viewport.state().clone(), [window.center, window.width])
    };
    p.key_press(Key::Num1);
    p.step();
    assert_eq!(state(&mut p).1, [40.0, 350.0]);
    p.key_press(Key::Num4);
    p.step();
    assert_eq!(state(&mut p).1, [-500.0, 1400.0]);
    p.key_press(Key::Num0);
    p.step();
    assert_eq!(state(&mut p).1, [40.0, 400.0]);

    // Typed. While the field has the focus, keys belong to it.
    let window = p.ctx.content_rect();
    p.hover_at(window.center_bottom() - vec2(0.0, 90.0));
    p.run_steps(3);
    let fields: Vec<_> = p.get_all_by_role(Role::SpinButton).collect();
    assert_eq!(fields.len(), 2);
    fields[1].click();
    drop(fields);
    p.run_steps(3);
    p.key_press(Key::I);
    p.key_press(Key::Home);
    p.run_steps(2);
    assert!(!state(&mut p).0.invert);
    p.key_press_modifiers(Modifiers::COMMAND, Key::A);
    p.event(egui::Event::Text("80".into()));
    p.step();
    // Not before it is finished.
    assert_eq!(state(&mut p).1, [40.0, 400.0]);
    p.key_press(Key::Enter);
    p.run_steps(3);
    assert_eq!(state(&mut p).1, [40.0, 80.0]);
    p.key_press(Key::I);
    p.step();
    assert!(state(&mut p).0.invert);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    p.step();
    assert_eq!(state(&mut p).1, [40.0, 400.0]);

    p.key_press(Key::S);
    p.key_press(Key::O);
    p.step();
    let interpolation = state(&mut p).0.interpolation;
    assert_eq!(interpolation, viewer_engine::Interpolation::Nearest);
    let settings = &app(&mut p).settings_mut().viewer;
    assert!(!settings.smooth && !settings.overlays);

    p.key_press(Key::F1);
    p.run_steps(3);
    p.get_by_label("Keys and mouse");
    p.get_by_label("Mark as key image, or not");
    p.get_by_label("4   Lung");
    p.key_press(Key::I);
    p.step();
    assert!(!state(&mut p).0.invert);
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(p.query_by_label("Keys and mouse").is_none());

    // The colours of the menu.
    choose(&mut p, "CLUT", "GEcolor");
    let clut = state(&mut p).0.clut;
    assert_eq!(clut, viewer_engine::Clut::Named("GEcolor".into()));
}

#[test]
fn the_tool_of_a_mouse_button_is_chosen_in_the_toolbar() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0001");
    let center = p.get_by_label("Image 1 of 20").rect().center();
    let state = |p: &mut Program| {
        let viewport = &view(app(p)).unwrap().active().unwrap().viewport;
        (viewport.state().clone(), viewport.view().unwrap().zoom)
    };
    // The right button zooms, as in Horos, and keeps the window.
    let before = state(&mut p);
    drag(&mut p, PointerButton::Secondary, center, vec2(0.0, -60.0));
    let after = state(&mut p);
    assert!(after.1 > before.1 * 1.3 && after.0.window == before.0.window);
    tool(&mut p, "Rotate (Ctrl + Alt + drag)");
    p.step();
    let side = center + vec2(100.0, 0.0);
    drag(&mut p, PointerButton::Primary, side, vec2(0.0, 100.0));
    let turned = state(&mut p).0.rotation;
    assert!(
        (turned - std::f64::consts::FRAC_PI_4).abs() < 0.02,
        "{turned}"
    );
    p.get_by_label(crate::overflow::MORE).click();
    p.run_steps(4);
    for name in ["Right Button", "Scroll through the images"] {
        let last = |p: &Program, work: fn(&egui_kittest::Node)| {
            // The dock has some of the tools, too, but before the menu.
            work(&p.get_all_by_label(name).last().unwrap());
        };
        last(&p, |n| n.scroll_to_me());
        p.run_steps(4);
        last(&p, |n| n.click());
        p.run_steps(3);
    }
    p.key_press(Key::Escape);
    p.run_steps(3);
    drag(&mut p, PointerButton::Secondary, center, vec2(0.0, 100.0));
    assert!(shown(&mut p).0 > 3);
    let mouse = app(&mut p).settings_mut().viewer.mouse;
    use super::mouse::MouseTool;
    assert_eq!(
        (mouse.left, mouse.right),
        (MouseTool::Rotate, MouseTool::Scroll)
    );
}

#[test]
fn database_patients_series_and_annotations() {
    use super::settings::Annotations;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0003");
    let first = view(app(&mut p)).unwrap().study;
    let list =
        |p: &mut Program| -> Vec<_> { (0..3).map(|i| app(p).browser.row(i).unwrap().id).collect() };
    let list = list(&mut p);
    let at = list.iter().position(|s| *s == first).unwrap();
    let (name, other) = if at == 0 {
        ("Next Patient", 1)
    } else {
        ("Previous Patient", at - 1)
    };
    tool(&mut p, name);
    until(&mut p, "patient", move |a| {
        view(a).is_some_and(|v| v.study != first && v.settled())
    });
    assert_eq!(app(&mut p).views().count(), 1);
    assert_eq!(view(app(&mut p)).unwrap().study, list[other]);
    p.get_by_label("Database: the list of studies").click();
    p.run_steps(3);
    assert!(p.query_by_label("Database: the list of studies").is_none());
    let study = list[other];
    app(&mut p).open(first, None);
    p.run_steps(3);
    until(&mut p, "study", |a| view(a).is_some_and(StudyView::settled));
    assert_ne!(study, view(app(&mut p)).unwrap().study);

    let series = |p: &mut Program| view(app(p)).unwrap().tile_series(0);
    let before = series(&mut p);
    open_menu(&mut p, "Series");
    p.get_by_label_contains("Next Series").click();
    until(&mut p, "series", |a| view(a).unwrap().settled());
    assert_ne!(series(&mut p), before);
    p.key_press_modifiers(Modifiers::COMMAND, Key::ArrowLeft);
    p.step();
    until(&mut p, "series", |a| view(a).unwrap().settled());
    assert_eq!(series(&mut p), before);

    let propagates = |p: &mut Program| app(p).settings_mut().viewer.propagates();
    let before = propagates(&mut p);
    p.key_press_modifiers(Modifiers::COMMAND, Key::G);
    p.step();
    assert_eq!(propagates(&mut p), !before);

    for (name, level) in [
        ("Basic", Annotations::Basic),
        ("Graphic", Annotations::Graphic),
        ("None", Annotations::None),
        ("Full", Annotations::Full),
    ] {
        tool(&mut p, name);
        assert_eq!(app(&mut p).settings_mut().viewer.level(), level);
    }
}

#[test]
fn an_import_report_covers_none_of_several_tiles() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    open(&mut p, "EX-0003");
    p.run_steps(3);
    p.get_by_label("Import finished with problems").click();
    p.run_steps(5);
    let report = crate::app::report_rect(&p.ctx).unwrap();
    let tiles: Vec<_> = p.get_all_by_label_contains("Image 1 of").collect();
    assert_eq!(tiles.len(), 2);
    for tile in tiles {
        assert!(!tile.rect().intersects(report), "{} {report}", tile.rect());
    }
}

/// In every layout down to the smallest tiles.
#[test]
fn no_text_lies_on_another() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    let id = view(app(&mut p)).unwrap().id;
    for [width, height] in [[1920.0, 1000.0], [1000.0, 640.0], [690.0, 440.0]] {
        p.set_size(vec2(width, height));
        for (rows, columns) in [(1, 1), (1, 2), (2, 2), (2, 3), (3, 4)] {
            app(&mut p).with_view(id, |view, services| {
                view.set_layout(rows, columns, services)
            });
            until(&mut p, "images", |a| {
                view(a).is_some_and(StudyView::settled)
            });
            p.run_steps(3);
            let view = view(app(&mut p)).unwrap();
            let contents = view.tiles.iter().filter_map(|t| t.content());
            for cell in contents.flat_map(|c| c.cells()) {
                for (i, (a, at)) in cell.written.iter().enumerate() {
                    for (b, other) in &cell.written[i + 1..] {
                        let both = at.intersect(*other);
                        let apart = both.width() < 2.0 || both.height() < 3.0;
                        let where_ = format!("{rows}x{columns} in {width}");
                        assert!(apart, "{where_}: {a} {at:?} and {b} {other:?}");
                    }
                }
            }
        }
    }
}

/// The texts of the level "Full" too: the sides and the ruler stay above the row with the
/// presets.
#[test]
fn full_texts_lie_beside_the_controls() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).with_view(id, |view, services| view.set_layout(1, 1, services));
    app(&mut p)
        .settings_mut()
        .viewer
        .set_level(crate::viewer::settings::Annotations::Full);
    for [width, height] in [[1920.0, 1000.0], [1000.0, 700.0], [1000.0, 560.0]] {
        p.set_size(vec2(width, height));
        until(&mut p, "images", |a| {
            view(a).is_some_and(StudyView::settled)
        });
        p.run_steps(4);
        // Over the active tool, so that its row opens.
        p.hover_at(pos2(width / 2.0, height - 45.0));
        p.run_steps(6);
        let controls = super::controls::taken(&p.ctx);
        let lowest = |r: &&egui::Rect| r.width() > 200.0 && r.top() > height / 2.0;
        let pills = controls.iter().filter(lowest).count();
        assert!(pills >= 2, "{width}: the row is not open: {controls:?}");
        let content = view(app(&mut p)).unwrap().active().unwrap();
        let written = content.cells()[0].written.clone();
        let sides = ["A", "P", "R", "L"].map(|s| written.iter().any(|w| w.0 == s));
        assert_eq!(sides, [true; 4], "{written:?}");
        for (text, at) in &written {
            for control in &controls {
                let both = at.intersect(*control);
                let apart = both.width() < 1.0 || both.height() < 1.0;
                assert!(apart, "{width}x{height}: {text} {at} below {control}");
            }
        }
    }
}

/// Where the keys lead to a series far below, its thumbnail comes into sight. After that the
/// list stays where the user scrolls it to.
#[test]
fn the_shown_series_is_in_sight_among_the_thumbnails() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    p.set_size(vec2(1000.0, 380.0));
    open(&mut p, "EX-0101");
    let study = view(app(&mut p)).unwrap();
    let (id, all) = (study.id, study.series_rows().to_vec());
    let last = all.iter().rfind(|s| s.frame_count > 0).unwrap();
    let place = |p: &mut Program| {
        p.run_steps(4);
        let study = view(app(p)).unwrap();
        study.seen_thumbnail
    };
    for wanted in [last, &all[0]] {
        app(&mut p).with_view(id, |v, services| v.show_series(0, wanted.id, services));
        let (list, thumbnail) = place(&mut p).unwrap();
        assert!(list.contains_rect(thumbnail), "{thumbnail} not in {list}");
        assert!(
            all.len() as f32 * 60.0 > list.height(),
            "{} in {list}",
            all.len()
        );
    }
}

/// One image of a breast, with the spacing at the detector.
fn mammogram(folder: &std::path::Path) -> std::io::Result<usize> {
    use make_test_data::dicom::{Canvas, Dicom, EXPLICIT, Files};
    let mut files = Files::new(folder);
    for i in 1..=2 {
        let class = "1.2.840.10008.5.1.4.1.1.1.2";
        let image = Dicom::new(191, 1, i, class, "MG", "Breast")
            .patient("Example^Breast", "EX-0191", "19700101", "F")
            .study("20260403", "Breast")
            .set(0x0018, 0x1164, "DS", "0.5\\0.5")
            .set(0x0018, 0x5101, "CS", if i == 1 { "CC" } else { "MLO" })
            .set(0x0020, 0x0062, "CS", "L")
            .set(0x0028, 0x0030, "DS", "0.5\\0.5")
            .signed(&Canvas::new(64, 96, 3000.0), 0.0, 1.0);
        files.write(&format!("{i}.dcm"), image.bytes(EXPLICIT))?;
    }
    Ok(files.count)
}

/// Which breast and which view is told on every image, however small, and that lengths are
/// those at the detector.
#[test]
fn a_mammogram_tells_its_side_and_view() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, mammogram);
    app(&mut p).report = None;
    open(&mut p, "EX-0191");
    let id = view(app(&mut p)).unwrap().id;
    for simple in [true, false] {
        app(&mut p).settings_mut().viewer.simple = simple;
        for (rows, columns) in [(1, 1), (1, 2), (4, 4)] {
            app(&mut p).set_layout(id, rows, columns);
            p.run_steps(3);
            until(&mut p, "images", |a| view(a).unwrap().settled());
            p.run_steps(2);
            let content = view(app(&mut p)).unwrap().tiles()[0].content().unwrap();
            let written = &content.cells()[0].written;
            let has = |text: &str| written.iter().any(|w| w.0.contains(text));
            assert!(has("Left CC"), "{simple} {rows}x{columns}: {written:?}");
            if rows == 1 {
                assert!(has("at the detector"), "{simple}: {written:?}");
            }
        }
    }
}

/// The thumbnails take room from the first tile only, and the dates are of one size.
#[test]
fn dates_have_the_same_size_in_all_tiles() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, opposite);
    app(&mut p).report = None;
    open(&mut p, "EX-0190");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 2);
    for width in (1000..1500).step_by(50) {
        p.set_size(vec2(width as f32, 760.0));
        p.run_steps(3);
        until(&mut p, "images", |a| view(a).unwrap().settled());
        let tiles = view(app(&mut p)).unwrap().tiles();
        let heights = tiles.iter().map(|t| {
            let written = &t.content().unwrap().cells()[0].written;
            let date = written.iter().find(|w| w.0.contains("April 2026"));
            date.unwrap_or_else(|| panic!("{written:?}")).1.height()
        });
        let heights: Vec<f32> = heights.collect();
        assert_eq!(heights[0], heights[1], "{width} points");
    }
}

/// The tiles of one study differ by their series, so its name is larger than the date there.
#[test]
fn the_series_is_large_beside_others_of_its_study() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, opposite);
    app(&mut p).report = None;
    open(&mut p, "EX-0190");
    let id = view(app(&mut p)).unwrap().id;
    p.set_size(vec2(1600.0, 900.0));
    for (columns, larger) in [(1, false), (2, true)] {
        app(&mut p).set_layout(id, 1, columns);
        p.run_steps(4);
        until(&mut p, "images", |a| view(a).unwrap().settled());
        p.run_steps(2);
        let content = content(&mut p);
        let series = crate::browser::series_title(&content.row);
        let written = &content.cells()[0].written;
        let height = |words: &str| {
            let found = written.iter().find(|w| w.0.contains(words));
            found
                .unwrap_or_else(|| panic!("{words}: {written:?}"))
                .1
                .height()
        };
        let (series, day) = (height(&series), height("April 2026"));
        assert_eq!(series > day * 1.2, larger, "{series} {day}");
        assert_eq!(day > series * 1.2, !larger, "{series} {day}");
    }
}

/// The bar leaves it out only where the image that is used says it.
#[test]
fn the_name_is_on_the_image_or_in_the_bar() {
    use super::settings::Annotations;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0101");
    let row = view(app(&mut p)).unwrap().row.clone().unwrap();
    let name = viewer_engine::person_name(&row.patient_name);
    assert!(!name.is_empty());
    let bar = |p: &mut Program| {
        p.run_steps(4);
        let screen = p.ctx.content_rect();
        let id = view(app(p)).unwrap().id;
        let place = egui::Id::unique(("floats", id, "patient"));
        let place = p.ctx.memory(|m| m.area_rect(place)).unwrap();
        let shapes = p.output().shapes.iter();
        let texts = shapes.filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if place.contains(t.pos) => Some(t.galley.text().to_owned()),
            _ => None,
        });
        let texts: Vec<_> = texts.collect();
        assert!(!texts.is_empty(), "{place} {screen}");
        texts.join(" ").contains(&name)
    };
    for (level, expected) in [
        (Annotations::None, (true, false)),
        (Annotations::Graphic, (true, false)),
        // Without the name everywhere, by choice.
        (Annotations::Basic, (false, false)),
        (Annotations::Simple, (false, true)),
        (Annotations::Full, (false, true)),
    ] {
        app(&mut p).settings_mut().viewer.set_level(level);
        let bar = bar(&mut p);
        let written = view(app(&mut p)).unwrap().active().unwrap().cells()[0]
            .written
            .iter()
            .any(|w| w.0.contains(&name));
        assert_eq!((bar, written), expected, "{level:?}");
    }
}

/// On the smallest tiles as well, and with every text shown.
#[test]
fn the_whole_name_is_readable_everywhere() {
    use super::settings::Annotations;
    let name = "Featherstonehaugh-Cholmondeley, Maximiliana Bartholomea";
    let folder = tempfile::tempdir().unwrap();
    let data = make_test_data::body::STUDIES;
    let mut p = with_data(folder.path(), data, make_test_data::body::make);
    app(&mut p).report = None;
    open(&mut p, "EX-20285");
    let id = view(app(&mut p)).unwrap().id;
    for level in [Annotations::Simple, Annotations::Full] {
        app(&mut p).settings_mut().viewer.set_level(level);
        for wide in [1000.0, 1600.0, 2752.0] {
            for (rows, columns) in [(1, 1), (1, 2), (2, 3), (3, 4)] {
                p.set_size(vec2(wide, wide * 0.6));
                app(&mut p).with_view(id, |view, cx| view.set_layout(rows, columns, cx));
                p.run_steps(3);
                until(&mut p, "images", |a| view(a).is_some_and(|v| v.settled()));
                p.run_steps(4);
                let study = view(app(&mut p)).unwrap();
                let shown = study.tiles.iter().filter_map(|t| t.content());
                let cells = shown.flat_map(|c| c.cells().iter());
                let mut seen = 0;
                for cell in cells.filter(|c| c.on_screen().is_some()) {
                    let all: Vec<&str> = cell.written.iter().map(|w| w.0.as_str()).collect();
                    let all = all.join(" ").replace("- ", "-");
                    let what = format!("{level:?} {wide} {rows}x{columns}");
                    for part in name.split(' ') {
                        assert!(all.contains(part), "{what}: {part} in {all}");
                    }
                    seen += 1;
                }
                assert!(seen > 0);
            }
        }
    }
}

/// A thread asks for new frames all the time, as the loader does. The context must never be asked
/// while it is locked, or both wait for each other.
#[test]
fn threads_that_ask_for_frames_do_not_stop_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p =
        crate::testing::with_data(folder.path(), 1, crate::testing::make_test_data::roi::make);
    crate::testing::open(&mut p, "Regions");
    let ctx = p.ctx.clone();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|threads| {
        for _ in 0..2 {
            threads.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    ctx.request_repaint();
                }
            });
        }
        // Also when this fails, the threads must end.
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for _ in 0..300 {
                p.step();
            }
        }));
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(run.is_ok(), "the window waits for ever");
    });
}

/// Any image with one drag at the right edge, where neither the wheel nor the ROIs lose anything.
#[test]
fn the_place_in_the_series_is_a_slider_near_the_edge() {
    use super::tile::PLACE;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0001");
    p.run_steps(3);
    let edge = p.get_by_label(PLACE).rect();
    let at = |part: f32| pos2(edge.center().x, edge.top() + part * edge.height());
    let press = |p: &mut Program, pos, pressed| {
        p.event(egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        p.step();
    };
    let window = shown(&mut p).1;
    p.hover_at(at(0.01));
    p.step();
    press(&mut p, at(0.01), true);
    assert_eq!(shown(&mut p).0, 1);
    for (part, number) in [(0.5, 11), (0.999, 20), (0.5, 11)] {
        // Also when the pointer does not keep to the edge.
        p.hover_at(at(part) - vec2(40.0, 0.0));
        p.step();
        assert!(shown(&mut p).0.abs_diff(number) <= 1, "{part}");
    }
    press(&mut p, at(0.5) - vec2(40.0, 0.0), false);
    let there = shown(&mut p).0;
    // Beside the mark it goes there at once.
    p.hover_at(at(0.99));
    p.step();
    press(&mut p, at(0.99), true);
    press(&mut p, at(0.99), false);
    assert_eq!(shown(&mut p), (20, window, true));
    assert_ne!(there, 20);
    wheel(&mut p, 1.0, Modifiers::NONE);
    assert_eq!(shown(&mut p).0, 19);

    // A tool that draws has the image up to its edge.
    p.key_press(Key::L);
    p.run_steps(2);
    assert!(p.query_by_label(PLACE).is_none());
}

fn content(p: &mut Program) -> &mut super::Content {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap().active_mut().unwrap()
}

/// The window by its name and the table of colours stand at WL/WW, and a click there has others.
#[test]
fn a_window_and_colours_with_names_are_told_and_chosen_on_the_image() {
    use viewer_engine::{Clut, Command, WindowChoice, WindowPreset, color_table_names};
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0001");
    p.run_steps(3);
    let texts = |p: &mut Program| -> Vec<(String, egui::Rect)> {
        p.run_steps(3);
        let cells = view(app(p)).unwrap().active().unwrap().cells();
        cells[0].written.clone()
    };
    let named = |all: &[(String, egui::Rect)]| {
        let is = |t: &&(String, egui::Rect)| t.0.contains(", WL: ") || t.0.starts_with("CLUT: ");
        all.iter().filter(is).cloned().collect::<Vec<_>>()
    };
    assert!(named(&texts(&mut p)).is_empty());

    let bone = &WindowPreset::for_modality("CT")[1];
    let table = color_table_names().next().unwrap();
    content(&mut p).apply(Command::SetWindowValues(bone.window()));
    content(&mut p).apply(Command::SetClut(Clut::Named(table.into())));
    for simple in [true, false] {
        if !simple {
            p.key_press(Key::Escape);
            app(&mut p)
                .settings_mut()
                .viewer
                .set_level(super::settings::Annotations::Full);
        }
        let all = named(&texts(&mut p));
        let words: Vec<&str> = all.iter().map(|w| w.0.as_str()).collect();
        assert_eq!(words.len(), 2, "{words:?}");
        assert!(words.contains(&"Bone, WL: 300 WW: 1500"), "{words:?}");
        assert!(words.contains(&&*format!("CLUT: {table}")), "{words:?}");

        let window = all.iter().find(|w| w.0.starts_with("Bone")).unwrap().1;
        p.hover_at(window.center());
        p.step();
        for pressed in [true, false] {
            p.event(egui::Event::PointerButton {
                pos: window.center(),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            p.step();
        }
        p.run_steps(3);
        p.get_by_label_contains("Full Dynamic").click();
        p.run_steps(3);
        let state = content(&mut p).viewport.state().window;
        assert_eq!(state, WindowChoice::AutoRange);
        content(&mut p).apply(Command::SetWindowValues(bone.window()));
        p.run_steps(2);
    }
}

/// The texts of one image stay beside the dock. A long line would send all of them up over it.
#[test]
fn the_lower_corner_stays_beside_the_dock() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0100");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 1);
    for width in [900.0, 1000.0, 1100.0, 1250.0, 1600.0] {
        p.set_size(vec2(width, 800.0));
        p.run_steps(4);
        let taken = super::controls::taken(&p.ctx).into_iter();
        // Not the note below it.
        let dock = taken
            .filter(|r| r.width() > 250.0)
            .max_by(|a, b| a.bottom().total_cmp(&b.bottom()));
        let dock = dock.unwrap();
        let written = &content(&mut p).cells()[0].written;
        for part in ["WL:", "mm thick", " of 12"] {
            let there = written.iter().find(|w| w.0.contains(part)).map(|w| w.1);
            // Only the line about the slice is left out where there is no room at all.
            assert!(
                there.is_some() || part == "mm thick",
                "{width}: {part} {written:?}"
            );
            let high = there.is_some_and(|r| r.bottom() < dock.top());
            assert!(!high, "{width}: {part} {there:?} over {dock}");
        }
    }
}

/// It has the height of the window but for the dock, and nothing that floats lies on it.
#[test]
fn one_image_is_as_high_as_the_controls_allow() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, mammogram);
    app(&mut p).report = None;
    open(&mut p, "EX-0191");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 1);
    until(&mut p, "image", |a| view(a).is_some_and(StudyView::settled));
    for (width, height, least) in [
        (1000.0, 800.0, 0.8),
        (1600.0, 1000.0, 0.86),
        (2752.0, 1500.0, 0.86),
    ] {
        p.set_size(vec2(width, height));
        p.run_steps(6);
        let own = view(app(&mut p)).unwrap().own;
        let v = &content(&mut p).viewport;
        let size = v.image().unwrap().size.map(|n| f64::from(n) - 0.5);
        let at = |c| {
            let [x, y] = v.pixel_to_screen(c).unwrap().map(|v| v as f32);
            own.min + vec2(x, y)
        };
        let image = egui::Rect::from_two_pos(at([-0.5, -0.5]), at(size));
        // Without the status line, which is there only for the probe of the tests.
        let share = image.height() / own.height();
        assert!(
            share >= least || image.width() > width * 0.5,
            "{width}: {share} {image}"
        );
        let mut taken = super::controls::taken(&p.ctx).into_iter();
        let over = taken.find(|r| r.intersect(image.shrink(1.0)).is_positive());
        assert!(over.is_none(), "{width}: {image} under {over:?}");
    }
}
