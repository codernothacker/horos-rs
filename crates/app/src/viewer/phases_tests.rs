//! Phases in the viewer. The images carry slice and phase, and are 60 ms apart.

use super::{Content, StudyView, ViewId};
use crate::testing::make_test_data::phases::{self as data, NAMED, PHASES, SLICES};
use crate::testing::*;
use eframe::egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;
use std::time::Duration;
use viewer_engine::{Command, WindowChoice, Zoom};
use viewer_library::SeriesId;

fn start_with(folder: &std::path::Path) -> (Program, ViewId) {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, "EX-3700");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 1);
    (p, id)
}

fn series(p: &mut Program, name: &str) -> SeriesId {
    let rows = view(app(p)).unwrap().series_rows();
    let row = rows.iter().find(|r| r.description == name);
    row.unwrap_or_else(|| panic!("no {name}")).id
}

fn show(p: &mut Program, tile: usize, id: SeriesId) {
    let v = view(app(p)).unwrap().id;
    app(p).with_view(v, |v, s| v.show_series(tile, id, s));
    until(p, "phases looked for", |a| {
        let v = view(a).unwrap();
        let known = |c: &Content| c.is_looked_through() || c.one_row;
        v.settled() && v.tiles()[tile].content().is_some_and(known)
    });
}

fn settle(p: &mut Program) {
    until(p, "image", |a| view(a).is_some_and(StudyView::settled));
}

/// Slice and phase of the image that a tile really shows, from the header, both from 0.
fn on_screen(p: &mut Program, tile: usize) -> [usize; 2] {
    settle(p);
    let content = view(app(p)).unwrap().tiles()[tile].content().unwrap();
    let header = &content.shown().expect("an image").1.header;
    let slice = header.geometry.unwrap().origin[2] / 8.0 - 1.0;
    let a = &header.acquisition;
    let phase = match (a.temporal_position_identifier, a.trigger_time_ms) {
        (Some(n), _) => n as f64 - 1.0,
        (_, Some(t)) if header.file.modality.as_deref() == Some("CT") => t / 100.0 - 1.0,
        (_, Some(t)) => t / 60.0,
        _ => panic!("no phase"),
    };
    [slice.round() as usize, phase.round() as usize]
}

fn step(p: &mut Program, forward: bool) {
    let v = view(app(p)).unwrap().id;
    app(p).with_view(v, |v, s| v.step_phase(forward, s.loader));
}

#[test]
fn a_tile_shows_one_phase_and_keeps_the_slice() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    let cine = series(&mut p, "Cine");
    show(&mut p, 0, cine);
    {
        let c = view(app(&mut p)).unwrap().active().unwrap();
        assert_eq!(c.viewport.frame_count(), SLICES as usize);
        assert_eq!(
            (c.phase(), c.phase_count()),
            (Some(0), Some(PHASES as usize))
        );
        assert_eq!(c.phase_label().unwrap(), "Phase 1 of 12: 0 ms");
    }
    // The wheel goes through the slices.
    let v = app(&mut p).view_mut(id).unwrap();
    v.apply(Command::Scroll(2));
    v.apply(Command::SetZoom(Zoom::Scale(3.0)));
    v.apply(Command::DragWindow { dx: 30.0, dy: 5.0 });
    let before = v.active().unwrap().viewport.state().clone();
    assert_eq!(on_screen(&mut p, 0), [2, 0]);
    p.key_press_modifiers(Modifiers::COMMAND, Key::ArrowDown);
    p.step();
    assert_eq!(on_screen(&mut p, 0), [2, 1]);
    p.key_press_modifiers(Modifiers::COMMAND, Key::ArrowUp);
    p.step();
    // Before the first one is the last one.
    step(&mut p, false);
    assert_eq!(on_screen(&mut p, 0), [2, 11]);
    // Above the dock. It goes away after some seconds, and comes back with the mouse.
    let label = "Phase 12 of 12: 660 ms";
    let below = p.ctx.content_rect().center_bottom() - vec2(0.0, 60.0);
    p.hover_at(below);
    p.run_steps(8);
    assert!(p.query_all_by_label_contains(label).next().is_some());
    let content = view(app(&mut p)).unwrap().active().unwrap();
    assert_eq!(*content.viewport.state(), before);
    assert_eq!(content.viewport.state().window, before.window);
    step(&mut p, true);
    assert_eq!(on_screen(&mut p, 0), [2, 0]);

    // One row with the same image in it, and back to its phase.
    step(&mut p, true);
    app(&mut p).with_view(id, |v, s| v.toggle_one_row(s));
    assert_eq!(on_screen(&mut p, 0), [2, 1]);
    let c = view(app(&mut p)).unwrap().active().unwrap();
    let place = (c.viewport.state().frame, c.viewport.frame_count());
    assert_eq!(place, (25, (SLICES * PHASES) as usize));
    app(&mut p).with_view(id, |v, _| v.apply(Command::Scroll(3)));
    app(&mut p).with_view(id, |v, s| v.toggle_one_row(s));
    until(&mut p, "phases", |a| {
        view(a).unwrap().active().unwrap().phase() == Some(4)
    });
    assert_eq!(on_screen(&mut p, 0), [2, 4]);
}

#[test]
fn other_things_are_no_phases_and_say_why() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    let diffusion = series(&mut p, "Diffusion");
    show(&mut p, 0, diffusion);
    let c = view(app(&mut p)).unwrap().active().unwrap();
    assert_eq!((c.phase(), c.viewport.frame_count()), (None, 12));
    let why = c.phases.refused.clone().unwrap();
    assert!(why.contains("Diffusion b-value"), "{why}");
    let before = c.viewport.state().clone();
    // Nothing happens.
    step(&mut p, true);
    app(&mut p).with_view(id, |v, s| v.toggle_all_phases(s));
    let v = view(app(&mut p)).unwrap();
    assert_eq!(*v.active().unwrap().viewport.state(), before);
    assert_eq!(v.tiles().len(), 1);
}

#[test]
fn phases_that_the_library_has_apart_are_one_series() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    let rows = view(app(&mut p)).unwrap().series_rows().to_vec();
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|r| r.split_label.starts_with("Phase "))
        .collect();
    assert_eq!(rows.len(), NAMED as usize);
    show(&mut p, 0, rows[1].id);
    app(&mut p).with_view(id, |v, _| v.apply(Command::GoTo(4)));
    assert_eq!(on_screen(&mut p, 0), [4, 1]);
    step(&mut p, true);
    assert_eq!(on_screen(&mut p, 0), [4, 2]);
    // What others ask the view about is the series of this phase.
    let v = view(app(&mut p)).unwrap();
    assert_eq!(v.tile_series(0), Some(rows[2].id));
    let shown = v.save().pictures().remove(0).unwrap();
    assert_eq!(
        (shown.series, shown.viewport.state().frame),
        (rows[2].id, 4)
    );
    assert_eq!(v.active().unwrap().phase_count(), Some(NAMED as usize));
    // Alone again.
    app(&mut p).with_view(id, |v, s| v.toggle_one_row(s));
    assert_eq!(on_screen(&mut p, 0), [4, 2]);
    let c = view(app(&mut p)).unwrap().active().unwrap();
    assert_eq!((c.phase(), c.viewport.frame_count()), (None, 6));
    assert_eq!(c.row.id, rows[2].id);
}

#[test]
fn linked_tiles_keep_the_phase_while_scrolling_and_change_it_together() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    app(&mut p).set_layout(id, 1, 3);
    settle(&mut p);
    app(&mut p).settings_mut().viewer.sync_position = true;
    let (cine, perfusion) = (series(&mut p, "Cine"), series(&mut p, "Perfusion"));
    show(&mut p, 0, cine);
    show(&mut p, 1, perfusion);
    show(&mut p, 2, cine);
    // The third one is there to compare another phase of the same series.
    app(&mut p).with_view(id, |v, _| v.activate(2));
    app(&mut p).settings_mut().viewer.sync_position = false;
    (0..5).for_each(|_| step(&mut p, true));
    settle(&mut p);
    app(&mut p).settings_mut().viewer.sync_position = true;
    app(&mut p).with_view(id, |v, _| v.activate(0));
    step(&mut p, true);
    p.run_steps(2);
    let all = |p: &mut Program| [0, 1, 2].map(|i| on_screen(p, i));
    assert_eq!(all(&mut p), [[0, 1], [0, 1], [0, 5]]);
    app(&mut p).with_view(id, |v, _| v.apply(Command::Scroll(3)));
    p.run_steps(2);
    assert_eq!(all(&mut p), [[3, 1], [3, 1], [3, 5]]);
}

#[test]
fn all_phases_side_by_side_and_back() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    app(&mut p).set_layout(id, 1, 2);
    settle(&mut p);
    let (cine, perfusion) = (series(&mut p, "Cine"), series(&mut p, "Perfusion"));
    show(&mut p, 1, perfusion);
    show(&mut p, 0, cine);
    app(&mut p).with_view(id, |v, s| {
        v.activate(0);
        v.apply(Command::GoTo(2));
        v.show_phase(3, s.loader);
    });
    assert_eq!(on_screen(&mut p, 0), [2, 3]);
    app(&mut p).with_view(id, |v, s| v.toggle_all_phases(s));
    settle(&mut p);
    let count = PHASES as usize;
    let v = view(app(&mut p)).unwrap();
    assert_eq!((v.tiles().len(), v.active_tile()), (count, 3));
    let window = v.active().unwrap().viewport.windowing();
    for tile in v.tiles() {
        assert_eq!(tile.content().unwrap().viewport.windowing(), window);
    }
    for i in 0..count {
        assert_eq!(on_screen(&mut p, i), [2, i]);
    }
    // Without any link in the settings they are one picture.
    app(&mut p).settings_mut().viewer.sync_position = false;
    app(&mut p).with_view(id, |v, _| {
        v.apply(Command::Scroll(2));
        v.apply(Command::DragWindow { dx: 40.0, dy: 0.0 });
    });
    p.run_steps(2);
    settle(&mut p);
    let window = |p: &mut Program, i: usize| {
        let content = view(app(p)).unwrap().tiles()[i].content().unwrap();
        content.viewport.windowing().unwrap()
    };
    for i in 0..count {
        assert_eq!(on_screen(&mut p, i), [4, i]);
        assert_eq!(window(&mut p, i), window(&mut p, 3));
    }
    // Another phase is another tile.
    step(&mut p, true);
    assert_eq!(view(app(&mut p)).unwrap().active_tile(), 4);

    // The same after a new start of the program.
    let saved = view(app(&mut p)).unwrap().save();
    let text = serde_json::to_string(&saved).unwrap();
    app(&mut p).close_view(id);
    let again = app(&mut p).open(saved.study().unwrap(), None).unwrap();
    let read = serde_json::from_str(&text).unwrap();
    app(&mut p).view_mut(again).unwrap().restore(read);
    until(&mut p, "phases again", |a| {
        let v = view(a).unwrap();
        let known = |t: &super::Tile| t.content().is_some_and(|c| c.phase().is_some());
        v.settled() && v.tiles().iter().all(known)
    });
    for i in 0..count {
        assert_eq!(on_screen(&mut p, i), [4, i]);
    }
    app(&mut p).with_view(again, |v, s| v.toggle_all_phases(s));
    settle(&mut p);
    assert_eq!(view(app(&mut p)).unwrap().tiles().len(), 1);
    assert_eq!(on_screen(&mut p, 0), [4, 4]);
}

#[test]
fn the_view_from_before_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    app(&mut p).set_layout(id, 1, 2);
    settle(&mut p);
    let (cine, perfusion) = (series(&mut p, "Cine"), series(&mut p, "Perfusion"));
    show(&mut p, 0, perfusion);
    show(&mut p, 1, cine);
    app(&mut p).with_view(id, |v, s| {
        v.activate(1);
        v.toggle_all_phases(s);
        v.show_phase(7, s.loader);
        v.apply(Command::GoTo(1));
        v.toggle_all_phases(s);
    });
    until(&mut p, "phases again", |a| {
        let v = view(a).unwrap();
        v.settled() && v.active().is_some_and(|c| c.phase() == Some(7))
    });
    assert_eq!(on_screen(&mut p, 1), [1, 7]);
    let v = view(app(&mut p)).unwrap();
    let shown = [0, 1].map(|i| v.tile_series(i));
    assert_eq!((shown, v.active_tile()), ([Some(perfusion), Some(cine)], 1));
    assert!(!v.active().unwrap().held);
}

#[test]
fn phases_play_while_the_slice_changes() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    let cine = series(&mut p, "Cine");
    show(&mut p, 0, cine);
    p.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    p.step();
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..4000 {
        if i == 40 {
            app(&mut p).with_view(id, |v, _| v.apply(Command::Scroll(1)));
        }
        p.step();
        std::thread::sleep(Duration::from_millis(3));
        let c = view(app(&mut p)).unwrap().active().unwrap();
        assert!(c.plays_phases() && !c.playing());
        seen.insert(c.phase().unwrap());
        assert_eq!(c.viewport.state().frame, usize::from(i >= 40));
        if i > 40 && seen.len() == PHASES as usize {
            break;
        }
    }
    assert_eq!(seen.len(), PHASES as usize, "{seen:?}");
    p.key_press(Key::Space);
    p.step();
    let c = view(app(&mut p)).unwrap().active().unwrap();
    assert!(!c.plays_phases() && !c.playing());
    let phase = c.phase().unwrap();
    assert_eq!(on_screen(&mut p, 0), [1, phase]);
}

#[test]
fn only_the_phase_on_the_screen_is_printed_as_shown() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    let cine = series(&mut p, "Cine");
    show(&mut p, 0, cine);
    app(&mut p).with_view(id, |v, s| {
        v.apply(Command::GoTo(3));
        v.show_phase(5, s.loader);
        v.apply(Command::SetWindow(WindowChoice::AutoRange));
        v.set_images(1, 2);
    });
    settle(&mut p);
    let saved = view(app(&mut p)).unwrap().save();
    let picture = saved.pictures().remove(0).unwrap();
    assert_eq!(picture.part.as_ref().unwrap().len(), SLICES as usize);
    assert_eq!(picture.viewport.state().frame, 3);
    let library = app(&mut p).library().unwrap().clone();
    use crate::print::collect::{Order, What, collect};
    for (what, wanted) in [
        (What::Shown, vec![picture.first, picture.first + 1]),
        (What::Image, vec![3]),
    ] {
        let order = Order {
            study: saved.study().unwrap(),
            shown: Some(saved.clone()),
            what,
            every: 1,
            same_part: true,
            shutter: true,
            smooth: true,
            made: None,
        };
        let (source, cancel) = (crate::films::source(), Default::default());
        let printed = collect(&library, &source, &order, None, &cancel, &mut |_, _| {});
        let printed = printed.unwrap().pictures;
        let printed: Vec<_> = printed.iter().map(|p| p.source.clone()).collect();
        let c = view(app(&mut p)).unwrap().active().unwrap();
        let wanted = wanted.into_iter();
        let wanted: Vec<_> = wanted
            .map(|i| c.key_images.entry(i).unwrap().source.clone())
            .collect();
        assert_eq!(printed, wanted);
    }
}

#[test]
fn key_images_of_all_phases_and_back_to_the_phase_of_one() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path());
    let cine = series(&mut p, "Cine");
    show(&mut p, 0, cine);
    for (slice, phase) in [(1, 2), (4, 9)] {
        app(&mut p).with_view(id, |v, s| {
            v.show_phase(phase, s.loader);
            v.apply(Command::GoTo(slice));
            v.toggle_key(s);
        });
    }
    app(&mut p).with_view(id, |v, s| v.show_only_keys(true, s));
    settle(&mut p);
    let c = view(app(&mut p)).unwrap().active().unwrap();
    assert_eq!((c.viewport.frame_count(), c.phase()), (2, None));
    app(&mut p).with_view(id, |v, _| v.apply(Command::GoTo(0)));
    assert_eq!(on_screen(&mut p, 0), [1, 2]);
    app(&mut p).with_view(id, |v, s| v.show_only_keys(false, s));
    assert_eq!(on_screen(&mut p, 0), [1, 2]);
    let c = view(app(&mut p)).unwrap().active().unwrap();
    assert_eq!((c.viewport.frame_count(), c.phase()), (6, Some(2)));
}
