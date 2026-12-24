//! The tab with a made-up database of Horos, see `examples/make_test_data/migrate.rs`.

use super::*;
use crate::app::App;
use crate::testing::make_test_data::migrate::{horos, make};
use crate::testing::{Program, app, until, view, with_data};
use crate::viewer::StudyView;
use eframe::egui::Key;
use egui_kittest::kittest::Queryable;
use std::fs;
use viewer_library::{StudyId, StudyQuery};
use viewer_migrate::AlbumOutcome;

fn program(folder: &Path) -> Program {
    let mut p = with_data(folder, 1, make);
    app(&mut p).report = None;
    p
}

fn tab(a: &App) -> &Migrate {
    &a.features.migrate
}

fn with<R>(p: &mut Program, work: impl FnOnce(&mut Migrate, &mut FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| work(&mut f.migrate, cx));
    done.expect("the library is open")
}

fn click(p: &mut Program, name: &str) {
    if name == "File" {
        crate::testing::show_menu_bar(p);
    }
    p.get_by_label(name).click();
    p.run_steps(3);
}

fn open(p: &mut Program) {
    app(p).request(Request::To(Kind::Migrate, Command::Open));
    p.run_steps(3);
}

/// As far as the preview.
fn look(p: &mut Program, folder: &Path) {
    let folder = folder.to_owned();
    with(p, |m, cx| m.picked(Purpose::Horos, folder, cx));
    until(p, "question", |a| matches!(tab(a).state, State::InUse(_)));
    click(p, "Horos is closed, go on");
    until(p, "preview", |a| matches!(tab(a).state, State::Ready(_)));
}

fn done(a: &App) -> Option<&Arc<Outcome>> {
    match &tab(a).state {
        State::Done(outcome) => Some(outcome),
        _ => None,
    }
}

fn study(p: &mut Program, patient: &str) -> StudyId {
    let library = app(p).library().unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.iter().find(|r| r.patient_id == patient).unwrap().id
}

fn contents(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let entries = fs::read_dir(folder).unwrap().map(|e| e.unwrap().path());
    let of = |p: PathBuf| match p.is_dir() {
        true => contents(&p),
        false => vec![(p.clone(), fs::read(p).unwrap())],
    };
    let mut all: Vec<_> = entries.flat_map(of).collect();
    all.sort();
    all
}

#[test]
fn a_database_is_taken_over_from_the_menu_to_the_report() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let base = horos(&folder.path().join("data"));
    let before = contents(&base);
    click(&mut p, "File");
    click(&mut p, "Take over a Horos database…");
    p.get_by_label_contains("The Horos folder is only read. Nothing in it is changed");
    // The dialog of the system, answered with the folder around the one that is meant.
    app(&mut p).features.migrate.dialog = |_, purpose, post| {
        assert_eq!(purpose, Purpose::Horos);
        post.send(Answer::Picked(purpose, None));
        Ok(())
    };
    click(&mut p, "Choose the Horos folder…");
    until(&mut p, "nothing", |a| tab(a).settled());
    assert!(matches!(tab(app(&mut p)).state, State::Choose));

    look(&mut p, base.parent().unwrap());
    p.get_by_label_contains("The Horos folder is only read. Nothing in it is changed");
    p.get_by_label_contains("Missing in the Horos folder, 1");
    p.get_by_label_contains("Reviewed, 1, Smart album with the same rule");
    p.get_by_label_contains("Just Added, 0, No album, only its rule is kept");
    let library = app(&mut p).library().unwrap().clone();
    assert_eq!(library.studies(&StudyQuery::default()).unwrap().total, 1);

    click(&mut p, "Take over");
    until(&mut p, "import", |a| done(a).is_some());
    until(&mut p, "list", |a| a.browser.total() == Some(6));
    let outcome = Arc::clone(done(app(&mut p)).unwrap());
    let r = &outcome.report;
    assert!(r.adds_up() && r.source_unchanged);
    assert_eq!((r.files.imported, r.files.duplicates), (91, 8));
    assert!(matches!(r.albums[0].outcome, AlbumOutcome::Album(_)));
    p.get_by_label_contains("Taken over, but not all of it");
    p.get_by_label_contains("Missing file");
    p.run_steps(3);
    let rule = "(dateAdded >= $NSDATE_LASTHOUR)";
    until(&mut p, "rules", |a| {
        tab(a).rules.iter().any(|r| r.1 == rule)
    });
    assert!(before == contents(&base));

    // The report is asked for twice, because it names patients.
    click(&mut p, "Save the report…");
    p.get_by_label_contains("The report names patients");
    app(&mut p).features.migrate.dialog = |_, purpose, post| {
        assert_eq!(purpose, Purpose::Report);
        post.send(Answer::Picked(purpose, None));
        Ok(())
    };
    click(&mut p, "Save it all the same…");
    until(&mut p, "nothing", |a| tab(a).settled());
    for (path, fine) in [
        (folder.path().join("report.txt"), true),
        (base.join("report.txt"), false),
        (base.join("REPORTS/report.txt"), false),
    ] {
        let to = path.clone();
        with(&mut p, |m, cx| m.picked(Purpose::Report, to, cx));
        until(&mut p, "report", |a| tab(a).settled());
        let saved = tab(app(&mut p)).saved.as_ref().unwrap();
        assert_eq!(saved.is_ok(), fine);
        assert_eq!(path.exists(), fine);
    }
    let text = fs::read_to_string(folder.path().join("report.txt")).unwrap();
    for part in ["Teaching", "81.dcm", rule, "New in the library: 91"] {
        assert!(text.contains(part), "{part}");
    }

    // Again: nothing is new, and nothing is there twice.
    click(&mut p, "Take over another folder…");
    look(&mut p, &base);
    click(&mut p, "Take over");
    until(&mut p, "import", |a| done(a).is_some());
    let r = &done(app(&mut p)).unwrap().report;
    assert_eq!((r.files.imported, r.files.duplicates), (0, 99));
    assert_eq!(library.studies(&StudyQuery::default()).unwrap().total, 6);
}

#[test]
fn notes_and_attachments_are_shown_and_copied() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    open(&mut p);
    look(&mut p, &horos(&folder.path().join("data")));
    click(&mut p, "Take over");
    until(&mut p, "import", |a| done(a).is_some());
    app(&mut p).request(Request::Close(TAB));
    until(&mut p, "list", |a| a.browser.total() == Some(6));
    p.run_steps(3);
    p.get_by_label_contains("EX-9002").click();
    p.step();
    until(&mut p, "series", |a| a.browser.preview().is_some());
    assert!(app(&mut p).browser.papers().is_none());
    p.get_by_label_contains("EX-9001").click();
    p.step();
    until(&mut p, "papers", |a| a.browser.papers().is_some());
    click(&mut p, "2 notes, 1 attachment");
    p.get_by_label("Second comment in Horos");
    p.get_by_label("Report Two.rtf");
    p.get_by_label("Open");
    p.get_by_label("Save a copy…");
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(!app(&mut p).browser.asks());

    let one = study(&mut p, "EX-9001");
    let library = app(&mut p).library().unwrap().clone();
    let id = library.attachments(one).unwrap()[0].id;
    let copy = folder.path().join("copy.rtf");
    crate::browser::copy_to(&library, id, &copy).unwrap();
    assert!(fs::read(&copy).unwrap().starts_with(b"{\\rtf1"));
    let inside = library.root().join("copy.rtf");
    assert!(crate::browser::copy_to(&library, id, &inside).is_err());
    assert!(!inside.exists());
    // What came today is not proposed for deletion, however old it was in Horos.
    let row = library.study(one).unwrap().unwrap();
    assert!(row.date_added < row.date_arrived);
}

#[test]
fn wrong_folders_and_stopped_work_leave_the_page_usable() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    open(&mut p);
    let wrong = folder.path().join("data");
    with(&mut p, |m, cx| m.picked(Purpose::Horos, wrong, cx));
    until(&mut p, "answer", |a| tab(a).settled());
    p.get_by_label_contains("the folder holds no Horos database");

    // Not the library itself.
    let own = folder.path().join("library");
    let base = horos(&folder.path().join("data"));
    fs::write(own.join("Database.sql"), "x").unwrap();
    with(&mut p, |m, cx| m.picked(Purpose::Horos, own, cx));
    until(&mut p, "answer", |a| tab(a).settled());
    p.get_by_label_contains("in the same folder");

    // The user says no.
    let again = base.clone();
    with(&mut p, |m, cx| m.picked(Purpose::Horos, again, cx));
    until(&mut p, "question", |a| {
        matches!(tab(a).state, State::InUse(_))
    });
    click(&mut p, "Cancel");
    assert!(matches!(tab(app(&mut p)).state, State::Choose));

    // Stopped at once, then done to the end.
    look(&mut p, &base);
    with(&mut p, |m, cx| {
        m.start(cx);
        m.cancel();
    });
    until(&mut p, "end", |a| tab(a).settled());
    app(&mut p).features.migrate.again();
    look(&mut p, &base);

    // The database has changed since it was looked at.
    fs::write(base.join("Database.sql-wal"), "x").unwrap();
    click(&mut p, "Take over");
    until(&mut p, "answer", |a| tab(a).settled());
    p.get_by_label_contains("has changed since it was looked at");
    fs::remove_file(base.join("Database.sql-wal")).unwrap();

    look(&mut p, &base);
    click(&mut p, "Take over");
    // The tab is closed meanwhile and comes back with the result.
    app(&mut p).request(Request::Close(TAB));
    until(&mut p, "import", |a| done(a).is_some());
    p.run_steps(3);
    p.get_by_label_contains("Taken over, but not all of it");
    let library = app(&mut p).library().unwrap();
    assert_eq!(library.studies(&StudyQuery::default()).unwrap().total, 6);
}

#[test]
fn an_open_study_shows_what_was_taken_over() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let base = horos(&folder.path().join("data"));
    // Three images of the second study are there already, and it is open.
    let some = [17, 19, 20].map(|n| base.join(format!("DATABASE.noindex/10000/{n}.dcm")));
    app(&mut p).open_paths(some.to_vec());
    until(&mut p, "study", |a| view(a).is_some_and(StudyView::settled));
    let images = |a: &App| {
        let content = view(a).unwrap().active().unwrap();
        content.key_images.images().count()
    };
    assert_eq!(images(app(&mut p)), 3);
    let (id, study) = view(app(&mut p)).map(|v| (v.id, v.study)).unwrap();
    let v = app(&mut p).view_mut(id).unwrap();
    v.apply(viewer_engine::Command::GoTo(1));
    open(&mut p);
    look(&mut p, &base);
    click(&mut p, "Take over");
    until(&mut p, "import", |a| done(a).is_some());
    // It is behind the tab of the import.
    until(&mut p, "the rest", |a| images(a) == 8);
    let v = view(app(&mut p)).unwrap();
    assert_eq!((v.id, v.study), (id, study));
    // The third image is still the one on the screen.
    assert_eq!(v.active().unwrap().viewport.state().frame, 2);
}
