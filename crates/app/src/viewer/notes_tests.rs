//! Comments that the library refuses or that are typed while something closes, the notice of the
//! bar without annotations, and series that begin with empty images.

use super::link::{in_short, most_important};
use super::{StudyView, SyncBy, ViewId, ViewRequest};
use crate::app::App;
use crate::browser::Request;
use crate::testing::make_test_data::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use crate::testing::make_test_data::phases as data;
use crate::testing::*;
use crate::tests::close_main_window;
use eframe::egui::{Event, Key};
use egui_kittest::kittest::Queryable;
use std::path::Path;
use viewer_library::{Library, StudyId, StudyQuery, StudyRow};

const SERIES: &str = "Of the series";

fn program(folder: &Path) -> (Program, ViewId, StudyId) {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, "EX-3702");
    let v = view(app(&mut p)).unwrap();
    let (id, study) = (v.id, v.study);
    (p, id, study)
}

fn database(folder: &Path, what: &str) {
    let db = rusqlite::Connection::open(folder.join("library/library.sqlite")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(20)).unwrap();
    db.execute_batch(what).unwrap();
}

/// The comment of the study is written before that of the series, which is refused.
fn refuse(folder: &Path) {
    database(
        folder,
        "CREATE TRIGGER refuse BEFORE UPDATE OF comment ON series
         BEGIN SELECT RAISE(FAIL, 'the disk is full'); END;",
    );
}

fn accept(folder: &Path) {
    database(folder, "DROP TRIGGER refuse;");
}

fn row(p: &mut Program, study: StudyId) -> StudyRow {
    let library = app(p).library().unwrap();
    library.study(study).unwrap().unwrap()
}

fn of_series(p: &mut Program, study: StudyId) -> String {
    let library = app(p).library().unwrap();
    library.series(study).unwrap()[0].comment.clone()
}

/// Opens the sheet and types into the fields of the study and of the series.
fn typed(p: &mut Program, id: ViewId) {
    app(p).with_view(id, |v, s| v.edit_comments(s));
    until(p, "comments", |a| view(a).unwrap().edits_comments());
    p.run_steps(3);
    p.event(Event::Text("First".into()));
    p.run_steps(2);
    let series = view(app(p)).unwrap().series_rows()[0].clone();
    let name = format!("Series {}", crate::browser::series_title(&series));
    p.get_by_label(&name).focus();
    p.run_steps(2);
    p.get_by_label(&name).type_text(SERIES);
    p.run_steps(2);
}

fn is_shown(p: &Program, text: &str) -> bool {
    let all = texts(p, p.ctx.content_rect());
    all.iter().any(|t| t.contains(text))
}

fn press(p: &mut Program, button: &str) {
    p.get_by_label(button).click();
    p.run_steps(3);
}

fn is_refused(p: &mut Program) {
    until(p, "refused", |a| !view(a).unwrap().saves_comments());
    p.run_steps(2);
    assert!(is_shown(p, "Not all comments were saved"));
    assert!(is_shown(p, SERIES), "the text is still there");
}

#[test]
fn comments_that_were_refused_stay_until_they_are_written() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id, study) = program(folder.path());
    refuse(folder.path());
    typed(&mut p, id);
    press(&mut p, "Save");
    is_refused(&mut p);
    assert_eq!(row(&mut p, study).comment, "First");
    assert_eq!(of_series(&mut p, study), "");

    // The part that was written is changed back, and somebody else writes another one.
    p.get_by_label("Study").focus();
    p.run_steps(2);
    for _ in 0.."First".len() {
        p.key_press(Key::Backspace);
        p.step();
    }
    let library = app(&mut p).library().unwrap().clone();
    library.set_more_comment(study, 2, "Of others").unwrap();
    accept(folder.path());
    press(&mut p, "Try again");
    until(&mut p, "written", |a| {
        !view(a).unwrap().has_unsaved_comments()
    });
    assert_eq!(of_series(&mut p, study), SERIES);
    let now = row(&mut p, study);
    assert_eq!(now.comment, "");
    assert_eq!(now.more_comments[0], "Of others");
    p.run_steps(2);
    assert!(!view(app(&mut p)).unwrap().edits_comments());
}

#[test]
fn a_tab_with_comments_that_are_not_saved_asks() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id, study) = program(folder.path());
    typed(&mut p, id);
    // Beside the sheet, and the key for it once more.
    p.hover_at(eframe::egui::pos2(5.0, 300.0));
    p.drag_at(eframe::egui::pos2(5.0, 300.0));
    p.drop_at(eframe::egui::pos2(5.0, 300.0));
    app(&mut p).with_view(id, |v, s| v.edit_comments(s));
    p.run_steps(3);
    assert!(is_shown(&p, SERIES));

    let close = |p: &mut Program| {
        app(p).view_request(id, ViewRequest::Close);
        p.run_steps(3);
        assert!(is_shown(p, "The comments are not saved"));
        assert!(is_shown(p, SERIES));
    };
    close(&mut p);
    press(&mut p, "Do not close");
    assert!(!view(app(&mut p)).unwrap().is_leaving());
    assert!(is_shown(&p, SERIES));

    refuse(folder.path());
    close(&mut p);
    press(&mut p, "Save");
    is_refused(&mut p);
    accept(folder.path());
    press(&mut p, "Try again");
    until(&mut p, "closed", |a| view(a).is_none());
    assert_eq!(of_series(&mut p, study), SERIES);
    assert_eq!(row(&mut p, study).comment, "First");
}

#[test]
fn a_tab_closes_without_the_comments_when_the_user_wants_it() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id, study) = program(folder.path());
    typed(&mut p, id);
    app(&mut p).view_request(id, ViewRequest::Close);
    p.run_steps(3);
    press(&mut p, "Close without saving");
    until(&mut p, "closed", |a| view(a).is_none());
    assert_eq!(of_series(&mut p, study), "");
}

/// Another library is opened in the same way, once the work for this one has ended.
#[test]
fn the_program_waits_for_comments_that_are_not_saved() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, id, study) = program(folder.path());
    typed(&mut p, id);
    app(&mut p).view_request(id, ViewRequest::Database);
    p.run_steps(2);
    close_main_window(&mut p);
    p.run_steps(5);
    let v = view(app(&mut p)).unwrap();
    assert!(v.is_leaving() && v.asks());
    assert!(is_shown(&p, "The comments are not saved"));
    assert!(!is_shown(&p, "Do not close"));
    press(&mut p, "Save");
    until(&mut p, "saved", |a| !view(a).unwrap().is_leaving());
    assert_eq!(of_series(&mut p, study), SERIES);
}

/// The comments go into the database that they were typed for, or nowhere.
#[test]
fn another_database_waits_for_comments_that_are_not_saved() {
    for saved in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let second = folder.path().join("Second");
        drop(Library::open(&second).unwrap());
        let (mut p, id, study) = program(folder.path());
        let root = app(&mut p).library().unwrap().root().to_owned();
        typed(&mut p, id);
        refuse(folder.path());
        let request = Request::Databases(Some(second.clone()));
        app(&mut p).browser_request(request);
        until(&mut p, "an answer", |a| a.databases.is_settled());
        app(&mut p).agree_to_change();
        p.run_steps(5);
        let still = |p: &mut Program| app(p).library().unwrap().root() == root;
        assert!(still(&mut p) && view(app(&mut p)).unwrap().asks());
        assert!(is_shown(&p, "The comments are not saved"));
        assert!(!is_shown(&p, "Do not close"));
        if saved {
            press(&mut p, "Save");
            is_refused(&mut p);
            assert!(still(&mut p));
            accept(folder.path());
            press(&mut p, "Try again");
        } else {
            press(&mut p, "Close without saving");
        }
        until(&mut p, "the other database", |a| {
            a.library_open() && a.library().unwrap().root() != root
        });
        let other = app(&mut p).library().unwrap().clone();
        assert!(view(app(&mut p)).is_none());
        assert_eq!(other.studies(&StudyQuery::default()).unwrap().total, 0);
        let first = Library::open_within(&root, std::time::Duration::from_secs(20)).unwrap();
        let wanted = if saved { ("First", SERIES) } else { ("", "") };
        let series = first.series(study).unwrap()[0].comment.clone();
        let of_study = first.study(study).unwrap().unwrap().comment;
        assert_eq!((of_study.as_str(), series.as_str()), wanted);
    }
}

#[test]
fn without_annotations_the_bar_says_how_tiles_follow() {
    let lies = "Not linked: the series lie elsewhere";
    let number = "Follows by number, not by position";
    assert_eq!(most_important([number, lies].into_iter()), Some(lies));
    assert_eq!(most_important([lies, number].into_iter()), Some(lies));
    assert_eq!(most_important([number].into_iter()), Some(number));
    assert_eq!(in_short(lies), "Not linked");

    let folder = tempfile::tempdir().unwrap();
    let (mut p, id, _) = program(folder.path());
    app(&mut p).set_layout(id, 1, 2);
    until(&mut p, "all images", |a| {
        let v = view(a).unwrap();
        let mut contents = v.tiles().iter().filter_map(|t| t.content());
        v.settled() && contents.all(super::Content::is_placed)
    });
    app(&mut p).settings_mut().viewer.annotations = false;
    p.run_steps(3);
    // By place, two series in other frames of reference cannot follow each other.
    assert!(is_shown(&p, "Not linked"));
    for (by, said) in [
        (SyncBy::Number, "Follows by number"),
        (SyncBy::Ratio, "Follows by ratio"),
        (SyncBy::Relative, "Follows by steps"),
    ] {
        let mut settings = app(&mut p).settings_mut().viewer.clone();
        app(&mut p).with_view(id, |v, _| v.sync_by(by, &mut settings));
        app(&mut p).settings_mut().viewer = settings;
        p.run_steps(3);
        let all = texts(&p, p.ctx.content_rect());
        assert!(all.iter().any(|t| t == said), "{said}: {all:?}");
        assert!(!is_shown(&p, "Not linked"));
    }
}

const IMAGES: u32 = 9;

/// Series with a number of empty images at first. In the last one, only three places are different.
pub(super) fn volumes(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for (series, empty, places) in [(1, 0, 10), (2, 3, 10), (3, 3, 10), (4, 3, 3)] {
        for i in 1..=IMAGES {
            let mut c = Canvas::new(32, 32, 0.0);
            if i > empty {
                c.square(8, 8, 16, 500.0);
            }
            let place = [0.0, 0.0, f64::from(i % places) * 3.0];
            let bytes = Dicom::new(3790, series, i, CT_CLASS, "CT", "Volume")
                .patient("Example^Empty", "EX-3790", "19700707", "M")
                .study("20260604", "Empty at first")
                .plane(place, "1\\0\\0\\0\\1\\0", [1.0; 2], 3.0)
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            files.write(&format!("volume-{series}/{i}.dcm"), bytes)?;
        }
    }
    Ok(files.count)
}

#[test]
fn a_volume_that_begins_with_nothing_opens_at_its_middle() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, volumes);
    app(&mut p).report = None;
    open(&mut p, "EX-3790");
    let id = view(app(&mut p)).unwrap().id;
    let series: Vec<_> = {
        let rows = view(app(&mut p)).unwrap().series_rows();
        rows.iter().map(|r| r.id).collect()
    };
    assert_eq!(series.len(), 4);
    let settled = |a: &App| {
        let v = view(a).unwrap();
        let placed = |c: &super::Content| c.is_placed() && !c.middle_soon;
        v.settled() && v.active().is_some_and(placed)
    };
    let shows = |p: &mut Program, at: usize| {
        let wanted = series[at];
        app(p).with_view(id, |v, s| v.show_series(0, wanted, s));
        until(p, "series", |a| {
            view(a)
                .unwrap()
                .active()
                .is_some_and(|c| c.row.id == wanted)
                && settled(a)
        });
        p.run_steps(2);
        until(p, "image", settled);
        view(app(p))
            .unwrap()
            .active()
            .unwrap()
            .viewport
            .state()
            .frame
    };
    // One key image in the third one, not at its beginning.
    let library = app(&mut p).library().unwrap().clone();
    let entry = library.frame_entries(series[2]).unwrap()[5].clone();
    library
        .set_key_image(entry.image, entry.source.frame, true)
        .unwrap();
    app(&mut p).with_view(id, |v, s| v.read(s));
    until(&mut p, "key image", |a| {
        view(a).unwrap().series_rows()[2].key_image_count == 1 && settled(a)
    });
    assert_eq!(shows(&mut p, 0), 0, "its first image shows something");
    assert_eq!(shows(&mut p, 1), 4);
    assert_eq!(shows(&mut p, 2), 0, "it has a key image");
    assert_eq!(shows(&mut p, 3), 0, "it is no volume");

    // The place that the user went to is the one to come back to.
    assert_eq!(shows(&mut p, 1), 4);
    app(&mut p).with_view(id, |v, s| {
        v.apply(viewer_engine::Command::GoTo(0));
        v.read(s);
    });
    p.run_steps(2);
    until(&mut p, "read again", settled);
    let frame = |v: &StudyView| v.active().unwrap().viewport.state().frame;
    assert_eq!(frame(view(app(&mut p)).unwrap()), 0);
}
