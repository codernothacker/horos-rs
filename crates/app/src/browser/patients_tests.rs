//! The start screen, with clicks and keys, and people whose images have the shape of a body.

use super::View;
use crate::testing::*;
use eframe::egui::accesskit::Role;
use eframe::egui::{Key, Modifiers, Rect, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use make_test_data::body;
use std::path::Path;
use viewer_library::{StudyFilter, StudyRow};

const CTRL: Modifiers = Modifiers::COMMAND;
const PATIENTS: u32 = body::PATIENTS;

fn idle(p: &mut Program) {
    p.run_steps(3);
    until(p, "idle", |a| a.browser.idle());
    p.run_steps(2);
}

fn show(p: &mut Program, view: View) {
    app(p).settings_mut().browser.view = view;
    idle(p);
}

fn patients(folder: &Path) -> Program {
    let mut p = with_data(folder, body::STUDIES, body::make);
    app(&mut p).report = None;
    show(&mut p, View::Patients);
    p
}

/// The study on the page.
fn page(p: &mut Program) -> StudyRow {
    app(p).browser.page_row().expect("a page").clone()
}

fn click(p: &mut Program, label: &str) {
    p.get_by_label(label).click();
    idle(p);
}

fn click_part(p: &mut Program, label: &str) {
    p.get_by_label_contains(label).click();
    idle(p);
}

/// What is written there.
fn painted(p: &Program, place: Rect) -> String {
    let shapes = p.output().shapes.iter();
    let text = |s: &eframe::egui::epaint::ClippedShape| match &s.shape {
        eframe::egui::Shape::Text(t) if place.contains(t.visual_bounding_rect().center()) => {
            Some(t.galley.text().to_owned())
        }
        _ => None,
    };
    shapes.filter_map(text).collect::<Vec<_>>().join(" ")
}

fn total(p: &mut Program) -> Option<u32> {
    idle(p);
    app(p).browser.total()
}

#[test]
fn a_new_library_begins_with_the_patients_and_the_choice_is_kept() {
    assert_eq!(super::Settings::default().view, View::Patients);
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    p.run_steps(2);
    click(&mut p, "Patients");
    assert!(p.query_by_label_contains("Sort by").is_none());
    drop(p);
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "list", |a| a.browser.total().is_some());
    assert_eq!(app(&mut p).browser.view, View::Patients);
    click(&mut p, "Table");
    p.get_by_label("Sort by Date Acquired");
    drop(p);
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "list", |a| a.browser.total().is_some());
    assert_eq!(app(&mut p).browser.view, View::Table);
}

#[test]
fn one_patient_with_all_studies_in_time() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    // The latest comes first, and is on the page without being asked for.
    assert_eq!(total(&mut p), Some(PATIENTS));
    let first = page(&mut p);
    assert_eq!(first.patient_id, "EX-20418");
    assert_eq!(first.description, "CT chest with contrast");
    p.get_by_label_contains("Maria Example. EX-20418, born 14 March 1961");

    // Another study on the line changes the page, and commands are about it.
    let old = app(&mut p).browser.history[3].clone();
    let when = super::dates::brief(&old.study_date, false);
    click(&mut p, &format!("{when} DX"));
    assert_eq!(page(&mut p).id, old.id);
    assert_eq!(app(&mut p).browser.selected(), [old.id]);
    p.get_by_label_contains("Chest, front");
    // Only an X-ray, and nothing before it.
    assert!(p.query_by_label_contains("Compare with").is_none());

    // It stays there when the library changes or something is looked for.
    app(&mut p).browser.refresh();
    idle(&mut p);
    assert_eq!(page(&mut p).id, old.id);
    app(&mut p).browser.search("EX-20418");
    idle(&mut p);
    assert_eq!((page(&mut p).id, total(&mut p)), (old.id, Some(1)));
    app(&mut p).browser.search("");
    idle(&mut p);
    // The table has it as well, and it is still selected.
    show(&mut p, View::Table);
    assert_eq!(app(&mut p).browser.selected(), [old.id]);
    assert_eq!(total(&mut p), Some(body::STUDIES));
    show(&mut p, View::Patients);
    assert_eq!(page(&mut p).id, old.id);

    // When it is deleted, its patient is still there.
    app(&mut p).browser.ask_delete();
    let mut asked = false;
    for _ in 0..400 {
        p.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
        asked = app(&mut p).browser.confirm_delete().is_ok();
        if asked {
            break;
        }
    }
    assert!(asked);
    app(&mut p).browser.close_dialog();
    idle(&mut p);
    app(&mut p).browser.close_notes();
    assert_eq!(page(&mut p).patient_id, "EX-20418");
    assert_eq!(app(&mut p).browser.history.len(), 3);
}

#[test]
fn a_fitting_earlier_study_is_opened_beside() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    let history = app(&mut p).browser.history.clone();
    p.get_by_label_contains("Compare with").click();
    p.run_steps(3);
    until(&mut p, "both", |a| {
        view(a).is_some_and(crate::viewer::StudyView::settled)
    });
    let a = app(&mut p);
    let ids = (1..20).map(crate::viewer::ViewId);
    let open: Vec<_> = ids.filter_map(|n| a.view(n)).map(|v| v.study).collect();
    assert_eq!(open, [history[0].id, history[1].id]);
    let first = view(a).unwrap().id;
    assert!(a.pair_of(first).is_some());
}

#[test]
fn people_of_one_name_are_told_apart() {
    let folder = tempfile::tempdir().unwrap();
    let p = patients(folder.path());
    let same: Vec<String> = p
        .query_all_by_label_contains("another patient has this name")
        .filter_map(|n| n.accesskit_node().label())
        .collect();
    assert_eq!(same.len(), 2, "{same:?}");
    for (label, id) in same.iter().zip(["EX-20344", "EX-11872"]) {
        assert!(label.starts_with("Eva Muster, ") && label.contains(id));
    }
    // It is painted, not only spoken.
    let list = p.get_by_label_contains("EX-20344").rect();
    let painted = painted(&p, list);
    assert!(painted.contains("EX-20344"), "{painted}");
}

#[test]
fn looking_for_somebody() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    click(&mut p, "Week");
    let week = total(&mut p).unwrap();
    assert!(week < PATIENTS, "{week}");
    // The field takes the keys, and looks through everything.
    p.key_press_modifiers(CTRL, Key::K);
    p.run_steps(3);
    p.event(eframe::egui::Event::Text("cholmond".into()));
    assert_eq!(total(&mut p), Some(1));
    assert_eq!(page(&mut p).patient_id, "EX-20285");
    p.key_press(Key::Enter);
    until(&mut p, "study", |a| view(a).is_some());
    p.key_press_modifiers(CTRL, Key::D);
    p.run_steps(3);
    click(&mut p, "Clear search");
    assert_eq!(total(&mut p), Some(week));
    // Again the same key: all functions of the program.
    p.key_press_modifiers(CTRL, Key::K);
    p.run_steps(3);
    assert!(!app(&mut p).searches());
    p.key_press_modifiers(CTRL, Key::K);
    p.run_steps(3);
    assert!(app(&mut p).searches());
    p.key_press(Key::Escape);
    p.run_steps(3);
    app(&mut p).browser.search("nobody has this");
    assert_eq!(total(&mut p), Some(0));
    p.get_by_label_contains("No study matches");
    click(&mut p, "All");
    assert_eq!(total(&mut p), Some(PATIENTS));
}

#[test]
fn keys_go_through_patients_and_time() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    let first = page(&mut p);
    p.get_by_label_contains("Maria Example, ").click();
    p.run_steps(2);
    let press = |p: &mut Program, key| {
        p.key_press(key);
        idle(p);
        page(p)
    };
    let before = press(&mut p, Key::ArrowLeft);
    assert_eq!(before.patient, first.patient);
    assert!(before.study_date < first.study_date);
    assert_eq!(press(&mut p, Key::ArrowRight).id, first.id);
    let below = press(&mut p, Key::ArrowDown);
    assert_ne!(below.patient, first.patient);
    assert_eq!(press(&mut p, Key::ArrowUp).id, first.id);
    let last = press(&mut p, Key::End);
    assert_eq!(last.patient_id, "EX-20285");
}

#[test]
fn series_are_opened_with_a_double_click() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    let bone = "3  Bone, CT 45 images";
    click(&mut p, bone);
    assert_eq!(app(&mut p).browser.series_selected.len(), 1);
    // Otherwise it would be the third click in a row.
    p.run_steps(40);
    let place = p.get_by_label(bone).rect().center();
    for _ in 0..2 {
        for pressed in [true, false] {
            // In one frame, because the time between frames here is too long.
            p.input_mut()
                .events
                .push(eframe::egui::Event::PointerButton {
                    pos: place,
                    button: eframe::egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
        }
        p.step();
    }
    until(&mut p, "study", |a| {
        view(a).is_some_and(crate::viewer::StudyView::settled)
    });
    let shown = view(app(&mut p)).unwrap().active().unwrap();
    assert_eq!(shown.row.description, "Bone");
}

/// What the table offers is here as well.
#[test]
fn nothing_is_lost() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    let labels = |p: &Program| -> Vec<String> {
        let all = p.query_all_by(|n| matches!(n.role(), Role::Button | Role::CheckBox));
        all.filter_map(|n| n.accesskit_node().label()).collect()
    };
    let has = |p: &Program, names: &[&str]| {
        let there = labels(p);
        for name in names {
            assert!(there.iter().any(|l| l.contains(name)), "{name}: {there:?}");
        }
    };
    has(&p, &["Import", "PACS", "Open", "Compare with"]);
    p.get_by_label("What can be done with this study").click();
    p.run_steps(4);
    let about_a_study = [
        "Key Images",
        "Send or de-identify",
        "Print",
        "Reports",
        "Meta-Data",
        "Export",
        "Status",
        "Comment",
        "Lock",
        "Unlock",
        "Add to album",
        "Delete 1 study",
        "Anonymize",
        "Burn",
    ];
    has(&p, &about_a_study);
    p.key_press(Key::Escape);
    p.run_steps(3);
    p.get_by_label("More").click();
    p.run_steps(4);
    let about_the_list = [
        "Selected Exam",
        "Viewers windows",
        "More filters",
        "Albums, Sources and Activity",
        "Columns",
        "Files that need a decision",
        "Clean up the library",
        "Take over a Horos database",
    ];
    has(&p, &about_the_list);
    p.key_press(Key::Escape);
    p.run_steps(3);

    // Several of them at once.
    p.get_by_label_contains("Jonas Sample, ").click();
    p.run_steps(2);
    p.get_by_label_contains("Anna Berger, ")
        .click_modifiers(CTRL);
    idle(&mut p);
    assert_eq!(app(&mut p).browser.selected().len(), 2);
    p.get_by_label("2 studies selected").click();
    p.run_steps(4);
    has(&p, &["Delete 2 studies"]);
    p.key_press(Key::Escape);
    p.run_steps(3);

    // Albums are one click away, and what an album leaves out is said.
    let studies = app(&mut p).browser.selected();
    app(&mut p).browser.create_album("Teaching", studies);
    idle(&mut p);
    click(&mut p, "Albums, Sources and Activity");
    click_part(&mut p, "Teaching");
    assert_eq!(total(&mut p), Some(2));
    click(&mut p, "Albums, Sources and Activity");
    click(&mut p, "Remove filter Album: Teaching");
    assert_eq!(total(&mut p), Some(PATIENTS));
    app(&mut p).browser.filter_modality(Some("MR".into()));
    assert_eq!(total(&mut p), Some(1));
    p.get_by_label_contains("Remove filter");
    assert_ne!(app(&mut p).browser.query.filter, StudyFilter::default());
}

#[test]
fn everything_has_room_in_windows_of_any_size() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    app(&mut p).browser.search("cholmond");
    idle(&mut p);
    app(&mut p).browser.search("");
    idle(&mut p);
    // The first is 1920 x 1080 at 200 %, with room for the frame of the window.
    let sizes = [
        (960.0, 520.0),
        (1000.0, 700.0),
        (1366.0, 720.0),
        (1920.0, 1080.0),
    ];
    for (w, h) in sizes {
        p.set_size(vec2(w, h));
        idle(&mut p);
        let window = Rect::from_min_size(Default::default(), vec2(w, h));
        let who = "Maximiliana Bartholomea Featherstonehaugh-Cholmondeley. ";
        let who = p.get_by_label_contains(who).rect();
        let open = p.get_by_label("Open").rect();
        let table = p.get_by_label("Table").rect();
        for part in [who, open, table] {
            assert!(window.contains_rect(part), "{w}: {part:?}");
        }
        assert!(table.bottom() <= who.top() && who.bottom() <= open.top());
        // All of the name is painted.
        let painted = painted(&p, who.expand(12.0));
        for word in ["Maximiliana", "Bartholomea", "Cholmondeley"] {
            assert!(painted.contains(word), "{w}: {painted}");
        }
    }
}

#[test]
fn the_notice_lies_on_no_caption() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = patients(folder.path());
    app(&mut p).browser.search("Maria");
    idle(&mut p);
    let mut near = 0;
    for (h, wide) in [(600.0, 480..1100), (940.0, 1300..1500)] {
        for w in wide.step_by(20) {
            p.set_size(vec2(w as f32, h));
            idle(&mut p);
            let texts = p.output().shapes.iter().filter_map(|s| match &s.shape {
                eframe::egui::Shape::Text(t) if !t.galley.text().is_empty() => {
                    let seen = t.visual_bounding_rect().intersect(s.clip_rect);
                    Some((t.galley.text().to_owned(), seen))
                }
                _ => None,
            });
            let texts: Vec<(String, Rect)> = texts.collect();
            let is_notice = |t: &&(String, Rect)| t.0.contains("Not for diagnostic use");
            let notice = texts.iter().find(is_notice).expect("a notice").1;
            for (text, place) in texts.iter().filter(|t| !is_notice(t)) {
                let both = place.intersect(notice);
                let apart = both.width() < 0.5 || both.height() < 0.5;
                assert!(apart, "{w} x {h}: {text} {place} and {notice}");
                near += u32::from(text.ends_with("images") && place.right() > notice.left());
            }
        }
    }
    assert!(near > 0, "no window was narrow enough");
}
