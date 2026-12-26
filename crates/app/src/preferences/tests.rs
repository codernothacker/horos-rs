use super::*;
use crate::app::App;
use crate::browser::View;
use crate::settings::file::write;
use crate::testing::*;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use viewer_pacs::Secret;

fn shown(p: &mut Program) {
    app(p).preferences.show();
    p.run_steps(3);
}

/// The control of a line, and not its name.
fn click(p: &mut Program, role: Role, name: &str) {
    p.get_by_role_and_label(role, name).click();
    p.run_steps(3);
}

fn note(p: &mut Program) -> String {
    let settled = |a: &App| {
        let shown = a.preferences.shown.as_ref().unwrap();
        !matches!(shown.stage, Stage::Waiting)
    };
    until(p, "an answer", settled);
    p.run_steps(2);
    match app(p).preferences.note() {
        Some(Ok(text) | Err(text)) => text.clone(),
        None => String::new(),
    }
}

/// What the file of the library says, once it does.
fn on_disk(p: &mut Program, wanted: impl Fn(&Settings) -> bool) {
    let folder = app(p).folder().to_owned();
    until(p, "the settings are saved", |_| {
        wanted(&Settings::load(&folder))
    });
}

#[test]
fn words_find_settings() {
    let found = |words: &str| -> Vec<&str> {
        let found = ENTRIES.iter().filter(|e| e.is_found(words));
        found.map(|e| e.name).collect()
    };
    assert_eq!(found("hotkeys"), ["Keyboard shortcuts"]);
    assert_eq!(found("AE title"), ["Film printers", "Nodes and listener"]);
    assert_eq!(found("magnifier SIZE"), ["Size of the magnifying glass"]);
    assert_eq!(found("autoclean").len(), 4);
    assert_eq!(found("plug-in"), ["Plug-ins"]);
    assert!(found("something else").is_empty());
    // Each name is there once in its section, as the names are how people talk about them.
    for (i, a) in ENTRIES.iter().enumerate() {
        let twice = ENTRIES[..i]
            .iter()
            .any(|b| (b.name, b.section) == (a.name, a.section));
        assert!(!twice, "{}", a.name);
    }
}

#[test]
fn a_change_is_used_and_saved_and_goes_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    p.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    p.run_steps(3);
    assert!(app(&mut p).preferences.is_shown());

    click(&mut p, Role::CheckBox, "Always show the menu bar");
    assert!(app(&mut p).settings_mut().program.menu_bar);
    on_disk(&mut p, |s| s.program.menu_bar);

    app(&mut p).preferences.search("begins with");
    p.run_steps(3);
    assert!(p.query_by_label("Always show the menu bar").is_none());
    app(&mut p).preferences.search("menu bar");
    p.run_steps(3);
    p.get_by_label("As usual: off").click();
    p.run_steps(3);
    assert!(!app(&mut p).settings_mut().program.menu_bar);
    on_disk(&mut p, |s| !s.program.menu_bar);
    assert!(p.query_by_label("As usual: off").is_none());

    // The first Escape ends the search, the second one closes.
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(app(&mut p).preferences.is_shown());
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(!app(&mut p).preferences.is_shown());
}

#[test]
fn every_section_is_drawn_and_pages_open() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    for section in Section::ALL {
        app(&mut p).preferences.turn_to(section);
        p.run_steps(3);
        let first = ENTRIES.iter().find(|e| e.section == section).unwrap();
        assert!(
            p.query_all_by_label(first.name).next().is_some(),
            "{}",
            first.name
        );
    }
    let before = app(&mut p).settings_mut().clone();
    for entry in ENTRIES {
        if let What::Page(page) = entry.what {
            shown(&mut p);
            app(&mut p).preferences.search(entry.name);
            p.run_steps(3);
            click(&mut p, Role::Button, entry.name);
            assert!(!app(&mut p).preferences.is_shown());
            if page == Page::Databases {
                assert!(app(&mut p).databases.is_shown());
                p.key_press(Key::Escape);
            }
            p.run_steps(3);
        }
    }
    // To look at them changes nothing.
    assert_eq!(app(&mut p).settings_mut(), &before);
}

#[test]
fn a_file_is_shown_before_it_is_used_and_can_be_taken_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).settings_mut().control.token =
        Secret::new("another-token-0123456789-0123456789-012345").unwrap();
    let before = app(&mut p).settings_mut().clone();
    let mut other = before.clone();
    (other.print.rows, other.viewer.smooth) = (3, false);
    other.browser.view = match before.browser.view {
        View::Table => View::Patients,
        View::Patients => View::Table,
    };
    other.browser.panes.lower = 200.0;
    let file = folder.path().join("from elsewhere.json");
    std::fs::write(&file, write(&other).unwrap()).unwrap();

    shown(&mut p);
    let load = |p: &mut Program| {
        app(p).load_settings(file.clone());
        until(p, "the question", |a| a.preferences.asks());
        p.run_steps(3);
    };
    load(&mut p);
    p.get_by_label("Printing, Images in a column: 3 instead of 5");
    p.get_by_label("Images, Smooth pixels: off instead of on");
    assert_eq!(app(&mut p).settings_mut(), &before);
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert_eq!(app(&mut p).settings_mut(), &before);

    load(&mut p);
    p.get_by_label("Toolbars, columns and sizes").click();
    p.run_steps(3);
    p.get_by_label("Load").click();
    p.run_steps(3);
    let mut wanted = other.clone();
    wanted.browser.panes = before.browser.panes;
    assert_eq!(app(&mut p).settings_mut(), &wanted);
    on_disk(&mut p, |s| s.print.rows == 3);

    p.get_by_label("Undo").click();
    p.run_steps(3);
    assert_eq!(app(&mut p).settings_mut(), &before);
    on_disk(&mut p, |s| s.print.rows == 5);

    std::fs::write(&file, "{").unwrap();
    app(&mut p).load_settings(file.clone());
    assert!(note(&mut p).ends_with("Nothing was changed."));
    assert_eq!(app(&mut p).settings_mut(), &before);
}

#[test]
fn the_file_of_the_dialog_can_be_loaded_again() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).settings_mut().print.rows = 7;
    shown(&mut p);
    // Nobody chose a file.
    app(&mut p).preferences.dialog = |_, _, answer| {
        answer(None);
        Ok(())
    };
    p.get_by_label("Save to a file\u{2026}").click();
    p.run_steps(3);
    assert_eq!(note(&mut p), "");
    let file = folder.path().join("mine.json");
    app(&mut p).save_settings_to(file.clone());
    assert!(note(&mut p).starts_with("Saved as \"mine.json\"."));
    app(&mut p).load_settings(file);
    assert_eq!(note(&mut p), "\"mine.json\" has the same settings as now.");
}

#[test]
fn reset_asks_and_leaves_what_belongs_to_the_network() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let s = app(&mut p).settings_mut();
    s.control.token = Secret::new("another-token-0123456789-0123456789-012345").unwrap();
    s.control.links = true;
    s.pacs.on_demand = vec![3];
    s.report.template = Some("a.docx".into());
    s.print.dicom = Some("Ward".into());
    s.print.rows = 7;
    s.viewer.filters = vec![viewer_engine::Kernel::sharpen()];
    let before = s.clone();
    shown(&mut p);
    p.get_by_label("Reset\u{2026}").click();
    p.run_steps(3);
    assert_eq!(app(&mut p).settings_mut(), &before);
    p.get_by_label("Reset").click();
    p.run_steps(3);
    let mut wanted = before;
    // Only what is chosen; own filters are not, before the user says so.
    wanted.print.rows = 5;
    let mut now = app(&mut p).settings_mut().clone();
    // The tests begin with the table.
    now.browser.view = wanted.browser.view;
    assert_eq!(now, wanted);
}

#[test]
fn fields_for_comments_are_chosen_and_typed() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    app(&mut p).preferences.search("comments of these fields");
    p.run_steps(3);
    let fields = |p: &mut Program| app(p).settings_mut().browser.comments.fields.clone();
    let typed = |p: &mut Program, text: &str| {
        let hint = "Another one, as 0018,0015";
        p.get_by(|n| n.placeholder() == Some(hint)).focus();
        p.step();
        p.get_by(|n| n.placeholder() == Some(hint)).type_text(text);
        p.step();
        p.key_press(egui::Key::Enter);
        p.run_steps(3);
    };
    typed(&mut p, "(0018,0015)");
    assert_eq!(fields(&mut p), ["0018,0015"]);
    // Of the file and not of what it is about, or no field at all.
    typed(&mut p, "0002,0016");
    assert_eq!(fields(&mut p), ["0018,0015"]);
}

/// Three settings that somebody who comes from Horos would have to look for.
#[test]
fn pet_begins_as_in_horos_with_one_button() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).settings_mut().viewer.pet.from = 2.0;
    let to = app(&mut p).settings_mut().viewer.pet.to;
    shown(&mut p);
    app(&mut p).preferences.search("PET horos");
    p.run_steps(3);
    // The control has the name of its line.
    let name = "Colours, window and opacity of PET";
    click(&mut p, Role::Button, name);
    let pet = app(&mut p).settings_mut().viewer.pet.clone();
    assert!(pet.is_as_in_horos());
    assert_eq!(
        (&*pet.alone, &*pet.opacity),
        ("Inverted grey", "Logarithmic Table")
    );
    assert_eq!((pet.fixed_minimum, pet.from, pet.to), (true, 0.0, to));
    // Nothing is left to do.
    use egui_kittest::kittest::NodeT;
    let button = p.get_by_role_and_label(Role::Button, name);
    assert!(button.accesskit_node().is_disabled());
}
