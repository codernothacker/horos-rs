//! The wheel, other series, series that scroll together, and many key images. The series have 12,
//! 6, 4, 3 and 2 images.

use super::{StudyView, SyncBy, ViewId};
use crate::testing::make_test_data::phases::{self as data, COUNTS};
use crate::testing::*;
use eframe::egui::{Key, Modifiers, PointerButton, Rect, vec2};
use egui_kittest::kittest::Queryable;
use viewer_engine::Command;
use viewer_library::{SeriesId, StudyStatus};

const FAR: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};

fn start_with(folder: &std::path::Path, patient: &str, tiles: u32) -> (Program, ViewId) {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, patient);
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, tiles);
    placed(&mut p);
    (p, id)
}

/// Also the positions of all images are known.
fn placed(p: &mut Program) {
    until(p, "all images", |a| {
        let v = view(a).unwrap();
        let mut contents = v.tiles().iter().filter_map(|t| t.content());
        v.settled() && contents.all(super::Content::is_placed)
    });
}

fn all(p: &mut Program) -> Vec<SeriesId> {
    let rows = view(app(p)).unwrap().series_rows();
    rows.iter().map(|r| r.id).collect()
}

/// The place in the list of the series in each tile, and the number of its image, from 0.
fn tiles(p: &mut Program) -> Vec<[usize; 2]> {
    placed(p);
    let ids = all(p);
    let v = view(app(p)).unwrap();
    let place = |t: &super::Tile| {
        let c = t.content().unwrap();
        let at = ids.iter().position(|i| *i == c.row.id).unwrap();
        [at, c.viewport.state().frame]
    };
    v.tiles().iter().map(place).collect()
}

fn go(p: &mut Program, id: ViewId, tile: usize, image: usize) {
    app(p).with_view(id, |v, _| {
        v.activate(tile);
        v.apply(Command::GoTo(image));
    });
    p.run_steps(2);
}

fn frames(p: &mut Program) -> Vec<usize> {
    tiles(p).into_iter().map(|t| t[1]).collect()
}

/// Puts the pointer on the image of the only tile.
fn over_image(p: &mut Program) -> Rect {
    let (now, count) = {
        let c = view(app(p)).unwrap().active().unwrap();
        (c.viewport.state().frame + 1, c.viewport.frame_count())
    };
    let name = format!("Image {now} of {count}");
    let rect = p.get_all_by_label(&name).next().unwrap().rect();
    p.hover_at(rect.center());
    p.step();
    rect
}

#[test]
fn series_scroll_together_by_number_ratio_and_steps() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path(), "EX-3702", 2);
    assert_eq!(tiles(&mut p), [[0, 0], [1, 0]]);
    // The other series lies elsewhere and in another direction.
    go(&mut p, id, 0, 4);
    assert_eq!(frames(&mut p), [4, 0]);
    let by = |p: &mut Program, by| {
        let mut settings = app(p).settings_mut().viewer.clone();
        app(p).with_view(id, |v, _| v.sync_by(by, &mut settings));
        app(p).settings_mut().viewer = settings;
        p.run_steps(2);
    };
    by(&mut p, SyncBy::Number);
    for (image, other) in [(3, 3), (9, 5), (2, 2)] {
        go(&mut p, id, 0, image);
        assert_eq!(frames(&mut p), [image, other]);
    }
    let whole = p.ctx.content_rect();
    let said = "Follows by number, not by position";
    let written = texts(&p, whole);
    assert!(written.iter().any(|t| t.contains(said)), "{written:?}");
    // Zoom and lines need a common place.
    let rest = |t: &String| t.contains("Not all is linked: the series");
    assert!(written.iter().any(rest), "{written:?}");
    assert!(!written.iter().any(|t| t.contains("Not linked")));

    by(&mut p, SyncBy::Ratio);
    for (image, other) in [(11, 5), (5, 2), (0, 0)] {
        go(&mut p, id, 0, image);
        assert_eq!(frames(&mut p), [image, other]);
    }
    // And back, from the other tile.
    go(&mut p, id, 1, 5);
    assert_eq!(frames(&mut p), [11, 5]);

    app(&mut p).settings_mut().viewer.sync_position = false;
    go(&mut p, id, 1, 1);
    go(&mut p, id, 0, 4);
    assert_eq!(frames(&mut p), [4, 1]);
    by(&mut p, SyncBy::Relative);
    // At its ends the shorter one waits.
    for (image, other) in [(6, 3), (11, 5), (0, 0), (4, 1)] {
        go(&mut p, id, 0, image);
        assert_eq!(frames(&mut p), [image, other]);
    }
    // Another series is counted from the image that it shows.
    let four = all(&mut p)[2];
    app(&mut p).with_view(id, |v, s| v.show_series(1, four, s));
    placed(&mut p);
    p.run_steps(2);
    go(&mut p, id, 0, 6);
    assert_eq!(tiles(&mut p), [[0, 6], [2, 2]]);
    for (image, other) in [(3, 0), (5, 1)] {
        go(&mut p, id, 0, image);
        assert_eq!(frames(&mut p), [image, other]);
    }
}

#[test]
fn the_wheel_goes_as_the_user_likes() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path(), "EX-3702", 1);
    over_image(&mut p);
    let turn = |p: &mut Program, lines: f32| {
        wheel(p, -lines, Modifiers::NONE);
        tiles(p)[0]
    };
    assert_eq!(turn(&mut p, 1.0), [0, 1]);
    app(&mut p).settings_mut().viewer.scrolling.reversed = true;
    assert_eq!(turn(&mut p, 1.0), [0, 0]);
    // It stops at the end.
    assert_eq!(turn(&mut p, 1.0), [0, 0]);
    app(&mut p).settings_mut().viewer.scrolling.reversed = false;

    app(&mut p).settings_mut().viewer.scrolling.round = true;
    assert_eq!(turn(&mut p, -1.0), [0, 11]);
    assert_eq!(turn(&mut p, 1.0), [0, 0]);
    // The last image is always seen, however fast the wheel is.
    go(&mut p, id, 0, 9);
    assert_eq!(turn(&mut p, 5.0), [0, 11]);
    p.key_press(Key::ArrowDown);
    p.step();
    assert_eq!(tiles(&mut p), [[0, 0]]);

    // The next series comes before the first image of this one.
    app(&mut p).settings_mut().viewer.scrolling.next_series = true;
    assert_eq!(turn(&mut p, -1.0), [0, 11]);
    assert_eq!(turn(&mut p, 1.0), [1, 0]);
    // And back to where it came from.
    assert_eq!(turn(&mut p, -1.0), [0, 11]);
    // Nothing is behind the last one, and two images do not go round.
    let two = all(&mut p)[4];
    app(&mut p).with_view(id, |v, s| v.show_series(0, two, s));
    placed(&mut p);
    go(&mut p, id, 0, 1);
    assert_eq!(turn(&mut p, 1.0), [4, 1]);
}

#[test]
fn zoom_keeps_the_pointer_or_the_middle() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path(), "EX-3702", 1);
    let center = |p: &mut Program| {
        let content = view(app(p)).unwrap().active().unwrap();
        content.viewport.free_view().unwrap().center
    };
    for at_pointer in [true, false] {
        app(&mut p).settings_mut().viewer.scrolling.at_pointer = at_pointer;
        app(&mut p).with_view(id, |v, _| v.apply(Command::Reset));
        let rect = over_image(&mut p);
        let before = center(&mut p);
        let from = rect.center() + vec2(120.0, 60.0);
        drag(&mut p, PointerButton::Secondary, from, vec2(0.0, -90.0));
        let after = center(&mut p);
        let moved = (0..2).any(|i| (before[i] - after[i]).abs() > 1.0);
        assert_eq!(moved, at_pointer, "{before:?} {after:?}");
    }
}

#[test]
fn all_tiles_go_to_the_next_series() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, _) = start_with(folder.path(), "EX-3702", 2);
    let mut press = |key| {
        p.key_press_modifiers(FAR, key);
        p.step();
        let shown = tiles(&mut p).into_iter().map(|t| t[0]);
        shown.collect::<Vec<_>>()
    };
    // The last ones fill both tiles.
    for wanted in [[2, 3], [3, 4], [3, 4]] {
        assert_eq!(press(Key::ArrowRight), wanted);
    }
    for wanted in [[1, 2], [0, 1], [0, 1]] {
        assert_eq!(press(Key::ArrowLeft), wanted);
    }
}

#[test]
fn phases_of_a_series_are_not_the_next_series() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path(), "EX-3700", 1);
    let find = |p: &mut Program, name: &str| {
        let rows = view(app(p)).unwrap().series_rows();
        rows.iter().find(|r| r.description == name).unwrap().id
    };
    let named = find(&mut p, "Named phases");
    app(&mut p).with_view(id, |v, s| v.show_series(0, named, s));
    until(&mut p, "phases", |a| {
        view(a).is_some_and(|v| v.settled() && v.active().is_some_and(|c| c.phase().is_some()))
    });
    p.key_press_modifiers(Modifiers::COMMAND, Key::ArrowRight);
    p.step();
    let now = view(app(&mut p)).unwrap().tile_series(0);
    assert_eq!(now, Some(find(&mut p, "Diffusion")));
}

/// Of the series of the study, as the library has them.
fn keys(p: &mut Program) -> Vec<u32> {
    let library = app(p).library().unwrap().clone();
    let count = |id: SeriesId| {
        let entries = library.frame_entries(id).unwrap();
        entries.iter().filter(|e| e.key_image).count() as u32
    };
    all(p).into_iter().map(count).collect()
}

fn wait_for_keys(p: &mut Program, wanted: u32) {
    let started = std::time::Instant::now();
    while keys(p) != [wanted, 0, 0, 0, 0] {
        assert!(started.elapsed().as_secs() < 60, "{:?}", keys(p));
        p.step();
    }
    placed(p);
}

#[test]
fn many_key_images_at_once() {
    use super::key_images::Many;
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path(), "EX-3702", 1);
    let mark = |p: &mut Program, which| {
        app(p).with_view(id, |v, s| v.mark_many(which, s));
        p.run_steps(3);
    };
    mark(&mut p, Many::None);
    p.get_by_label("The series has no key images.");

    // An ROI on the third image.
    go(&mut p, id, 0, 2);
    p.key_press(Key::L);
    p.step();
    crate::roi::tests::until_described(&mut p);
    let middle = over_image(&mut p).center();
    drag(&mut p, PointerButton::Primary, middle, vec2(60.0, 30.0));
    p.run_steps(2);
    mark(&mut p, Many::WithRois);
    wait_for_keys(&mut p, 1);
    let content = view(app(&mut p)).unwrap().active().unwrap();
    assert_eq!(content.key_images.indices().collect::<Vec<_>>(), [2]);

    // One among others is not lost without a question.
    mark(&mut p, Many::All);
    p.get_by_label_contains("1 key image among its 12 images");
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert_eq!(keys(&mut p)[0], 1);
    mark(&mut p, Many::All);
    p.get_by_label("Mark All").click();
    p.run_steps(3);
    wait_for_keys(&mut p, COUNTS[0]);

    app(&mut p).with_view(id, |v, s| v.show_only_keys(true, s));
    placed(&mut p);
    mark(&mut p, Many::None);
    p.get_by_label("Remove").click();
    p.run_steps(3);
    wait_for_keys(&mut p, 0);
    // There is something to see still.
    assert_eq!(tiles(&mut p), [[0, 2]]);
    let content = view(app(&mut p)).unwrap().active().unwrap();
    assert!(!content.key_images.only());
}

#[test]
fn status_and_comments_from_the_viewer() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start_with(folder.path(), "EX-3702", 1);
    let study = view(app(&mut p)).unwrap().study;
    let library = app(&mut p).library().unwrap().clone();
    app(&mut p).with_view(id, |v, s| v.set_status(StudyStatus::Dictated, s));
    until(&mut p, "status", |a| {
        view(a).unwrap().study_status() == Some(StudyStatus::Dictated)
    });
    let row = library.study(study).unwrap().unwrap();
    assert_eq!(row.status, StudyStatus::Dictated);

    library.set_more_comment(study, 3, "Third").unwrap();
    let open_sheet = |p: &mut Program| {
        p.key_press_modifiers(FAR, Key::C);
        until(p, "comments", |a| view(a).unwrap().edits_comments());
        p.run_steps(3);
    };
    open_sheet(&mut p);
    // The first field has the keyboard.
    p.event(eframe::egui::Event::Text("Of the study".into()));
    p.run_steps(2);
    let series = view(app(&mut p)).unwrap().series_rows()[0].clone();
    let name = format!("Series {}", crate::browser::series_title(&series));
    p.get_by_label(&name).focus();
    p.run_steps(2);
    p.get_by_label(&name).type_text("Of the series");
    p.run_steps(2);
    // Meanwhile somebody else writes the second one.
    library.set_more_comment(study, 2, "Second").unwrap();
    p.get_by_label("Save").click();
    p.run_steps(3);
    let of_series = |a: &crate::app::App| {
        let series = a.library().unwrap().series(study).unwrap();
        series[0].comment.clone()
    };
    until(&mut p, "written", |a| of_series(a) == "Of the series");
    let row = library.study(study).unwrap().unwrap();
    assert_eq!(row.comment, "Of the study");
    assert_eq!(row.more_comments, ["Second", "Third", ""]);
    assert!(!view(app(&mut p)).unwrap().edits_comments());

    open_sheet(&mut p);
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(!view(app(&mut p)).is_some_and(StudyView::edits_comments));
}

/// Four views in the order in which they were often taken, each a series of its own.
fn mammograms(folder: &std::path::Path) -> std::io::Result<usize> {
    use crate::testing::make_test_data::dicom::{Canvas, Dicom, EXPLICIT, Files};
    let mut files = Files::new(folder);
    let class = "1.2.840.10008.5.1.4.1.1.1.2";
    let views = [("L", "MLO"), ("L", "CC"), ("R", "MLO"), ("R", "CC")];
    for (number, (side, projection)) in (1..).zip(views) {
        let image = Dicom::new(191, number, 1, class, "MG", &format!("Series {number}"))
            .patient("Example^Breast", "EX-0191", "19700101", "F")
            .study("20260403", "Breast")
            .set(0x0018, 0x5101, "CS", projection)
            .set(0x0020, 0x0062, "CS", side)
            .signed(&Canvas::new(64, 96, 3000.0), 0.0, 1.0);
        files.write(&format!("{number}.dcm"), image.bytes(EXPLICIT))?;
    }
    Ok(files.count)
}

#[test]
fn mammograms_open_in_their_places_and_the_wheel_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, mammograms);
    app(&mut p).report = None;
    open(&mut p, "EX-0191");
    let id = view(app(&mut p)).unwrap().id;
    // R CC, L CC above R MLO, L MLO.
    assert_eq!(tiles(&mut p), [[3, 0], [1, 0], [2, 0], [0, 0]]);

    app(&mut p).set_layout(id, 1, 1);
    let first = all(&mut p)[0];
    app(&mut p).with_view(id, |v, s| v.show_series(0, first, s));
    placed(&mut p);
    over_image(&mut p);
    wheel(&mut p, -1.0, Modifiers::NONE);
    assert_eq!(tiles(&mut p), [[1, 0]]);
    wheel(&mut p, 1.0, Modifiers::NONE);
    assert_eq!(tiles(&mut p), [[0, 0]]);
    app(&mut p).settings_mut().viewer.scrolling.next_projection = false;
    wheel(&mut p, -1.0, Modifiers::NONE);
    assert_eq!(tiles(&mut p), [[0, 0]]);
}
