//! Open studies, with clicks, keys and drags.

use super::{State, Tile};
use crate::app::App;
use crate::testing::*;
use eframe::egui::{self, Key, Modifiers, PointerButton, vec2};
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
    drag(&mut p, PointerButton::Secondary, center, vec2(50.0, 30.0));
    let (moved, same) = under(&mut p);
    assert_eq!(same, larger);
    assert!(moved[0] < after[0] && moved[1] < after[1]);

    p.get_by_label("Invert (I)").click();
    p.step();
    let state = |p: &mut Program| {
        let v = &view(app(p)).unwrap().active().unwrap().viewport;
        v.state().clone()
    };
    assert!(state(&mut p).invert);
    p.get_by_label("Reset (R)").click();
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
    p.get_by_label("Layout 2 x 2").click();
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
    until(&mut p, "two series", |a| view(a).unwrap().settled());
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
            PointerButton::Secondary,
            first.center(),
            vec2(30.0, 9.0),
        );
        let (a, b) = (state(&mut p, 0), state(&mut p, 1));
        assert_eq!(b.windowing() != before.windowing(), linked);
        assert_eq!(b.view() != before.view(), linked);
        if linked {
            assert_eq!(a.windowing(), b.windowing());
            let (a, b) = (a.view().unwrap(), b.view().unwrap());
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
    let settings = &mut app(&mut p).settings_mut().viewer;
    (settings.sync_position, settings.reference_ends) = (false, true);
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
    // Where x = 1, y = 1 is: beside the middle of the image, by half a pixel each.
    p.hover_at(axial.center());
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
    for hide_identity in [false, true] {
        for side in [150.0, 250.0, 400.0] {
            let area = Rect::from_min_size(pos2(10.0, 10.0), vec2(side, side));
            let mut viewport = Viewport::new(2048, [f64::from(side); 2]);
            viewport.set_image(ImageInfo::of(&loaded));
            let header = Arc::clone(&header);
            let mut p = egui_kittest::Harness::new_ui_state(
                move |ui, written: &mut Vec<(String, Rect)>| {
                    crate::theme::apply(ui.ctx());
                    let text = ImageText {
                        header: &header,
                        viewport: &viewport,
                        settings: &Settings {
                            hide_identity,
                            ..Settings::default()
                        },
                        repeated: false,
                        probe: Some("(3, 4)  1234.5 HU".into()),
                        more: Vec::new(),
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
                for (other, b) in &written[i + 1..] {
                    let both = a.intersect(*b);
                    let apart = both.width() < 0.01 || both.height() < 0.01;
                    assert!(apart, "{side}: {text} and {other}");
                }
            }
            let has = |start: &str| written.iter().any(|w| w.0.starts_with(start));
            assert!(has("Im: 1/2048") && has("WL: "), "{side}: {written:?}");
            assert_eq!(has("Example-Wolfes"), !hide_identity, "{side}: {written:?}");
            // Four letters and the lines above are never left out.
            assert!(written.len() >= 6, "{side}: {written:?}");
        }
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
    // Tooltips and hover effects end first.
    p.run_steps(10);
    for _ in 0..5 {
        p.step();
        assert!(rest(&p).as_secs() > 3600, "{:?}", rest(&p));
        assert_eq!(state(&mut p).1, stopped);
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
