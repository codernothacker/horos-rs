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
