//! Open studies, with clicks, keys and drags.

use super::{State, Tile};
use crate::app::App;
use crate::testing::*;
use eframe::egui::{Key, Modifiers, PointerButton, vec2};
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
fn scrolling_moves_the_active_tile_only() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, make_test_data::viewer::make);
    app(&mut p).report = None;
    open(&mut p, "EX-0100");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 2);
    until(&mut p, "two series", |a| view(a).unwrap().settled());
    p.key_press(Key::ArrowDown);
    until(&mut p, "image", |a| view(a).unwrap().settled());
    let tiles = view(app(&mut p)).unwrap().record();
    let shown: Vec<_> = tiles.iter().map(|t| t.shown).collect();
    assert_eq!(shown, [Some(2), Some(1)]);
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
