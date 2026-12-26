use crate::browser::tests::idle;
use crate::browser::{Settings, View};
use crate::testing::*;
use eframe::egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use viewer_library::{StudyFilter, StudyRow};

fn five(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, 5, |data| {
        make_test_data::browser::make_persons(data)
    });
    app(&mut p).report = None;
    idle(&mut p);
    p
}

fn row(p: &mut Program, name: &str, id: &str) -> (u32, StudyRow) {
    let total = app(p).browser.total().unwrap();
    let mut rows = (0..total).map(|i| (i, app(p).browser.row(i).unwrap().clone()));
    rows.find(|(_, r)| r.patient_name == name && r.patient_id == id)
        .unwrap()
}

fn select(p: &mut Program, name: &str, id: &str) {
    let (index, row) = row(p, name, id);
    app(p).browser.select(index, row.id);
    idle(p);
}

fn ask(p: &mut Program) {
    app(p).browser.ask_persons();
    until(p, "the question", |a| a.browser.persons_read());
    p.run_steps(3);
}

fn click(p: &mut Program, role: Role, name: &str) {
    p.get_by_role_and_label(role, name).click();
    p.run_steps(3);
}

const YES: &str = "Treat as One Patient";
const SURE: &str = "I have compared them, and they are one patient";

fn enabled(p: &Program) -> bool {
    let button = p.get_by_role_and_label(Role::Button, YES);
    !button.accesskit_node().is_disabled()
}

#[test]
fn one_patient_only_after_the_user_has_compared() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = five(folder.path());
    app(&mut p).settings_mut().browser.view = View::Patients;
    idle(&mut p);
    // Whoever has a similar name is still somebody else.
    assert_eq!(app(&mut p).browser.total(), Some(5));
    select(&mut p, "Meier^Hanna", "EX-501");
    ask(&mut p);
    // The one of the same name was born on another day.
    assert!(p.query_by_label("Choose Meier, Hanna").is_none());
    assert!(!enabled(&p));
    assert!(p.query_by_label(SURE).is_none());
    click(&mut p, Role::CheckBox, "Choose Maier, Hanna");
    assert!(!enabled(&p));
    click(&mut p, Role::CheckBox, SURE);
    assert!(enabled(&p));
    // Another choice needs another answer.
    click(&mut p, Role::CheckBox, "Choose Meyer, Hanna");
    assert!(!enabled(&p));
    p.get_by_label("Not the same: ID.");
    click(&mut p, Role::CheckBox, SURE);
    click(&mut p, Role::Button, YES);
    until(&mut p, "one entry", |a| a.browser.total() == Some(3));
    idle(&mut p);

    // Each study is what its file says.
    app(&mut p).settings_mut().browser.view = View::Table;
    until(&mut p, "all studies", |a| a.browser.total() == Some(5));
    idle(&mut p);
    let meyer = row(&mut p, "Meyer^Hanna", "OLD-77").1;
    assert_eq!(meyer.other_spellings, 2);
    assert_eq!(row(&mut p, "Meier^Hanna", "EX-733").1.other_spellings, 0);
    select(&mut p, "Maier^Hanna", "EX-501");
    until(&mut p, "history", |a| a.browser.history_len() == 3);

    // And back again.
    select(&mut p, "Meyer^Hanna", "OLD-77");
    ask(&mut p);
    let all = p.get_all_by_role_and_label(Role::Button, "Separate");
    let first = all.into_iter().next().unwrap();
    first.click();
    p.run_steps(3);
    until(&mut p, "history", |a| a.browser.history_len() == 1);
    idle(&mut p);
    assert_eq!(row(&mut p, "Meyer^Hanna", "OLD-77").1.other_spellings, 0);
    assert_eq!(row(&mut p, "Meier^Hanna", "EX-501").1.other_spellings, 1);
}

#[test]
fn another_birth_date_is_said_and_nothing_is_done_without_an_answer() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = five(folder.path());
    select(&mut p, "Meier^Hanna", "EX-501");
    let (index, other) = row(&mut p, "Meier^Hanna", "EX-733");
    app(&mut p).browser.toggle(index, other.id);
    idle(&mut p);
    // As the user gets there.
    click(&mut p, Role::Button, "Actions");
    p.get_by_label("Same Patient under Another Name\u{2026}")
        .click();
    p.run_steps(2);
    until(&mut p, "the question", |a| a.browser.persons_read());
    p.run_steps(3);
    p.get_by_label("Not the same: birth date, ID.");
    assert!(!enabled(&p));
    click(&mut p, Role::Button, "Cancel");
    idle(&mut p);
    assert_eq!(row(&mut p, "Meier^Hanna", "EX-733").1.other_spellings, 0);
}

#[test]
fn names_that_sound_alike_are_found_when_the_user_wants_it() {
    assert!(!Settings::default().sounds_alike);
    let folder = tempfile::tempdir().unwrap();
    let mut p = five(folder.path());
    app(&mut p).browser.search("mayr");
    until(&mut p, "nobody", |a| a.browser.total() == Some(0));
    app(&mut p).settings_mut().browser.sounds_alike = true;
    until(&mut p, "all four", |a| a.browser.total() == Some(4));
    idle(&mut p);
    let said = p.query_all_by_label_contains("mayr or a name like it");
    assert!(said.count() > 0);
    // An album keeps it whatever the setting is later.
    app(&mut p).browser.save_filter_as_album();
    p.run_steps(3);
    app(&mut p).browser.close_dialog();
    app(&mut p).settings_mut().browser.sounds_alike = false;
    until(&mut p, "nobody", |a| a.browser.total() == Some(0));
    let filter = StudyFilter {
        text: "mayr".into(),
        sounds_alike: true,
        ..StudyFilter::default()
    };
    let library = app(&mut p).library().unwrap().clone();
    let album = library.create_smart_album("Mayr", &filter);
    app(&mut p).browser.show_album(Some(album.unwrap()));
    app(&mut p).browser.clear_filters();
    until(&mut p, "the album", |a| a.browser.total() == Some(4));
}

#[test]
fn comments_follow_the_settings() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = five(folder.path());
    let mut new = app(&mut p).settings_mut().clone();
    new.browser.comments.fields = vec!["0018,0015".into(), "0008,1010".into()];
    app(&mut p).change_settings(new);
    let more = folder.path().join("more");
    make_test_data::browser::make_some(&more, 1).unwrap();
    // Nothing of before is changed.
    let again = folder.path().join("data");
    app(&mut p).import(vec![again, more]);
    until(&mut p, "the import", |a| a.report.is_some());
    idle(&mut p);
    let old = row(&mut p, "Berger^Otto", "EX-120").1;
    assert_eq!(old.comment, "");
    let library = app(&mut p).library().unwrap().clone();
    library.delete_studies(&[old.id]).unwrap();
    app(&mut p).report = None;
    let again = folder.path().join("data");
    app(&mut p).import(vec![again]);
    until(&mut p, "the import", |a| a.report.is_some());
    idle(&mut p);
    let new = row(&mut p, "Berger^Otto", "EX-120").1;
    assert_eq!(new.comment, "SPINE / ROOM 2");
}
