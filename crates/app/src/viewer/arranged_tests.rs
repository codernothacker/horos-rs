//! Several series as one, parts of a series, and the matrix, in the window.

use super::arranged::Arranged;
use super::{Content, StudyView, ViewId, arranged, marked};
use crate::browser::Request;
use crate::testing::make_test_data::phases as data;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::path::Path;
use viewer_engine::{Command, PartsBy};
use viewer_library::SeriesId;

fn start(folder: &Path, patient: &str) -> (Program, ViewId) {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, patient);
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 1);
    settle(&mut p);
    (p, id)
}

fn settle(p: &mut Program) {
    until(p, "images", |a| {
        let v = view(a).unwrap();
        let mut contents = v.tiles().iter().filter_map(|t| t.content());
        v.settled() && contents.all(Content::is_placed)
    });
    p.run_steps(3);
}

fn named(p: &mut Program, name: &str) -> SeriesId {
    let rows = view(app(p)).unwrap().series_rows();
    rows.iter().find(|r| r.description == name).unwrap().id
}

fn show(p: &mut Program, id: ViewId, name: &str) {
    let series = named(p, name);
    app(p).with_view(id, |v, s| v.show_series(0, series, s));
    settle(p);
}

/// The numbers and the series of the images of a tile, in their order.
fn numbers(p: &mut Program, tile: usize) -> Vec<(i32, i32)> {
    let content = view(app(p)).unwrap().tiles()[tile].content().unwrap();
    let count = content.viewport.frame_count();
    let header = |i| content.header_of(i).unwrap().file.clone();
    let number = |i| {
        let file = header(i);
        (file.series_number.unwrap(), file.instance_number.unwrap())
    };
    (0..count).map(number).collect()
}

fn written(p: &Program) -> String {
    texts(p, p.ctx.content_rect()).join("\n")
}

fn split(p: &mut Program, id: ViewId, by: PartsBy) {
    app(p).with_view(id, |v, s| v.split(by, s));
    until(p, "the parts", |a| view(a).unwrap().parts_found().is_some());
    p.run_steps(3);
}

#[test]
fn several_series_are_one_only_in_the_view() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path(), "EX-3702");
    let study = view(app(&mut p)).unwrap().study;
    let library = app(&mut p).library().unwrap().clone();
    let before = library.series(study).unwrap();

    app(&mut p).view_mut(id).unwrap().ask_to_join();
    p.run_steps(3);
    assert!(written(&p).contains("Choose two series or more."));
    // "Twelve" is chosen already, because it is shown.
    p.get_by_label("4 Three, 3 images").click();
    p.run_steps(2);
    assert!(written(&p).contains("2 series, 15 images"));
    p.get_by_label("Open").click();
    settle(&mut p);
    let mut wanted: Vec<_> = (1..=12).map(|i| (1, i)).collect();
    wanted.extend((1..=3).map(|i| (4, i)));
    assert_eq!(numbers(&mut p, 0), wanted);
    assert!(written(&p).contains("2 series as one. This image: 1 Twelve"));
    app(&mut p).with_view(id, |v, _| v.apply(Command::GoTo(13)));
    settle(&mut p);
    let text = written(&p);
    assert!(
        text.contains("2 series as one. This image: 4 Three"),
        "{text}"
    );
    assert!(!text.contains("frames of reference"), "{text}");
    let after = library.series(study).unwrap();
    assert_eq!(after, before);

    // The number of it means the same images for a film and for paper.
    let now = view(app(&mut p)).unwrap().front().unwrap().0;
    assert!(arranged::is_own(now) && arranged::is_mixed(now));
    let entries = marked::frame_entries(&library, study, now).unwrap();
    assert_eq!(entries.len(), 15);
    assert_eq!(
        marked::row_of(study, &after, now).unwrap().description,
        "2 series as one"
    );

    // It comes back with a view that was saved, also when the number is another one.
    let saved = view(app(&mut p)).unwrap().save();
    let text = serde_json::to_string(&saved).unwrap();
    assert!(
        !text.contains("Twelve") && !text.contains("Example"),
        "{text}"
    );
    let saved = serde_json::from_str(&text).unwrap();
    app(&mut p).close_view(id);
    let id = app(&mut p).open(study, None).unwrap();
    app(&mut p).view_mut(id).unwrap().restore(saved);
    until(&mut p, "restored", |a| {
        view(a).is_some_and(StudyView::settled)
    });
    settle(&mut p);
    assert_eq!(numbers(&mut p, 0), wanted);
    let frame = |p: &mut Program| {
        let content = view(app(p)).unwrap().active().unwrap();
        content.viewport.state().frame
    };
    assert_eq!(frame(&mut p), 13);

    // Two directions in two frames of reference. Every image says so.
    let both = [named(&mut p, "Twelve"), named(&mut p, "Six coronal")];
    app(&mut p).with_view(id, |v, s| v.show_as_one(&both, s));
    settle(&mut p);
    assert_eq!(numbers(&mut p, 0).len(), 18);
    for image in [0, 17] {
        app(&mut p).with_view(id, |v, _| v.apply(Command::GoTo(image)));
        settle(&mut p);
        let text = written(&p);
        let said = "different or unknown frames of reference";
        assert!(text.contains(said), "{text}");
    }

    app(&mut p).with_view(id, |v, s| v.show_whole_series(s));
    settle(&mut p);
    assert_eq!(numbers(&mut p, 0).len(), 12);
}

#[test]
fn a_part_of_a_series_has_the_images_that_were_asked_for() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path(), "EX-3702");
    show(&mut p, id, "Twelve");
    app(&mut p).with_view(id, |v, s| v.show_part([2, 10, 3], s));
    settle(&mut p);
    assert_eq!(numbers(&mut p, 0), [(1, 2), (1, 5), (1, 8)]);
    let text = written(&p);
    let said = "Images 2 to 10, one of 3, of 1 Twelve";
    assert!(text.contains(said), "{text}");
    // A part of the part, counted as it is shown.
    app(&mut p).with_view(id, |v, s| v.show_part([2, 9, 1], s));
    settle(&mut p);
    assert_eq!(numbers(&mut p, 0), [(1, 5), (1, 8)]);
}

#[test]
fn a_series_is_split_by_time_place_and_stack() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path(), "EX-3700");
    let found = |p: &mut Program| {
        let v = view(app(p)).unwrap();
        v.parts_found().unwrap().map_err(str::to_owned)
    };
    show(&mut p, id, "Diffusion");
    split(&mut p, id, PartsBy::Time);
    assert_eq!(found(&mut p), Ok(2));
    let text = written(&p);
    assert!(text.contains("1000 s/mm\u{b2}, 6 images"), "{text}");
    app(&mut p).with_view(id, |v, s| v.open_part(1, s));
    settle(&mut p);
    let wanted: Vec<_> = (1..=6).map(|i| (4, 2 * i)).collect();
    assert_eq!(numbers(&mut p, 0), wanted);

    show(&mut p, id, "Diffusion");
    split(&mut p, id, PartsBy::Stack);
    let why = "Several images at one place follow each other. They can be divided by time.";
    assert_eq!(found(&mut p), Err(why.into()));
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    split(&mut p, id, PartsBy::Place);
    assert_eq!(found(&mut p), Ok(6));
    p.get_by_label("All Side by Side").click();
    settle(&mut p);
    let tiles = view(app(&mut p)).unwrap().tiles().len();
    assert!(tiles >= 6);
    for i in 0..6 {
        let first = 2 * i as i32 + 1;
        assert_eq!(numbers(&mut p, i), [(4, first), (4, first + 1)]);
    }

    // All phases of a series in time, not only the one that is shown.
    app(&mut p).set_layout(id, 1, 1);
    show(&mut p, id, "Cine");
    split(&mut p, id, PartsBy::Place);
    assert_eq!(found(&mut p), Ok(6));
    app(&mut p).with_view(id, |v, s| v.open_part(2, s));
    settle(&mut p);
    let wanted: Vec<_> = (25..=36).map(|i| (1, i)).collect();
    assert_eq!(numbers(&mut p, 0), wanted);
}

#[test]
fn a_click_in_the_matrix_goes_to_the_image() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path(), "EX-3702");
    show(&mut p, id, "Twelve");
    app(&mut p).view_mut(id).unwrap().toggle_matrix();
    settle(&mut p);
    for i in 1..=12 {
        p.get_by_label(&format!("Go to image {i}"));
    }
    p.get_by_label("Go to image 9").click();
    settle(&mut p);
    let v = view(app(&mut p)).unwrap();
    assert!(!v.shows_matrix());
    assert_eq!(v.active().unwrap().viewport.state().frame, 8);
}

#[test]
fn a_damaged_arrangement_shows_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path(), "EX-3702");
    let series = named(&mut p, "Two").0;
    let outside = "The images of this part cannot be found.";
    for (runs, of, why) in [
        ("[[1,1,9]]", 2, outside),
        ("[[-1,1,2]]", 2, outside),
        ("[[9223372036854775807,9,2]]", 2, outside),
        // The series has got other images since then, so the places would be wrong.
        ("[[0,1,2]]", 3, "The series has other images now"),
    ] {
        let text = format!(r#"{{"series":[{series}],"runs":{runs},"of":{of},"name":"Part"}}"#);
        let damaged: Arranged = serde_json::from_str(&text).unwrap();
        app(&mut p).with_view(id, |v, s| v.arrange(0, &damaged, s));
        until(&mut p, "an answer", |a| {
            let tile = &view(a).unwrap().tiles()[0];
            matches!(tile, super::Tile::Failed(_, e) if e.starts_with(why))
        });
    }
    let gone: Arranged = serde_json::from_str(r#"{"series":[999999]}"#).unwrap();
    app(&mut p).with_view(id, |v, s| v.arrange(0, &gone, s));
    p.run_steps(3);
    assert!(written(&p).contains("not in the study any more"));
}

fn title(p: &mut Program) -> String {
    let content = view(app(p)).unwrap().tiles()[0].content().unwrap();
    content.row.description.clone()
}

/// As after a change of the database: the series are numbered alike, and are others.
#[test]
fn the_same_numbers_of_other_series_have_their_names() {
    let part = |folder: &Path, make: fn(&Path) -> std::io::Result<usize>, patient: &str| {
        let mut p = with_data(folder, 1, make);
        app(&mut p).report = None;
        open(&mut p, patient);
        let id = view(app(&mut p)).unwrap().id;
        app(&mut p).set_layout(id, 1, 1);
        settle(&mut p);
        let text = r#"{"series":[1],"runs":[[2,1,2]],"of":OF,"name":"Two images"}"#;
        let count = app(&mut p).library().unwrap().frame_entries(SeriesId(1));
        let text = text.replace("OF", &count.unwrap().len().to_string());
        let part: Arranged = serde_json::from_str(&text).unwrap();
        app(&mut p).with_view(id, |v, s| v.arrange(0, &part, s));
        settle(&mut p);
        let study = view(app(&mut p)).unwrap().study;
        let rows = app(&mut p).library().unwrap().series(study).unwrap();
        let of = rows.iter().find(|r| r.id == SeriesId(1)).unwrap();
        let number = of.series_number.unwrap();
        let wanted = format!("Two images of {number} {}", of.description);
        assert_eq!(title(&mut p), wanted);
        wanted
    };
    let [a, b] = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let first = part(a.path(), super::tests::opposite, "EX-0190");
    let second = part(b.path(), super::notes_tests::volumes, "EX-3790");
    assert_ne!(first, second);
}

#[test]
fn a_renamed_series_has_its_new_name_in_an_arrangement() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id) = start(folder.path(), "EX-3702");
    show(&mut p, id, "Twelve");
    app(&mut p).with_view(id, |v, s| v.show_part([2, 5, 1], s));
    settle(&mut p);
    assert_eq!(title(&mut p), "Images 2 to 5 of 1 Twelve");
    let study = view(app(&mut p)).unwrap().study;
    let rename = |to: &str, from: &str| {
        let db = rusqlite::Connection::open(folder.path().join("library/library.sqlite"));
        let what = "UPDATE series SET description = ?1 WHERE description = ?2";
        assert_eq!(db.unwrap().execute(what, [to, from]).unwrap(), 1);
    };
    rename("Dozen", "Twelve");
    app(&mut p).browser_request(Request::StudyChanged(study));
    until(&mut p, "read again", |a| view(a).unwrap().settled());
    settle(&mut p);
    assert_eq!(title(&mut p), "Images 2 to 5 of 1 Dozen");
    assert_eq!(numbers(&mut p, 0), [(1, 2), (1, 3), (1, 4), (1, 5)]);
    assert!(written(&p).contains("of 1 Dozen"));

    // Also when only new images are looked for.
    rename("All", "Dozen");
    app(&mut p).with_view(id, |v, s| v.follow_arrivals(s));
    until(&mut p, "followed", |a| {
        let content = view(a).unwrap().active().unwrap();
        content.row.description == "Images 2 to 5 of 1 All"
    });
}
