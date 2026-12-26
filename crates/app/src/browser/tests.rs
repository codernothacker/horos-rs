//! The study list, with clicks and keys.

use super::autoclean::Candidate;
use super::work::Done;
use super::{Answer, Clean, PAGE, words};
use crate::app::App;
use crate::feature::Kind;
use crate::tasks::Message;
use crate::testing::*;
use eframe::egui::{self, Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use viewer_library::{
    AlbumKind, CleanReason, ImportMode, ImportOptions, Library, Received, StudyFilter, StudyId,
    StudyPage, StudyStatus,
};

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::COMMAND;

/// A library with this many made-up studies.
pub(crate) fn small(folder: &Path, studies: u32) -> Program {
    let make = |data: &Path| make_test_data::browser::make_some(data, studies);
    let mut p = with_data(folder, studies, make);
    app(&mut p).report = None;
    idle(&mut p);
    p
}

/// As [`small`], with other files for the first three studies.
fn with_conflicts(folder: &Path) -> Program {
    let mut p = small(folder, 5);
    let again = folder.join("more");
    make_test_data::browser::make_conflicts(&again).unwrap();
    app(&mut p).import(vec![again]);
    until(&mut p, "import", |a| a.report.is_some());
    let summary = app(&mut p).report.take().unwrap().summary;
    assert_eq!((summary.conflicts, summary.imported), (3, 0));
    idle(&mut p);
    p
}

pub(crate) fn idle(p: &mut Program) {
    // What was clicked in the last step.
    p.run_steps(2);
    until(p, "idle", |a| a.browser.idle());
}

pub(super) fn click(p: &mut Program, label: &str) {
    // A dialog that has just opened finds its place with the first frames.
    p.run_steps(2);
    if label == "File" {
        show_menu_bar(p);
    }
    p.get_by_label(label).click();
    p.run_steps(2);
}

fn type_in(p: &mut Program, field: &str, text: &str) {
    p.get_by_label(field).focus();
    p.step();
    p.get_by_label(field).type_text(text);
    p.run_steps(2);
}

pub(super) fn key(p: &mut Program, modifiers: Modifiers, key: Key) {
    p.key_press_modifiers(modifiers, key);
    p.run_steps(2);
}

pub(super) fn study(p: &mut Program, index: u32) -> StudyId {
    app(p).browser.row(index).unwrap().id
}

fn row_label(p: &mut Program, index: u32) -> String {
    app(p).browser.row(index).unwrap().patient_id.clone()
}

fn click_row(p: &mut Program, index: u32, modifiers: Modifiers) {
    let id = row_label(p, index);
    p.get_by_label_contains(&id).click_modifiers(modifiers);
    p.run_steps(2);
}

pub(super) fn select(p: &mut Program, indexes: &[u32]) {
    let ids: Vec<StudyId> = indexes.iter().map(|i| study(p, *i)).collect();
    let list = &mut app(p).browser;
    list.select(indexes[0], ids[0]);
    for (index, id) in indexes.iter().zip(ids).skip(1) {
        list.toggle(*index, id);
    }
    idle(p);
}

pub(super) fn library(p: &mut Program) -> Library {
    app(p).library().unwrap().clone()
}

pub(super) fn total(p: &mut Program) -> u32 {
    idle(p);
    app(p).browser.total().unwrap()
}

fn trouble(p: &mut Program) -> String {
    let text = app(p).browser.trouble().unwrap_or_default().to_owned();
    app(p).browser.close_notes();
    text
}

/// Image files below a folder.
pub(super) fn files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path));
        } else if path.extension().is_some_and(|e| e == "dcm") {
            found.push(path);
        }
    }
    found.sort();
    found
}

pub(super) fn enabled(p: &Program, label: &str) -> bool {
    !p.get_by_label(label).accesskit_node().is_disabled()
}

// The list

#[test]
fn import_search_and_filter() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let report = app(&mut p).report.take().unwrap();
    assert_eq!(report.title(), "Import finished with problems");
    // The file that was cut off, and the text file.
    assert_eq!((report.summary.failed, report.summary.not_dicom), (1, 1));
    p.step();

    p.get_by_role(egui::accesskit::Role::TextInput).focus();
    p.step();
    p.get_by_role(egui::accesskit::Role::TextInput)
        .type_text("bruno");
    p.step();
    until(&mut p, "name", |a| a.browser.total() == Some(1));
    assert_eq!(app(&mut p).browser.row(0).unwrap().patient_id, "EX-0002");
    p.get_by_label("Clear search").click();
    p.step();
    until(&mut p, "all", |a| a.browser.total() == Some(3));
    app(&mut p).browser.search("EX-0003");
    until(&mut p, "id", |a| a.browser.total() == Some(1));
    app(&mut p).browser.search("nobody");
    until(&mut p, "none", |a| a.browser.total() == Some(0));
    p.get_by_label_contains("No study matches");
    app(&mut p).browser.search("");
    app(&mut p).browser.filter_modality(Some("MR".into()));
    until(&mut p, "modality", |a| a.browser.total() == Some(1));
    app(&mut p).browser.filter_modality(None);

    // By number of images, both ways. That column is not in sight in a window this small.
    app(&mut p).settings_mut().browser.columns.truncate(1);
    let images = super::table::Column::Images.into();
    app(&mut p).settings_mut().browser.columns.push(images);
    p.step();
    p.get_by_label("Sort by # im").click();
    p.step();
    until(&mut p, "sorted", |a| a.browser.row(0).is_some());
    let first = app(&mut p).browser.row(0).unwrap().patient_id.clone();
    p.get_by_label("Sort by # im").click();
    p.step();
    until(&mut p, "sorted", |a| a.browser.row(0).is_some());
    assert_ne!(first, app(&mut p).browser.row(0).unwrap().patient_id);
}

#[test]
fn the_end_of_a_long_list_is_read_when_it_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 120);
    assert!(app(&mut p).browser.row(119).is_none());
    app(&mut p).browser.reveal(119);
    until(&mut p, "last study", |a| a.browser.row(119).is_some());
    let last = app(&mut p).browser.row(119).unwrap().patient_id.clone();
    p.get_by_label_contains(&last);
}

#[test]
fn a_late_answer_to_an_old_question_is_ignored() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    let old = app(&mut p).browser.generation;
    app(&mut p).browser.search("knee");
    idle(&mut p);
    let found = app(&mut p).browser.total();
    assert!(found < Some(5));
    let send = |p: &mut Program, answer| {
        app(p).send(Message::Browser(answer));
        p.run_steps(2);
    };
    let page = StudyPage {
        rows: Vec::new(),
        total: 77,
    };
    send(
        &mut p,
        Answer::Page {
            generation: old,
            page: 0,
            result: Ok(page),
            took: 0.0,
        },
    );
    let failed = Answer::Page {
        generation: old,
        page: 0,
        result: Err("old".into()),
        took: 0.0,
    };
    send(&mut p, failed);
    assert_eq!(app(&mut p).browser.total(), found);
    assert_eq!(app(&mut p).browser.error(), None);

    // The number of studies for conditions that have changed since.
    app(&mut p)
        .browser
        .edit_smart_album(None, "x", &StudyFilter::default());
    idle(&mut p);
    let ticket = app(&mut p).browser.ticket - 1;
    let count = Done::Count {
        ticket,
        result: Ok(77),
    };
    send(&mut p, Answer::Done(Box::new(count)));
    assert!(p.query_by_label_contains("77").is_none());
    p.get_by_label("No condition: all 5 studies match");
    // Studies selected in a list that is no longer there.
    app(&mut p).browser.close_dialog();
    let range = Done::Range {
        generation: old,
        add: false,
        result: Ok(vec![StudyId(1)]),
    };
    send(&mut p, Answer::Done(Box::new(range)));
    assert!(app(&mut p).browser.selected().is_empty());
}

#[test]
fn failures_are_shown_and_the_list_stays() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 4);
    select(&mut p, &[0, 1]);
    let send = |p: &mut Program, answer| {
        app(p).send(Message::Browser(answer));
        p.run_steps(2);
    };
    let e = || "it broke".to_owned();
    send(&mut p, Answer::Overview(Err(e())));
    assert!(trouble(&mut p).starts_with("The albums cannot be read"));
    let generation = app(&mut p).browser.generation;
    let places = Done::Places {
        generation,
        result: Err(e()),
    };
    send(&mut p, Answer::Done(Box::new(places)));
    assert!(trouble(&mut p).contains("Nothing is selected"));
    assert!(app(&mut p).browser.selected().is_empty());

    app(&mut p).browser.clean_up(&Clean {
        older_than_days: Some(1),
        ..Default::default()
    });
    p.run_steps(2);
    let ticket = app(&mut p).browser.ticket;
    let proposed = Done::Proposed {
        ticket,
        result: Err(e()),
    };
    send(&mut p, Answer::Done(Box::new(proposed)));
    p.get_by_label("The list cannot be made: it broke");
    app(&mut p).browser.close_dialog();
    app(&mut p)
        .browser
        .edit_smart_album(None, "x", &StudyFilter::default());
    idle(&mut p);
    let ticket = app(&mut p).browser.ticket;
    let count = Done::Count {
        ticket,
        result: Err(e()),
    };
    send(&mut p, Answer::Done(Box::new(count)));
    p.get_by_label("The studies cannot be counted: it broke");
    app(&mut p).browser.close_dialog();

    select(&mut p, &[0]);
    app(&mut p).browser.ask_delete();
    idle(&mut p);
    let ticket = app(&mut p).browser.ticket;
    let facts = Done::Facts {
        ticket,
        result: Err(e()),
    };
    send(&mut p, Answer::Done(Box::new(facts)));
    p.get_by_label("Nothing can be deleted now");
    assert!(app(&mut p).browser.confirm_delete().is_err());
    click(&mut p, "Close");
    assert_eq!(total(&mut p), 4);

    // The whole list fails, and works again.
    let page = Answer::Page {
        generation: app(&mut p).browser.generation,
        page: 0,
        result: Err(e()),
        took: 0.0,
    };
    send(&mut p, page);
    p.get_by_label_contains("The study list cannot be read");
    app(&mut p).browser.refresh();
    assert_eq!(total(&mut p), 4);
}

// Selection

#[test]
fn several_studies_are_selected_with_the_mouse() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 8);
    let ids: Vec<StudyId> = (0..8).map(|i| study(&mut p, i)).collect();
    let selected = |p: &mut Program| {
        let selected = app(p).browser.selected();
        let mut places: Vec<usize> = selected
            .iter()
            .map(|s| ids.iter().position(|i| i == s).unwrap())
            .collect();
        places.sort_unstable();
        places
    };
    click_row(&mut p, 1, NONE);
    click_row(&mut p, 4, CTRL);
    assert_eq!(selected(&mut p), [1, 4]);
    p.get_by_label("2 studies selected");
    click_row(&mut p, 6, Modifiers::SHIFT);
    assert_eq!(selected(&mut p), [4, 5, 6], "from the last click on");
    click_row(&mut p, 5, CTRL);
    assert_eq!(selected(&mut p), [4, 6]);
    click_row(&mut p, 1, Modifiers::SHIFT | CTRL);
    assert_eq!(selected(&mut p), [1, 2, 3, 4, 5, 6]);
    click_row(&mut p, 0, NONE);
    assert_eq!(selected(&mut p), [0]);

    // A right click on another study is about that one.
    let id = row_label(&mut p, 7);
    p.get_by_label_contains(&id).click_secondary();
    p.run_steps(2);
    assert_eq!(selected(&mut p), [7]);
    click(&mut p, "Lock");
    idle(&mut p);
    assert!(app(&mut p).browser.row(7).unwrap().locked);
    assert_eq!(selected(&mut p), [7], "it stays selected");
}

#[test]
fn everything_works_with_the_keyboard_beyond_what_is_loaded() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 250);
    let count = |p: &mut Program| {
        idle(p);
        app(p).browser.selected().len()
    };
    let focus = |p: &mut Program| {
        idle(p);
        app(p).browser.selection.focus().unwrap().0
    };
    key(&mut p, NONE, Key::ArrowDown);
    assert_eq!((focus(&mut p), count(&mut p)), (0, 1));
    key(&mut p, NONE, Key::ArrowDown);
    key(&mut p, Modifiers::SHIFT, Key::ArrowDown);
    assert_eq!((focus(&mut p), count(&mut p)), (2, 2));
    key(&mut p, CTRL, Key::ArrowDown);
    key(&mut p, CTRL, Key::ArrowDown);
    assert_eq!((focus(&mut p), count(&mut p)), (4, 2));
    key(&mut p, CTRL, Key::Space);
    assert_eq!(count(&mut p), 3);
    key(&mut p, CTRL, Key::Space);
    assert_eq!(count(&mut p), 2);
    key(&mut p, NONE, Key::Space);
    assert_eq!(count(&mut p), 1);

    key(&mut p, NONE, Key::Home);
    assert!(app(&mut p).browser.row(249).is_none());
    key(&mut p, Modifiers::SHIFT, Key::End);
    assert_eq!((count(&mut p), focus(&mut p)), (250, 249));
    key(&mut p, NONE, Key::PageUp);
    assert_eq!(count(&mut p), 1);
    assert!(focus(&mut p) < 249 && focus(&mut p) > 200);
    key(&mut p, NONE, Key::End);
    assert_eq!((focus(&mut p), count(&mut p)), (249, 1));
    key(&mut p, NONE, Key::Home);
    key(&mut p, CTRL, Key::A);
    assert_eq!(count(&mut p), 250);
    let all = app(&mut p).browser.selected();

    // A change of the library keeps it, in every part of the list.
    app(&mut p).browser.refresh();
    assert_eq!(count(&mut p), 250);
    // Another order as well, but not what a filter hides.
    app(&mut p)
        .browser
        .sort(viewer_library::StudySort::PatientName);
    assert_eq!(count(&mut p), 250);
    app(&mut p).browser.search("knee");
    let found = total(&mut p) as usize;
    assert!(found < 250 && count(&mut p) <= found.min(PAGE as usize));
    app(&mut p).browser.search("");
    idle(&mut p);

    // Studies that others have deleted are not selected any more.
    app(&mut p).browser.select_all();
    idle(&mut p);
    library(&mut p).delete_studies(&all[..3]).unwrap();
    app(&mut p).browser.refresh();
    assert_eq!(count(&mut p), 247);

    // The menu.
    key(&mut p, NONE, Key::Home);
    key(&mut p, Modifiers::SHIFT, Key::F10);
    p.run_steps(2);
    p.get_by_label_contains("Delete 1 study…");
    key(&mut p, NONE, Key::Escape);
    p.run_steps(2);
    assert!(p.query_by_label_contains("Delete 1 study…").is_none());
}

#[test]
fn keys_in_a_text_are_for_the_text() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    click_row(&mut p, 1, NONE);
    p.get_by_role(egui::accesskit::Role::TextInput).focus();
    p.step();
    for k in [Key::Delete, Key::Home, Key::End, Key::Space] {
        key(&mut p, NONE, k);
    }
    key(&mut p, CTRL, Key::A);
    assert!(!app(&mut p).browser.asks());
    assert_eq!(app(&mut p).browser.selected().len(), 1);
    // One can go on from the search to the list.
    key(&mut p, NONE, Key::ArrowDown);
    idle(&mut p);
    assert_eq!(app(&mut p).browser.selection.focus().unwrap().0, 2);
}

/// Studies with a view, in the order in which they were opened.
fn opened(p: &mut Program) -> Vec<StudyId> {
    let a = app(p);
    let ids = (1..40).map(crate::viewer::ViewId);
    ids.filter_map(|n| a.view(n)).map(|v| v.study).collect()
}

#[test]
fn enter_opens_every_selected_study() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 8);
    let ids: Vec<StudyId> = (0..8).map(|i| study(&mut p, i)).collect();
    click_row(&mut p, 4, NONE);
    click_row(&mut p, 1, CTRL);
    click_row(&mut p, 2, CTRL);
    key(&mut p, NONE, Key::Enter);
    // In the order of the list, and the one that was clicked last is in front.
    assert_eq!(opened(&mut p), [ids[1], ids[2], ids[4]]);
    let front = (1..4).map(crate::viewer::ViewId);
    let a = app(&mut p);
    let front: Vec<_> = front.filter(|v| a.is_in_front(*v)).collect();
    assert_eq!(front, [crate::viewer::ViewId(2)]);
}

#[test]
fn many_studies_are_opened_after_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 8);
    click_row(&mut p, 0, NONE);
    click_row(&mut p, 4, Modifiers::SHIFT);
    key(&mut p, NONE, Key::Enter);
    p.get_by_label("Open 5 studies?");
    assert!(opened(&mut p).is_empty());
    // "Cancel" has the focus.
    key(&mut p, NONE, Key::Enter);
    assert!(opened(&mut p).is_empty() && !app(&mut p).browser.asks());
    assert_eq!(app(&mut p).browser.selected().len(), 5);
    click(&mut p, "Actions");
    // With the name of its key.
    p.get_by_label_contains("Open 5 studies").click();
    p.run_steps(4);
    p.get_by_label("Open 5 studies?");
    click(&mut p, "Open 5 studies");
    assert_eq!(opened(&mut p).len(), 5);
}

#[test]
fn enter_waits_for_the_answer_to_what_was_typed() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    let (first, last) = (study(&mut p, 0), study(&mut p, 4));
    select(&mut p, &[0, 4]);
    let id = row_label(&mut p, 4);
    app(&mut p).browser.search(&id);
    app(&mut p).browser.open_selection();
    assert!(opened(&mut p).is_empty());
    idle(&mut p);
    p.run_steps(2);
    assert_eq!(
        opened(&mut p),
        [last],
        "not {first:?}, which is not in the list"
    );
}

#[test]
fn two_studies_are_compared_from_the_menu() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    let menu = |p: &mut Program| {
        let id = row_label(p, 1);
        p.get_by_label_contains(&id).click_secondary();
        p.run_steps(2);
    };
    click_row(&mut p, 1, NONE);
    menu(&mut p);
    assert!(!enabled(&p, "Compare"), "with one study");
    key(&mut p, NONE, Key::Escape);
    click_row(&mut p, 3, CTRL);
    let date = |p: &mut Program, i| app(p).browser.row(i).unwrap().study_date.clone();
    let (a, b) = ((date(&mut p, 1), 1), (date(&mut p, 3), 3));
    let (new, old) = if a.0 >= b.0 { (a.1, b.1) } else { (b.1, a.1) };
    let wanted = [study(&mut p, new), study(&mut p, old)];
    menu(&mut p);
    click(&mut p, "Compare");
    assert_eq!(opened(&mut p), wanted, "the newer one first");
    let first = crate::viewer::ViewId(1);
    assert!(app(&mut p).pair_of(first).is_some());
}

#[test]
fn dates_are_typed_as_the_list_shows_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 6);
    super::WRITTEN.set(Some("M/d/yyyy"));
    let date = app(&mut p).browser.row(2).unwrap().study_date.clone();
    let same = (0..6).filter(|i| app(&mut p).browser.row(*i).unwrap().study_date >= date);
    let same = same.count() as u32;
    app(&mut p).browser.form.begin_custom_dates();
    app(&mut p).browser.set_filters_visible(true);
    p.run_steps(2);
    let text = super::date(&date);
    assert!(text.contains('/'));
    type_in(&mut p, "From", &text);
    assert_eq!(total(&mut p), same);
    // In words, so that nobody takes the month for the day.
    let said = format!("From: {}", super::dates::clear(&date));
    p.get_by_label(&said);
    // The other order is no date here, and the list stays.
    type_in(&mut p, "To", "31/12/2099");
    p.get_by_label("A date is not complete. Write it as 1/31/2026 or 2026-01-31");
    assert_eq!(total(&mut p), same);
    super::WRITTEN.set(None);
}

// Albums

#[test]
fn default_albums_are_made_once() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    for _ in 0..2 {
        app(&mut p).browser.create_default_albums();
        idle(&mut p);
        let albums = &app(&mut p).browser.overview.albums;
        assert_eq!(albums.len(), 19);
        let count = |name: &str| {
            let album = albums.iter().find(|a| a.name == name);
            album.expect(name).study_count
        };
        assert_eq!(count("Just Added (last hour)"), 3);
        assert_eq!(count("Just Opened"), 0);
        assert_eq!(count("Interesting Cases"), 0);
    }
}

#[test]
fn albums_are_made_filled_renamed_and_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 6);
    select(&mut p, &[0, 2]);
    click(&mut p, "Actions");
    click(&mut p, "Add to album");
    p.get_all_by_label("New album…").next().unwrap().click();
    p.run_steps(3);
    p.get_by_label("2 studies will be in it.");
    assert!(!enabled(&p, "Create"));
    type_in(&mut p, "Name", "Teaching");
    click(&mut p, "Create");
    idle(&mut p);
    p.get_by_label("Album Teaching, 2 studies");

    // Another one is dragged in.
    let id = row_label(&mut p, 4);
    let from = p.get_by_label_contains(&id).rect().center();
    let to = p.get_by_label("Album Teaching, 2 studies").rect().center();
    drag(&mut p, egui::PointerButton::Primary, from, to - from);
    idle(&mut p);
    click(&mut p, "Album Teaching, 3 studies");
    assert_eq!(total(&mut p), 3);
    p.get_by_label("Remove filter Album: Teaching");

    select(&mut p, &[0]);
    click(&mut p, "Actions");
    click(&mut p, "Take out of \"Teaching\"");
    assert_eq!(total(&mut p), 2);
    let menu = |p: &mut Program, label: &str, what: &str| {
        p.get_by_label(label).click_secondary();
        p.run_steps(2);
        click(p, what);
    };
    menu(&mut p, "Album Teaching, 2 studies", "Rename…");
    type_in(&mut p, "Name", " 2");
    click(&mut p, "Rename");
    idle(&mut p);
    let name = app(&mut p).browser.album_list()[0].name.clone();
    assert!(name.contains("Teaching") && name.contains('2'), "{name}");

    let label = format!("Album {name}, 2 studies");
    menu(&mut p, &label, "Delete album…");
    p.get_by_label_contains("All of its studies stay in the library");
    // "Cancel" has the focus.
    key(&mut p, NONE, Key::Enter);
    idle(&mut p);
    assert_eq!(library(&mut p).albums().unwrap().len(), 1);
    menu(&mut p, &label, "Delete album…");
    click(&mut p, "Delete album");
    assert_eq!(total(&mut p), 6, "all studies are shown again");
    assert!(library(&mut p).albums().unwrap().is_empty());
}

#[test]
fn an_album_that_is_gone_is_explained() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let lib = library(&mut p);
    let album = lib.create_album("A").unwrap();
    let smart = lib
        .create_smart_album("S", &StudyFilter::default())
        .unwrap();
    app(&mut p).browser.refresh();
    idle(&mut p);
    app(&mut p).browser.show_album(Some(album));
    idle(&mut p);
    p.get_by_label_contains("The album is empty");
    lib.delete_album(album).unwrap();
    app(&mut p).browser.refresh();
    assert_eq!(total(&mut p), 3);

    let first = study(&mut p, 0);
    app(&mut p).browser.rename_album(album, "B");
    idle(&mut p);
    assert!(trouble(&mut p).contains("not renamed"));
    app(&mut p).browser.delete_album(album);
    idle(&mut p);
    assert!(trouble(&mut p).contains("album was not deleted"));
    app(&mut p).browser.add_to_album(smart, vec![first]);
    idle(&mut p);
    assert!(trouble(&mut p).contains("Nothing was added"));
    lib.delete_album(smart).unwrap();
    app(&mut p)
        .browser
        .save_smart_album(Some(smart), "S", StudyFilter::default());
    idle(&mut p);
    assert!(trouble(&mut p).contains("smart album was not changed"));
    app(&mut p).browser.create_album("C", vec![StudyId(999)]);
    idle(&mut p);
    assert!(trouble(&mut p).contains("album was not made"));
    assert_eq!(total(&mut p), 3);
}

#[test]
fn a_smart_album_counts_while_it_is_edited() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 9);
    p.get_by_label("Database").click_secondary();
    click(&mut p, "Add a smart album…");
    idle(&mut p);
    p.get_by_label("No condition: all 9 studies match");
    type_in(&mut p, "Description", "knee");
    idle(&mut p);
    p.get_by_label("3 studies match");
    type_in(&mut p, "Added in the last days", "x");
    idle(&mut p);
    p.get_by_label("Not saved while a field is wrong");
    assert!(!enabled(&p, "Save"));
    p.get_by_label("Added in the last days").focus();
    p.step();
    key(&mut p, NONE, Key::Backspace);
    type_in(&mut p, "Name", "Knees");
    idle(&mut p);
    click(&mut p, "Save");
    idle(&mut p);
    click(&mut p, "Smart album Knees, 3 studies");
    assert_eq!(total(&mut p), 3);
    let album = library(&mut p).albums().unwrap().remove(0);
    let AlbumKind::Smart(filter) = album.kind else {
        panic!("not a smart album");
    };
    assert_eq!(filter.description, "knee");

    // Nothing changes without "Save".
    p.get_by_label("Smart album Knees, 3 studies")
        .click_secondary();
    p.run_steps(2);
    click(&mut p, "Edit conditions…");
    type_in(&mut p, "Description", "x");
    key(&mut p, NONE, Key::Escape);
    idle(&mut p);
    assert!(!app(&mut p).browser.asks());
    assert_eq!(total(&mut p), 3);
}

#[test]
fn active_filters_are_visible_and_cleared_one_by_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 30);
    let first = study(&mut p, 0);
    library(&mut p).set_locked(first, true).unwrap();
    click(&mut p, "More filters");
    type_in(&mut p, "Accession number", "A0000");
    app(&mut p).browser.search("knee");
    assert_eq!(total(&mut p), 3);
    app(&mut p).browser.form.plain.locked = Some(false);
    app(&mut p).browser.apply_filter();
    idle(&mut p);
    p.get_by_label("Remove filter Not locked");
    click(&mut p, "Remove filter Accession: A0000");
    assert!(total(&mut p) >= 9);
    click(&mut p, "Save as smart album…");
    idle(&mut p);
    let n = app(&mut p).browser.total().unwrap();
    p.get_by_label(&format!("{n} studies match"));
    click(&mut p, "Cancel");
    click(&mut p, "Clear all");
    assert_eq!(total(&mut p), 30);
    assert!(p.query_by_label_contains("Remove filter").is_none());
}

// Status, comment, lock

#[test]
fn status_comment_and_lock_of_several_studies() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    select(&mut p, &[0, 1, 3]);
    click(&mut p, "Actions");
    click(&mut p, "Status");
    p.get_all_by_label("Reviewed").last().unwrap().click();
    idle(&mut p);
    let status = |p: &mut Program, i| app(p).browser.row(i).unwrap().status;
    assert_eq!(status(&mut p, 0), StudyStatus::Reviewed);
    assert_eq!(status(&mut p, 3), StudyStatus::Reviewed);
    assert_eq!(status(&mut p, 2), StudyStatus::Empty);

    let one = study(&mut p, 1);
    library(&mut p).set_study_comment(one, "old").unwrap();
    click(&mut p, "Actions");
    click(&mut p, "Comment…");
    idle(&mut p);
    p.get_by_label_contains("These studies have different comments");
    p.get_by_role(egui::accesskit::Role::MultilineTextInput)
        .type_text("seen");
    p.run_steps(2);
    click(&mut p, "Cancel");
    idle(&mut p);
    assert_eq!(app(&mut p).browser.row(0).unwrap().comment, "");
    app(&mut p).browser.edit_comment();
    idle(&mut p);
    p.get_by_role(egui::accesskit::Role::MultilineTextInput)
        .type_text("seen");
    p.run_steps(2);
    click(&mut p, "Save");
    idle(&mut p);
    let comments: Vec<String> = (0..5)
        .map(|i| app(&mut p).browser.row(i).unwrap().comment.clone())
        .collect();
    assert_eq!(comments, ["seen", "seen", "", "seen", ""]);

    // The others that Horos has, for one study.
    let one = study(&mut p, 4);
    select(&mut p, &[4]);
    app(&mut p).browser.edit_comment();
    idle(&mut p);
    type_in(&mut p, "Comments 3", "third");
    click(&mut p, "Save");
    idle(&mut p);
    let row = library(&mut p).study(one).unwrap().unwrap();
    assert_eq!(row.more_comments, ["", "third", ""]);
    select(&mut p, &[0, 1, 3]);

    // One of them is gone meanwhile: the others are changed, and it is said.
    let gone = study(&mut p, 3);
    library(&mut p).delete_studies(&[gone]).unwrap();
    app(&mut p).browser.set_locked(true);
    idle(&mut p);
    assert!(trouble(&mut p).contains("1 of 3 studies"));
    assert_eq!(app(&mut p).browser.total(), Some(4));
    assert!(app(&mut p).browser.row(0).unwrap().locked);
    assert_eq!(app(&mut p).browser.selected().len(), 2);
}

#[test]
fn a_series_has_a_comment_of_its_own() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    select(&mut p, &[0]);
    p.get_by_label_contains("One image CT").click_secondary();
    p.run_steps(2);
    click(&mut p, "Comment on series…");
    p.get_by_role(egui::accesskit::Role::MultilineTextInput)
        .type_text("the best");
    p.run_steps(2);
    click(&mut p, "Save");
    idle(&mut p);
    assert_eq!(
        app(&mut p).browser.preview().unwrap()[0].comment,
        "the best"
    );
}

// Deleting

#[test]
fn deleting_asks_first_and_leaves_the_sources_alone() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 6);
    let (data, root) = (folder.path().join("data"), folder.path().join("library"));
    let sources = files(&data);
    let inside = files(&root).len();
    assert_eq!((sources.len(), inside), (6, 6));
    select(&mut p, &[1, 2]);
    let names: Vec<String> = [1, 2].map(|i| row_label(&mut p, i)).into();

    let unchanged = |p: &mut Program| {
        assert_eq!(total(p), 6);
        assert!(!app(p).browser.asks());
        assert_eq!(files(&root).len(), 6);
    };
    // Every way out but the button changes nothing.
    key(&mut p, NONE, Key::Delete);
    idle(&mut p);
    p.get_by_label("Delete 2 studies with 2 images?");
    p.get_by_label_contains("deleted for good");
    for name in &names {
        assert_eq!(
            p.query_all_by_label_contains(name).count(),
            2,
            "row and question"
        );
    }
    assert!(p.get_by_label("Cancel").is_focused());
    key(&mut p, NONE, Key::Enter);
    unchanged(&mut p);
    key(&mut p, NONE, Key::Delete);
    idle(&mut p);
    key(&mut p, NONE, Key::Escape);
    unchanged(&mut p);
    key(&mut p, NONE, Key::Delete);
    idle(&mut p);
    // Beside the dialog.
    drag(
        &mut p,
        egui::PointerButton::Primary,
        egui::pos2(5.0, 300.0),
        egui::Vec2::ZERO,
    );
    assert!(app(&mut p).browser.asks());
    click(&mut p, "Cancel");
    unchanged(&mut p);

    key(&mut p, NONE, Key::Delete);
    idle(&mut p);
    click(&mut p, "Delete 2 studies");
    assert_eq!(total(&mut p), 4);
    p.get_by_label("Deleted 2 studies with 2 files.");
    assert_eq!(files(&root).len(), 4);
    assert_eq!(files(&data), sources);
    assert!(app(&mut p).browser.selected().is_empty());
}

#[test]
fn locked_studies_are_never_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 4);
    let locked = study(&mut p, 1);
    library(&mut p).set_locked(locked, true).unwrap();
    app(&mut p).browser.refresh();
    idle(&mut p);
    app(&mut p).browser.select_all();
    app(&mut p).browser.ask_delete();
    idle(&mut p);
    p.get_by_label("Locked studies cannot be deleted");
    p.get_by_label("1 of the 4 selected are locked. Nothing is deleted.");
    assert!(p.query_by_label("Delete 4 studies").is_none());
    click(&mut p, "Close");
    assert_eq!(total(&mut p), 4);

    // Locked after the question was asked.
    select(&mut p, &[0]);
    app(&mut p).browser.ask_delete();
    idle(&mut p);
    let other = study(&mut p, 0);
    library(&mut p).set_locked(other, true).unwrap();
    click(&mut p, "Delete 1 study");
    idle(&mut p);
    p.get_by_label("This study is locked. Nothing is deleted.");
    assert_eq!(total(&mut p), 4);
    assert_eq!(files(&folder.path().join("library")).len(), 4);

    // The last guard is the library itself, also for a series.
    let series = library(&mut p).series(other).unwrap()[0].id;
    assert!(library(&mut p).delete_series(&[series]).is_err());
}

#[test]
fn an_open_study_is_closed_before_it_is_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let (first, second) = (study(&mut p, 0), study(&mut p, 1));
    let a = app(&mut p).open(first, None).unwrap();
    let b = app(&mut p).open(second, None).unwrap();
    app(&mut p).tear_off(a);
    p.run_steps(3);
    app(&mut p).show_studies();
    p.run_steps(2);
    select(&mut p, &[0]);
    app(&mut p).browser.ask_delete();
    idle(&mut p);
    p.get_by_label("The study is open. It is closed first.");
    click(&mut p, "Delete 1 study");
    // It cannot be opened again meanwhile.
    let mut requests = Vec::new();
    if app(&mut p).browser.deletes(first) {
        app(&mut p).browser.open(first, None, &mut requests);
        assert!(requests.is_empty());
    }
    assert_eq!(total(&mut p), 2);
    assert!(app(&mut p).view(a).is_none() && app(&mut p).view(b).is_some());
    assert_eq!(app(&mut p).own_windows(), 0);
    assert_eq!(library(&mut p).study(first).unwrap(), None);
}

#[test]
fn a_study_with_comments_that_are_not_saved_is_only_deleted_after_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let first = study(&mut p, 0);
    let id = app(&mut p).open(first, None).unwrap();
    until(&mut p, "study", |a| view(a).unwrap().settled());
    app(&mut p).with_view(id, |v, s| v.edit_comments(s));
    until(&mut p, "comments", |a| view(a).unwrap().edits_comments());
    p.run_steps(3);
    p.event(egui::Event::Text("Not saved yet".into()));
    p.run_steps(2);
    let delete = |p: &mut Program| {
        app(p).show_studies();
        p.run_steps(2);
        select(p, &[0]);
        app(p).browser.ask_delete();
        idle(p);
        click(p, "Delete 1 study");
        // Its tab came to the front with the question.
        p.get_by_label("Close without saving");
        assert!(app(p).browser.deletes(first));
    };
    delete(&mut p);
    click(&mut p, "Do not close");
    p.run_steps(5);
    assert!(!app(&mut p).browser.deletes(first));
    assert!(view(app(&mut p)).unwrap().edits_comments());
    assert!(library(&mut p).study(first).unwrap().is_some());
    delete(&mut p);
    click(&mut p, "Close without saving");
    until(&mut p, "deleted", |a| a.view(id).is_none());
    idle(&mut p);
    assert_eq!(total(&mut p), 2);
    assert_eq!(library(&mut p).study(first).unwrap(), None);
}

#[test]
fn a_study_that_has_grown_is_asked_about_again() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    idle(&mut p);
    let place = (0..3).find(|i| app(&mut p).browser.row(*i).unwrap().patient_id == "EX-0001");
    let place = place.unwrap();
    let files_now = app(&mut p).browser.row(place).unwrap().image_count;
    select(&mut p, &[place]);
    app(&mut p).browser.ask_delete();
    idle(&mut p);
    // An import adds images of the same study after the question was asked.
    let more = folder.path().join("more");
    make_test_data::base::make(&more, SLICES + 5).unwrap();
    app(&mut p).import(vec![more]);
    until(&mut p, "import", |a| a.report.is_some());
    app(&mut p).report = None;
    idle(&mut p);
    click(&mut p, "Delete 1 study");
    idle(&mut p);
    p.get_by_label_contains("added or changed after the last question");
    let now = app(&mut p).browser.row(place).unwrap().image_count;
    assert_eq!(now, files_now + 5);
    p.get_by_label(&format!("Delete 1 study with {now} images?"));
    assert_eq!(total(&mut p), 3);
    click(&mut p, "Delete 1 study");
    assert_eq!(total(&mut p), 2);
    assert!(!files(&data).is_empty());
}

#[test]
fn deleting_while_an_import_runs_loses_nothing_else() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let more = folder.path().join("more");
    make_test_data::base::make(&more, 400).unwrap();
    select(&mut p, &[0]);
    let gone = study(&mut p, 0);
    app(&mut p).browser.ask_delete();
    idle(&mut p);
    app(&mut p).import(vec![more]);
    until(&mut p, "first files", |a| {
        a.importing().is_some_and(|i| i.done() > 0)
    });
    if app(&mut p).importing().is_some() {
        p.get_by_label_contains("An import is running");
    }
    app(&mut p).browser.confirm_delete().unwrap();
    until(&mut p, "import", |a| a.report.is_some());
    let summary = app(&mut p).report.take().unwrap().summary;
    assert_eq!((summary.imported, summary.failed), (good_files(400), 1));
    assert_eq!(total(&mut p), 2 + 3);
    assert_eq!(library(&mut p).study(gone).unwrap(), None);
    assert_eq!(images_in_list(&mut p), 2 + good_files(400));
}

/// All packages add to this menu, and a window can be low.
#[test]
fn every_entry_of_the_actions_is_in_reach() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    idle(&mut p);
    let place = (0..3).find(|i| app(&mut p).browser.row(*i).unwrap().patient_id == "EX-0001");
    select(&mut p, &[place.unwrap()]);
    p.get_by_label_contains("Coronal, tall pixels").click();
    p.run_steps(2);
    for height in [600.0, 420.0] {
        p.set_size(egui::vec2(1000.0, height));
        p.run_steps(4);
        click(&mut p, "Actions");
        p.run_steps(4);
        let last = "Selected series";
        p.get_by_label_contains(last).scroll_to_me();
        p.run_steps(20);
        let entry = p.get_by_label_contains(last).rect();
        let window = p.ctx.content_rect();
        assert!(window.contains_rect(entry), "{entry:?} in {window:?}");
        p.key_press(egui::Key::Escape);
        p.run_steps(4);
    }
}

#[test]
fn a_series_is_deleted_and_the_rest_stays() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    idle(&mut p);
    let place = (0..3).find(|i| app(&mut p).browser.row(*i).unwrap().patient_id == "EX-0001");
    select(&mut p, &[place.unwrap()]);
    let series = app(&mut p).browser.preview().unwrap().len();
    p.get_by_label_contains("Coronal, tall pixels").click();
    p.run_steps(2);
    click(&mut p, "Actions");
    click(&mut p, "Selected series");
    let rect = p.get_by_label("Delete this series…").rect();
    assert!(p.ctx.content_rect().contains_rect(rect), "{rect:?}");
    click(&mut p, "Delete this series…");
    idle(&mut p);
    p.get_by_label("Delete 1 series with 12 images?");
    click(&mut p, "Cancel");
    idle(&mut p);
    assert_eq!(app(&mut p).browser.preview().unwrap().len(), series);
    app(&mut p).browser.ask_delete_series();
    idle(&mut p);
    click(&mut p, "Delete 1 series");
    idle(&mut p);
    p.get_by_label("Deleted 1 series with 12 files.");
    assert_eq!(app(&mut p).browser.preview().unwrap().len(), series - 1);
    assert_eq!(total(&mut p), 3);
}

#[test]
fn files_outside_the_library_are_never_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    let outside = folder.path().join("outside");
    make_test_data::browser::make_some(&outside, 4).unwrap();
    let mine = files(&outside);
    // Two are in the library already.
    let options = ImportOptions {
        mode: ImportMode::Index,
        ..Default::default()
    };
    let job = library(&mut p).import(vec![outside.clone()], options);
    assert_eq!(job.unwrap().wait().unwrap().imported, 2);
    app(&mut p).browser.refresh();
    assert_eq!(total(&mut p), 4);
    app(&mut p).browser.select_all();
    app(&mut p).browser.ask_delete();
    idle(&mut p);
    p.get_by_label_contains("Files outside the library folder are not touched");
    click(&mut p, "Delete 4 studies");
    assert_eq!(total(&mut p), 0);
    p.get_by_label("Not touched: 2 files outside the library folder.");
    assert_eq!(files(&outside), mine);
    assert!(files(&folder.path().join("library")).is_empty());
}

#[test]
fn a_failed_deletion_is_told() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    select(&mut p, &[0]);
    let failed = super::delete::Outcome::Failed("it broke".into());
    let done = Answer::Done(Box::new(Done::Deleted(failed)));
    app(&mut p).send(Message::Browser(done));
    idle(&mut p);
    assert!(trouble(&mut p).contains("Deleting did not work: it broke"));
    assert_eq!(
        (total(&mut p), app(&mut p).browser.selected().len()),
        (2, 1)
    );
}

// Decisions

#[test]
fn a_conflict_is_compared_and_the_new_file_used() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_conflicts(folder.path());
    click(&mut p, "3 files need a decision");
    until(&mut p, "comparison", |a| a.browser.compared());
    p.get_by_label("Image in use and this file");
    // One below the other, all to be seen, and the buttons after them.
    let mut rows: Vec<_> = (1..=3)
        .map(|n| {
            p.get_by_label_contains(&format!("000{n}-again.dcm, "))
                .rect()
        })
        .collect();
    rows.sort_by(|a, b| a.top().total_cmp(&b.top()));
    let end = p.get_by_label("Discard this file…").rect().top();
    assert!(rows.windows(2).all(|w| w[0].bottom() <= w[1].top() + 0.5));
    assert!(rows[2].bottom() < end && end < 640.0, "{rows:?} {end}");
    p.get_by_label_contains("The image itself is");
    let before = library(&mut p).conflicts().unwrap();
    let root = folder.path().join("library");
    let count = files(&root).len();

    click(&mut p, "Use this file instead…");
    p.get_by_label_contains("Nothing is deleted.");
    assert!(p.get_by_label("Cancel").is_focused());
    key(&mut p, NONE, Key::Enter);
    idle(&mut p);
    assert!(library(&mut p).conflicts().unwrap() == before);

    // The view of the study reads its files again, and the pictures are made again.
    let place = (0..5)
        .find(|i| study(&mut p, *i) == before[0].study)
        .unwrap();
    app(&mut p).browser.close_dialog();
    select(&mut p, &[place]);
    app(&mut p).browser.decide();
    until(&mut p, "comparison", |a| a.browser.compared());
    click(&mut p, "Use this file instead…");
    click(&mut p, "Use this file");
    idle(&mut p);
    let after = library(&mut p).conflicts().unwrap();
    assert_eq!(after.len(), 3);
    assert!(after.iter().all(|c| c.id != before[0].id));
    assert_eq!(files(&root).len(), count);
    p.get_by_label_contains("The other file is in use now.");
    until(&mut p, "pictures", App::pictures_ready);

    // It can be discarded behind our back.
    click(&mut p, "Close");
    let first = after[0].id;
    library(&mut p).discard(first).unwrap();
    app(&mut p).browser.use_new(first);
    idle(&mut p);
    assert!(trouble(&mut p).contains("The other file is not used"));
    app(&mut p).browser.discard(first);
    idle(&mut p);
    assert!(trouble(&mut p).contains("The file was not deleted"));
    p.get_by_label("2 files need a decision");
}

#[test]
fn a_file_is_discarded_only_after_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_conflicts(folder.path());
    let root = folder.path().join("library");
    let count = files(&root).len();
    for left in [2, 1, 0] {
        app(&mut p).browser.decide();
        until(&mut p, "comparison", |a| a.browser.compared());
        click(&mut p, "Discard this file…");
        p.get_by_label_contains("for good? The image in use stays.");
        click(&mut p, "Cancel");
        assert_eq!(files(&root).len(), count - 2 + left);
        click(&mut p, "Discard this file…");
        click(&mut p, "Delete it");
        idle(&mut p);
        assert_eq!(library(&mut p).conflicts().unwrap().len(), left);
        assert_eq!(files(&root).len(), count - 3 + left);
        assert_eq!(total(&mut p), 5);
        app(&mut p).browser.close_dialog();
    }
    p.run_steps(2);
    assert!(p.query_by_label_contains("need a decision").is_none());
}

#[test]
fn a_conflict_outside_the_library_is_only_forgotten() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    let again = folder.path().join("more");
    make_test_data::browser::make_conflicts(&again).unwrap();
    let options = ImportOptions {
        mode: ImportMode::Index,
        ..Default::default()
    };
    let job = library(&mut p).import(vec![again.clone()], options);
    assert_eq!(job.unwrap().wait().unwrap().conflicts, 3);
    app(&mut p).browser.refresh();
    app(&mut p).browser.decide();
    until(&mut p, "comparison", |a| a.browser.compared());
    p.get_by_label_contains("outside the library folder");
    click(&mut p, "Discard this file…");
    p.get_by_label_contains("stays where it is");
    click(&mut p, "Forget it");
    idle(&mut p);
    assert_eq!(library(&mut p).conflicts().unwrap().len(), 2);
    assert_eq!(files(&again.join("again")).len(), 3);
}

/// The list is not idle while albums and files that need a decision are still on their way.
#[test]
fn the_overview_is_read_again_after_the_answer_that_is_late() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 1);
    app(&mut p).browser.overview_waits = true;
    library(&mut p).create_album("New").unwrap();
    app(&mut p).browser.refresh();
    until(&mut p, "list", |a| a.browser.settled());
    p.run_steps(5);
    let list = &mut app(&mut p).browser;
    assert!(!list.idle() && list.overview.albums.is_empty());
    // It was read before the album was made.
    list.receive(Answer::Overview(Ok(None)));
    assert!(!list.idle());
    idle(&mut p);
    assert_eq!(app(&mut p).browser.overview.albums.len(), 1);
}

#[test]
fn quarantined_files_have_a_reason_and_are_deleted_on_demand() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    let file = folder.path().join("arrived.dcm");
    let bytes = std::fs::read(files(&folder.path().join("data")).remove(0)).unwrap();
    std::fs::write(&file, &bytes[..400]).unwrap();
    let result = library(&mut p).import_received(&file).unwrap();
    assert!(matches!(result, Received::Quarantined(_)), "{result:?}");
    app(&mut p).browser.refresh();
    idle(&mut p);
    click(&mut p, "1 file needs a decision");
    p.get_by_label_contains("Reason: the ");
    p.get_by_label_contains("400 bytes");
    click(&mut p, "Delete this file…");
    p.get_by_label_contains("may be the only copy");
    click(&mut p, "Cancel");
    assert_eq!(library(&mut p).quarantined().unwrap().len(), 1);
    click(&mut p, "Delete this file…");
    click(&mut p, "Delete it");
    idle(&mut p);
    assert!(library(&mut p).quarantined().unwrap().is_empty());
    p.get_by_label("There are none. Every file is in use or was discarded.");
}

// Cleaning up

const OLD: Clean = Clean {
    older_than_days: Some(30),
    unopened_for_days: None,
    free_gigabytes: None,
    keep_commented: true,
};

/// Makes all times in the database a month older. The library has no call for it, and it
/// never proposes what was added in the last days. Times have four bytes there, before and
/// after, so nothing moves in the file.
fn make_older(root: &Path) {
    // The threads of the program let go of it a moment later.
    drop(Library::open_within(root, Duration::from_secs(20)).unwrap());
    let path = root.join("library.sqlite");
    let mut bytes = std::fs::read(&path).unwrap();
    let number = |b: &[u8]| u32::from_be_bytes(b[..4].try_into().unwrap());
    // Changes may still be in the log: a header, and pages with 24 bytes before each.
    let log = root.join("library.sqlite-wal");
    if let Ok(pages) = std::fs::read(&log)
        && pages.len() > 32
    {
        let size = number(&pages[8..]) as usize;
        for frame in pages[32..].chunks_exact(24 + size) {
            // Not left over from before the last restart of the log.
            if frame[8..16] == pages[16..24] {
                let at = (number(frame) as usize - 1) * size;
                bytes.resize(bytes.len().max(at + size), 0);
                bytes[at..at + size].copy_from_slice(&frame[24..]);
            }
        }
        std::fs::remove_file(&log).unwrap();
        let _ = std::fs::remove_file(root.join("library.sqlite-shm"));
    }
    let now = std::time::SystemTime::now();
    let now = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
    let mut changed = 0;
    for i in 0..bytes.len() - 4 {
        let value = number(&bytes[i..]);
        if (now - 600..=now).contains(&value) {
            bytes[i..i + 4].copy_from_slice(&(value - 40 * 86400).to_be_bytes());
            changed += 1;
        }
    }
    assert!(changed > 0);
    std::fs::write(&path, bytes).unwrap();
}

#[test]
fn cleaning_up_is_off_until_a_rule_is_set() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    assert!(Clean::default().is_off());
    click(&mut p, "File");
    click(&mut p, "Clean up the library…");
    p.get_by_label_contains("No rule is on");
    assert!(!enabled(&p, "Show what would be deleted"));
    click(&mut p, "The last examination is older than");
    click(&mut p, "Show what would be deleted");
    idle(&mut p);
    p.get_by_label("By these rules nothing would be deleted.");
    assert!(p.query_by_label_contains("Delete these").is_none());
    assert_eq!(total(&mut p), 3);
    // The rule is remembered, and still deletes nothing by itself.
    assert!(!app(&mut p).settings_mut().browser.clean.is_off());
    click(&mut p, "Close");
    assert_eq!(total(&mut p), 3);
}

#[test]
fn cleaning_up_deletes_only_what_was_listed_and_is_still_allowed() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("library");
    let p = small(folder.path(), 8);
    let sources = files(&folder.path().join("data"));
    drop(p);
    make_older(&root);
    let mut p = start(root.clone(), Vec::new());
    until(&mut p, "list", |a| a.browser.total() == Some(8));
    idle(&mut p);
    let ids: Vec<StudyId> = (0..8).map(|i| study(&mut p, i)).collect();
    let lib = library(&mut p);
    lib.set_locked(ids[0], true).unwrap();
    lib.set_study_comment(ids[1], "keep").unwrap();
    let album = lib.create_album("A").unwrap();
    lib.add_to_album(album, &[ids[2]]).unwrap();

    app(&mut p).browser.show_found(&OLD);
    idle(&mut p);
    assert_eq!(app(&mut p).browser.found(), Some(5));
    p.get_by_label_contains("Would be deleted: 5 studies with 5 images");
    // Three more are protected after the list was made.
    lib.set_locked(ids[3], true).unwrap();
    lib.add_to_album(album, &[ids[4]]).unwrap();
    lib.set_study_comment(ids[5], "keep").unwrap();

    click(&mut p, "Delete these 5 studies…");
    p.get_by_label_contains("Delete the 5 studies with 5 images");
    assert!(p.get_by_label("Cancel").is_focused());
    key(&mut p, NONE, Key::Enter);
    assert_eq!(total(&mut p), 8);
    click(&mut p, "Delete these 5 studies…");
    click(&mut p, "Delete 5 studies");
    assert_eq!(total(&mut p), 6);
    p.get_by_label("Deleted 2 studies with 2 files.");
    p.get_by_label_contains("3 studies were kept");
    let left: Vec<StudyId> = (0..6).map(|i| study(&mut p, i)).collect();
    assert!(ids[..6].iter().all(|id| left.contains(id)));
    assert_eq!(files(&root).len(), 6);
    assert_eq!(files(&folder.path().join("data")), sources);
}

#[test]
fn another_rule_makes_the_list_invalid() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    app(&mut p).browser.clean_up(&OLD);
    p.run_steps(2);
    let row = app(&mut p).browser.row(0).unwrap().clone();
    let ticket = app(&mut p).browser.ticket;
    let candidate = Candidate {
        study: row,
        reason: CleanReason::Age,
        bytes: 1,
        last_used: 0,
    };
    let proposed = |ticket| {
        let result = Ok(vec![candidate.clone()]);
        Answer::Done(Box::new(Done::Proposed { ticket, result }))
    };
    app(&mut p).send(Message::Browser(proposed(ticket)));
    p.run_steps(2);
    p.get_by_label("Delete these 1 study…");
    click(&mut p, "Keep studies with a comment");
    assert!(p.query_by_label("Delete these 1 study…").is_none());
    // Nor does a late answer bring it back.
    app(&mut p).send(Message::Browser(proposed(ticket)));
    p.run_steps(2);
    assert_eq!(app(&mut p).browser.found(), None);
}

// Look

#[test]
fn nothing_overlaps_in_a_narrow_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    show_menu_bar(&mut p);
    app(&mut p).browser.search("e");
    idle(&mut p);
    for width in [480.0, 520.0, 560.0, 620.0, 760.0, 1200.0] {
        p.set_size(egui::vec2(width, 640.0));
        p.run_steps(3);
        let field = p.get_by_role(egui::accesskit::Role::TextInput).rect();
        let mut places = vec![field];
        for label in ["Clear search", "More filters"] {
            places.push(p.get_by_label(label).rect());
        }
        let others = [
            "Import a DICOM file or folder",
            "Delete selected images from the database",
            "Modality",
            "Time Interval",
            "More tools",
            "Actions",
        ];
        for label in others {
            places.extend(p.query_all_by_label(label).map(|n| n.rect()));
        }
        let window = p.get_by_label("Window").rect();
        assert!(window.right() <= width, "{width}: {window:?}");
        for (i, a) in places.iter().enumerate() {
            assert!(a.left() >= 0.0 && a.right() <= width, "{width}: {a:?}");
            for b in &places[i + 1..] {
                assert!(!a.shrink(0.5).intersects(*b), "{width}: {a:?} {b:?}");
            }
        }
    }
}

#[test]
fn columns_are_chosen_and_remembered() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    assert!(p.query_by_label("Sort by Patient ID").is_some());
    p.get_by_label("Sort by Patient name").click_secondary();
    p.run_steps(2);
    assert!(!enabled(&p, "Patient name"));
    // It may be further down in the menu.
    p.get_by_label("Key images").scroll_to_me();
    p.run_steps(20);
    click(&mut p, "Key images");
    p.get_by_label("Sort by Patient name").click_secondary();
    p.run_steps(2);
    p.get_by_label("Patient ID").scroll_to_me();
    p.run_steps(20);
    click(&mut p, "Patient ID");
    assert!(p.query_by_label("Sort by Patient ID").is_none());
    let root = folder.path().join("library");
    let started = Instant::now();
    let saved = || crate::settings::Settings::load(&root).browser.columns;
    let is_there = |s: &super::settings::Shown| s.column == super::table::Column::KeyImages;
    while !saved().iter().any(is_there) {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn columns_fit_what_is_in_them_until_somebody_sets_them() {
    use super::table::Column as C;
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 40);
    super::WRITTEN.set(Some("dddd, d MMMM yyyy"));
    p.set_size(egui::vec2(2752.0, 1600.0));
    app(&mut p).browser.refresh();
    idle(&mut p);
    p.run_steps(3);
    let width = |p: &Program, title: &str| {
        let label = format!("Sort by {title}");
        let found = p.query_by_label(&label);
        found.map_or(0.0, |n| n.rect().width())
    };
    // Nobody has written a comment, so there is more room for others.
    let empty = C::Comment.info();
    assert_eq!(width(&p, empty.title), empty.least);
    // The longest day of the system is whole.
    let day = super::dates::taken("20280927", "225858");
    let ctx = p.ctx.clone();
    let font = crate::look::text(crate::look::SMALL, crate::look::Weight::Medium);
    let long = ctx.fonts_mut(|f| f.layout_no_wrap(day, font, egui::Color32::WHITE));
    assert!(width(&p, "Date Acquired") >= long.size().x + 12.0);
    super::WRITTEN.set(None);

    // From the first change on they stay as they are.
    let edge = p.get_by_label("Sort by Patient name").rect();
    let from = egui::pos2(edge.right(), edge.center().y);
    drag(
        &mut p,
        egui::PointerButton::Primary,
        from,
        egui::vec2(-40.0, 0.0),
    );
    let name = width(&p, "Patient name");
    assert!((name - (edge.width() - 40.0)).abs() < 2.0, "{name}");
    let lib = library(&mut p);
    lib.set_study_comment(study(&mut p, 0), "A long comment about this study")
        .unwrap();
    app(&mut p).browser.refresh();
    idle(&mut p);
    p.run_steps(2);
    assert_eq!(width(&p, "Patient name"), name);
    assert_eq!(width(&p, empty.title), empty.least);
}

#[test]
fn lines_are_as_high_as_the_user_wants() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let height = |p: &mut Program| {
        let label = row_label(p, 0);
        p.get_by_label_contains(&label).rect().height()
    };
    assert_eq!(height(&mut p), super::split::ROW);
    for (name, wanted) in [("Small", 17.0), ("Large", 26.0)] {
        p.get_by_label("Sort by Patient name").click_secondary();
        p.run_steps(2);
        click(&mut p, name);
        p.run_steps(2);
        assert_eq!(height(&mut p), wanted);
        assert_eq!(p.get_by_label("Database").rect().height(), wanted);
    }
}

#[test]
fn typing_a_name_goes_to_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 250);
    app(&mut p)
        .browser
        .sort(viewer_library::StudySort::PatientName);
    idle(&mut p);
    click_row(&mut p, 0, NONE);
    // On a page that was never read.
    let names = library(&mut p);
    let query = app(&mut p).browser.whole_query();
    let rows = names.studies(&query).unwrap().rows;
    let shown = |r: &viewer_library::StudyRow| viewer_library::display_name(&r.patient_name);
    let first = shown(&rows[0]);
    let start = |i: usize| shown(&rows[i]).to_lowercase();
    let far = (150..250).find(|i| {
        let typed = start(*i);
        (0..*i).all(|j| start(j) != typed)
    });
    let far = far.unwrap();
    assert!(app(&mut p).browser.row(far as u32).is_none());
    p.event(egui::Event::Text(first));
    p.run_steps(2);
    idle(&mut p);
    assert_eq!(app(&mut p).browser.selected(), [rows[0].id]);
    // Nobody has this name, and nothing else is selected for it. After a pause it is a new one.
    p.run_steps(80);
    p.event(egui::Event::Text("qqq".into()));
    p.run_steps(2);
    idle(&mut p);
    assert!(app(&mut p).browser.nobody_named());
    assert_eq!(app(&mut p).browser.selected(), [rows[0].id]);
    p.run_steps(80);
    p.event(egui::Event::Text(start(far)));
    // Enter waits for the answer.
    p.key_press(Key::Enter);
    p.run_steps(2);
    assert_eq!(opened(&mut p), [rows[far].id]);
    assert_eq!(app(&mut p).browser.selected(), [rows[far].id]);
}

#[test]
fn each_album_keeps_its_order() {
    use viewer_library::StudySort;
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    let album = library(&mut p).create_album("A").unwrap();
    let all: Vec<StudyId> = (0..5).map(|i| study(&mut p, i)).collect();
    library(&mut p).add_to_album(album, &all).unwrap();
    app(&mut p).browser.refresh();
    idle(&mut p);
    let usual = app(&mut p).settings_mut().browser.sort;
    click(&mut p, "Album A, 5 studies");
    idle(&mut p);
    click(&mut p, "Sort by Date Acquired");
    idle(&mut p);
    assert!(app(&mut p).browser.sorted_by(StudySort::StudyDate));
    click(&mut p, "Database");
    idle(&mut p);
    assert!(app(&mut p).browser.sorted_by(usual) && usual != StudySort::StudyDate);
    // Also after the settings were read again.
    let settings = app(&mut p).settings_mut().clone();
    let settings: crate::settings::Settings =
        serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
    app(&mut p).browser = super::Browser::new();
    app(&mut p).browser.use_settings(&settings.browser);
    idle(&mut p);
    click(&mut p, "Album A, 5 studies");
    idle(&mut p);
    assert!(app(&mut p).browser.sorted_by(StudySort::StudyDate));
}

#[test]
fn the_picture_of_a_damaged_series_says_which_image_it_shows() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    idle(&mut p);
    let place = (0..3).find(|i| app(&mut p).browser.row(*i).unwrap().patient_id == "EX-0003");
    select(&mut p, &[place.unwrap()]);
    until(&mut p, "pictures", App::pictures_ready);
    let series = app(&mut p).browser.preview().unwrap();
    let damaged = series.iter().find(|s| s.frame_count == 5).unwrap().clone();
    let card = p.get_by_label_contains(&damaged.description);
    let text = card.accesskit_node().label().unwrap_or_default();
    assert!(text.contains("Image 4 of 5"), "{text}");
}

#[test]
fn nothing_is_drawn_while_nothing_changes() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 5);
    select(&mut p, &[0]);
    until(&mut p, "pictures", App::pictures_ready);
    // Work in the background may still end and be drawn once. After that it stays quiet.
    let started = Instant::now();
    let mut quiet = 0;
    while quiet < 30 {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "drawn all the time"
        );
        std::thread::sleep(Duration::from_millis(10));
        p.step();
        let delay = p.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        quiet = if delay > Duration::from_secs(1) {
            quiet + 1
        } else {
            0
        };
    }
}

// What other features do with the selection

#[test]
fn series_are_opened_and_fused_in_mpr_from_the_list() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    // One study with an axial series of many images and a coronal one.
    let place = (0..3).find(|i| app(&mut p).browser.row(*i).unwrap().patient_id == "EX-0001");
    select(&mut p, &[place.unwrap()]);
    let rows = app(&mut p).browser.preview().unwrap().to_vec();
    let (axial, coronal) = (&rows[0], &rows[1]);
    let tab = |n| crate::feature::FeatureTab(Kind::Mpr, n);

    let card = |s| format!("{} CT", words::series(s));
    p.get_by_label_contains(&card(axial)).click();
    p.run_steps(2);
    click(&mut p, "Actions");
    click(&mut p, "Selected series");
    click(&mut p, "Open in MPR");
    assert_eq!(app(&mut p).feature_window(tab(1)), Some(false));

    app(&mut p).show_studies();
    p.run_steps(3);
    p.get_by_label_contains(&card(coronal))
        .click_modifiers(CTRL);
    p.run_steps(2);
    click(&mut p, "Actions");
    click(&mut p, "Selected series");
    assert!(p.query_by_label("Open in MPR").is_none());
    p.get_by_label("Fuse in MPR").hover();
    p.run_steps(4);
    let text = format!(
        "CT {} over CT {}",
        words::series(axial),
        words::series(coronal)
    );
    p.get_by_label(&text).click();
    p.run_steps(4);
    assert_eq!(app(&mut p).feature_window(tab(2)), Some(false));
}

/// The new design keeps nearly as many studies in sight as the first one had, and all tools
/// can be reached at every width.
#[test]
fn many_studies_and_all_tools_are_in_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 70);
    // The narrow window has no room for the column that is counted.
    for (wide, high, before) in [
        (1000.0, 700.0, 0),
        (1376.0, 800.0, 13),
        (1600.0, 940.0, 20),
        (2752.0, 1600.0, 53),
    ] {
        p.set_size(egui::vec2(wide, high));
        p.run_steps(6);
        idle(&mut p);
        p.run_steps(3);
        let mut whole = 0;
        for i in 0..70 {
            if app(&mut p).browser.row(i).is_none() {
                break;
            }
            let label = row_label(&mut p, i);
            let row = p
                .query_all_by_label_contains(&label)
                .next()
                .map(|n| n.rect().height());
            whole += u32::from(row.is_some_and(|h| h > super::split::ROW - 0.5));
        }
        assert!(whole * 100 >= before * 85, "{wide}: {whole} of {before}");
        let more = p.query_by_label(crate::overflow::MORE).map(|m| m.click());
        p.run_steps(4);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(wide, high));
        for tool in [
            "Import a DICOM file or folder",
            "Time Interval",
            "Modality",
            "More filters",
            "Patients",
            "Table",
        ] {
            let found = p.query_all_by_label(tool).next();
            let found = found.unwrap_or_else(|| panic!("{tool} at {wide}"));
            assert!(window.contains_rect(found.rect()), "{tool} at {wide}");
        }
        for tool in [
            "Export selected study/series to a DICOM folder",
            "Query and retrieve a DICOM study from a DICOM node",
            "Send selected study/series to a DICOM node",
            "Anonymize selected study/series to a DICOM folder",
            "Burn a DICOM-compatible CD or DVD",
            "Delete selected images from the database",
            "Bring Viewers windows to the front",
            "View selected study/series",
            "Create/Open a report for selected study",
        ] {
            let found = p.query_all_by_label(tool).next();
            assert!(found.is_some(), "{tool} at {wide}");
        }
        if more.is_some() {
            p.key_press(Key::Escape);
            p.run_steps(3);
        }
    }
}

/// The middle of a cell of a line.
fn cell(p: &mut Program, index: u32, title: &str) -> egui::Pos2 {
    let label = format!("Sort by {title}");
    let x = p.get_by_label(&label).rect().center().x;
    let id = row_label(p, index);
    let y = p.get_by_label_contains(&id).rect().center().y;
    egui::pos2(x, y)
}

fn click_at(p: &mut Program, at: egui::Pos2) {
    for pressed in [true, false] {
        p.event(egui::Event::PointerMoved(at));
        p.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: NONE,
        });
        p.step();
    }
}

fn is_written(p: &mut Program, index: u32, comment: &str) {
    until(p, "the comment", |a| {
        a.browser.row(index).is_some_and(|r| r.comment == comment)
    });
}

#[test]
fn comments_and_status_are_changed_in_the_list() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    p.set_size(egui::vec2(2000.0, 900.0));
    p.run_steps(4);
    click_row(&mut p, 1, NONE);
    idle(&mut p);
    p.key_press(Key::F2);
    p.run_steps(2);
    assert!(app(&mut p).browser.in_place.is_writing());
    p.event(egui::Event::Text("Call back".into()));
    p.run_steps(2);
    p.key_press(Key::Enter);
    is_written(&mut p, 1, "Call back");
    assert!(opened(&mut p).is_empty());

    // Escape leaves it as it was, and the list has the keys again.
    p.key_press(Key::F2);
    p.run_steps(2);
    p.event(egui::Event::Text(" never".into()));
    p.run_steps(2);
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(!app(&mut p).browser.in_place.is_writing());
    idle(&mut p);
    is_written(&mut p, 1, "Call back");

    // The first click on another study selects it, and the second one writes.
    let at = cell(&mut p, 0, "Comments");
    click_at(&mut p, at);
    p.run_steps(40);
    assert!(!app(&mut p).browser.in_place.is_writing());
    click_at(&mut p, at);
    p.run_steps(40);
    assert!(app(&mut p).browser.in_place.is_writing());
    p.event(egui::Event::Text("Second".into()));
    p.run_steps(2);
    // A click elsewhere keeps what was written.
    let at = cell(&mut p, 2, "Comments");
    click_at(&mut p, at);
    is_written(&mut p, 0, "Second");

    let at = cell(&mut p, 2, "Status");
    p.run_steps(40);
    click_at(&mut p, at);
    p.run_steps(40);
    p.get_by_label("Reviewed").click();
    until(&mut p, "the status", |a| {
        a.browser
            .row(2)
            .is_some_and(|r| r.status == StudyStatus::Reviewed)
    });
    // Several have one dialog.
    app(&mut p).browser.select_all();
    p.run_steps(2);
    p.key_press(Key::F2);
    p.run_steps(2);
    assert!(app(&mut p).browser.dialog.is_some());
}

#[test]
fn space_plays_and_backspace_asks_to_delete() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    click_row(&mut p, 1, NONE);
    idle(&mut p);
    p.key_press(Key::Space);
    p.run_steps(2);
    assert!(app(&mut p).browser.playing);
    p.key_press(Key::Space);
    p.run_steps(2);
    assert!(!app(&mut p).browser.playing);
    p.key_press(Key::Backspace);
    until(&mut p, "question", |a| a.browser.dialog.is_some());
    assert_eq!(total(&mut p), 2);
}

#[test]
fn names_can_be_hidden_in_the_table() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    click_row(&mut p, 0, NONE);
    idle(&mut p);
    let name = app(&mut p).browser.row(0).unwrap().patient_name.clone();
    let name = viewer_library::display_name(&name);
    p.run_steps(2);
    assert!(p.query_all_by_label_contains(&name).next().is_some());
    app(&mut p).settings_mut().browser.hide_names = true;
    p.run_steps(3);
    assert!(p.query_all_by_label_contains(&name).next().is_none());
    assert_eq!(p.query_all_by_label_contains("Name hidden, ").count(), 2);
}

/// The program ends, or another library is opened, while a comment is being written.
#[test]
fn a_comment_that_is_being_written_goes_into_its_own_library() {
    let folder = tempfile::tempdir().unwrap();
    let second = folder.path().join("second");
    std::fs::create_dir_all(&second).unwrap();
    // The same numbers of studies are in both.
    let mut p = small(&second, 2);
    app(&mut p).close();
    drop(p);
    let second = second.join("library");
    let mut p = small(folder.path(), 2);
    // Wide enough for the column with the comments.
    p.set_size(egui::vec2(2000.0, 900.0));
    p.run_steps(3);
    let write = |p: &mut Program, text: &str| {
        click_row(p, 1, NONE);
        idle(p);
        p.key_press(Key::F2);
        p.run_steps(3);
        p.event(egui::Event::Text(text.into()));
        p.run_steps(2);
        assert!(app(p).browser.in_place.is_writing());
    };
    let comments = |root: &Path| {
        let library = viewer_library::Library::open_within(root, Duration::from_secs(20));
        let rows = library.unwrap().studies(&Default::default()).unwrap().rows;
        let mut texts: Vec<_> = rows.into_iter().map(|r| r.comment).collect();
        texts.sort();
        texts
    };
    write(&mut p, "For the first");
    let first = app(&mut p).folder().to_owned();
    app(&mut p).browser_request(super::Request::Databases(Some(second.clone())));
    until(&mut p, "an answer", |a| a.databases.is_settled());
    p.run_steps(3);
    click(&mut p, "Open it");
    until(&mut p, "the other one", |a| {
        a.library_open() && a.folder() != first
    });
    until(&mut p, "list", |a| a.browser.total() == Some(2));
    assert_eq!(comments(&first), ["", "For the first"]);

    write(&mut p, "Until the end");
    app(&mut p).close();
    drop(p);
    assert_eq!(comments(&second), ["", "Until the end"]);
    assert_eq!(comments(&first), ["", "For the first"]);
}

#[test]
fn a_comment_with_lines_opens_in_the_dialog() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    p.set_size(egui::vec2(2000.0, 900.0));
    let id = study(&mut p, 1);
    library(&mut p).set_study_comment(id, "The first").unwrap();
    library(&mut p).set_more_comment(id, 3, "One\ntwo").unwrap();
    app(&mut p).settings_mut().browser.columns = [
        super::table::Column::Name,
        super::table::Column::Id,
        super::table::Column::Comment3,
    ]
    .map(super::settings::Shown::from)
    .to_vec();
    app(&mut p).browser.refresh();
    idle(&mut p);
    p.run_steps(3);
    click_row(&mut p, 1, NONE);
    idle(&mut p);
    let title = super::table::Column::Comment3.info().title;
    let at = cell(&mut p, 1, title);
    click_at(&mut p, at);
    p.run_steps(40);
    assert!(app(&mut p).browser.dialog.is_some());
    idle(&mut p);
    p.run_steps(3);
    let field = p.get_by_label("Comments 3").accesskit_node().is_focused();
    assert!(field, "the comment that was clicked has the keys");
    p.key_press_modifiers(CTRL, Key::End);
    p.event(egui::Event::Text(" three".into()));
    p.run_steps(2);
    click(&mut p, "Save");
    until(&mut p, "saved", |a| {
        let row = a.browser.row(1);
        row.is_some_and(|r| r.more_comments[1].contains("three"))
    });
    let row = app(&mut p).browser.row(1).unwrap().clone();
    assert_eq!(row.more_comments[1], "One\ntwo three");
    assert_eq!(row.comment, "The first");
}

#[test]
fn a_wide_list_shows_the_whole_titles() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    // Room for all of them and more.
    p.set_size(egui::vec2(3400.0, 1000.0));
    idle(&mut p);
    p.run_steps(3);
    let shown = app(&mut p).browser.columns.clone();
    assert_eq!(shown.len(), super::table::Column::RANKS.len());
    let ctx = p.ctx.clone();
    let font = crate::look::text(12.0, crate::look::Weight::Medium);
    for s in shown {
        let title = s.column.info().title.to_owned();
        let color = egui::Color32::WHITE;
        let text = ctx.fonts_mut(|f| f.layout_no_wrap(title.clone(), font.clone(), color));
        let room = s.width - 2.0 * super::split::PADDING;
        assert!(room >= text.size().x, "{title}: {room}");
    }
}

/// The step of `--flow` that types a name, with the data of the flow.
#[test]
fn the_flow_types_a_name_that_only_one_patient_has() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 250);
    let first = study(&mut p, 0);
    click_row(&mut p, 0, NONE);
    idle(&mut p);
    let (at, name) = crate::flow::browser::name_to_type(&app(&mut p).browser).unwrap();
    // What all have in common leads to the first of them.
    p.event(egui::Event::Text("Example".into()));
    p.run_steps(2);
    idle(&mut p);
    assert_eq!(app(&mut p).browser.selected(), [first]);
    p.run_steps(80);
    for letter in name.chars() {
        p.event(egui::Event::Text(letter.into()));
    }
    p.run_steps(2);
    idle(&mut p);
    assert!(at > 0);
    assert_eq!(app(&mut p).browser.focus_place(), Some(at));
}
