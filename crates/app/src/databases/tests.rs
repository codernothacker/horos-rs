//! From one database to another, with everything that works for one of them.

use super::*;
use crate::app::App;
use crate::browser::Request;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::collections::BTreeMap;
use std::net::{TcpListener, TcpStream};
use std::time::Instant;
use viewer_library::{ImportOptions, StudyQuery};
use viewer_pacs::{NodeConfig, PacsService, Schedule};
use viewer_web::{AccountConfig, WebServer};

fn all_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut open = vec![root.to_owned()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => open.push(path),
                false => drop(found.insert(path.clone(), std::fs::read(path).unwrap())),
            }
        }
    }
    found
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn answers(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

fn images(library: &Library) -> u32 {
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.iter().map(|r| r.image_count).sum()
}

/// Somebody may still be ending work for it.
fn open_again(root: &Path) -> Library {
    Library::open_within(root, Duration::from_secs(20)).unwrap()
}

/// A new database that nobody has open.
fn empty(root: &Path) -> PathBuf {
    drop(Library::open(root).unwrap());
    let table = r#"{"browser":{"view":"table"}}"#;
    std::fs::write(root.join("viewer-settings.json"), table).unwrap();
    root.into()
}

fn ask_for(p: &mut Program, folder: &Path) {
    let request = Request::Databases(Some(folder.into()));
    app(p).browser_request(request);
    until(p, "an answer", |a| a.databases.is_settled());
    p.run_steps(3);
}

/// Through the window, as a user does.
fn change(p: &mut Program, folder: &Path) {
    ask_for(p, folder);
    assert_eq!(app(p).databases.trouble(), None);
    p.get_by_label("Open it").click();
    p.run_steps(2);
    let wanted = plain(folder);
    until(p, "the other database", |a| {
        a.library_open() && plain(a.folder()) == wanted
    });
}

fn refused(p: &mut Program, folder: &Path, why: &str) {
    let before = plain(app(p).folder());
    let studies = app(p).browser.total();
    ask_for(p, folder);
    let trouble = app(p).databases.trouble().unwrap_or("nothing").to_owned();
    assert!(trouble.contains(why), "{trouble}");
    p.get_by_label_contains(why);
    p.get_by_label("Close").click();
    p.run_steps(2);
    assert!(app(p).library_open() && plain(app(p).folder()) == before);
    assert_eq!(app(p).browser.total(), studies);
}

#[test]
fn a_removed_database_keeps_its_files() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("deeper/list.json");
    assert_eq!(List::load(&file), Ok(List::default()));
    let database = empty(&folder.path().join("Second"));
    let before = all_files(&database);

    let mut list = List::default();
    list.add(&database);
    list.add(&database);
    list.known[0].name = " Teaching ".into();
    list.last = Some(database.clone());
    list.save(&file).unwrap();
    let mut list = List::load(&file).unwrap();
    assert_eq!(list.known.len(), 1);
    assert_eq!(list.name(&database), "Teaching");
    assert_eq!(list.name(&folder.path().join("Third")), "Third");
    list.remove(&database);
    assert_eq!(list, List::default());
    assert_eq!(all_files(&database), before);
}

#[test]
fn a_damaged_list_is_kept_and_told_once() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("list.json");
    let damaged = r#"{"known":[{"folder":"/somewhere/Studies","name":"Ward"},{"fol"#;
    // An older one is not written over either.
    std::fs::write(folder.path().join("list-damaged-1.json"), "older").unwrap();
    std::fs::write(&file, damaged).unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).databases.use_file(Some(file.clone()), None);
    p.run_steps(3);
    p.get_by_label_contains("The list of databases was damaged");
    p.get_by_label_contains("list-damaged-2.json");
    let kept = folder.path().join("list-damaged-2.json");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), damaged);
    p.get_by_label("Close").click();
    p.run_steps(2);

    let other = empty(&folder.path().join("Second"));
    app(&mut p).add_database(other.clone());
    until(&mut p, "a look", |a| a.databases.is_settled());
    p.run_steps(2);
    assert_eq!(app(&mut p).databases.trouble(), None);
    assert!(List::load(&file).unwrap().at(&plain(&other)).is_some());
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), damaged);
    assert_eq!(
        std::fs::read_to_string(folder.path().join("list-damaged-1.json")).unwrap(),
        "older"
    );

    // What cannot be read at all is not written over: here a folder in its place.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(List::load(&file), Err(Fault::Unreadable));
    app(&mut p).databases.use_file(Some(file.clone()), None);
    p.run_steps(3);
    p.get_by_label_contains("cannot be read");
    app(&mut p).databases.save();
    assert!(file.is_dir());
}

/// Also when the list was right once: a letter can be another drive now.
#[cfg(windows)]
#[test]
fn a_folder_on_another_computer_is_refused_everywhere() {
    let folder = Path::new(r"\\127.0.0.1\share\Library");
    let refused = |text: Option<String>| text.unwrap().contains("another computer");
    assert!(refused(look_at(folder).err()));
    assert!(refused(refusal(folder)));
    assert!(refused(take(folder, None).err()));
}

#[test]
fn what_a_chosen_folder_is() {
    let folder = tempfile::tempdir().unwrap();
    let of = |name: &str| folder.path().join(name);
    let database = empty(&of("database"));
    std::fs::create_dir_all(database.join("images")).unwrap();
    assert_eq!(look_at(&database), Ok(Place::Database));
    assert!(
        look_at(&database.join("images"))
            .unwrap_err()
            .contains("part of a database")
    );
    std::fs::create_dir(of("new")).unwrap();
    std::fs::write(of("new/.DS_Store"), "").unwrap();
    assert_eq!(look_at(&of("new")), Ok(Place::Empty));
    std::fs::create_dir(of("letters")).unwrap();
    std::fs::write(of("letters/a.txt"), "a").unwrap();
    assert!(look_at(&of("letters")).unwrap_err().contains("other files"));
    std::fs::create_dir(of("horos")).unwrap();
    std::fs::write(of("horos/Database.sql"), "a").unwrap();
    assert!(look_at(&of("horos")).unwrap_err().contains("Take over"));
    assert!(look_at(&of("nowhere")).is_err());
    // Its database is lost, but not its images.
    std::fs::remove_file(database.join("library.sqlite")).unwrap();
    assert_eq!(look_at(&database), Ok(Place::Database));
}

#[test]
fn names_of_windows_that_nobody_can_read_are_made_short() {
    let short = |p: &str| without_prefix(p.into()).to_string_lossy().into_owned();
    assert_eq!(short(r"\\?\D:\Studies"), r"D:\Studies");
    for same in [r"\\?\UNC\server\share", r"\\?\Volume{1}\a", r"D:\a", "/a"] {
        assert_eq!(short(same), same);
    }
}

#[test]
fn a_database_that_cannot_be_opened_leaves_the_current_one() {
    let folder = tempfile::tempdir().unwrap();
    let of = |name: &str| folder.path().join(name);
    let mut p = with_studies(folder.path());

    refused(&mut p, &of("drive/Studies"), "connect that");
    assert!(!of("drive").exists());

    let used = Library::open(of("used")).unwrap();
    refused(&mut p, &of("used"), "Another copy of the viewer");
    drop(used);

    let newer = empty(&of("newer"));
    let db = rusqlite::Connection::open(newer.join("library.sqlite")).unwrap();
    db.pragma_update(None, "user_version", 9999).unwrap();
    drop(db);
    let before = std::fs::read(newer.join("library.sqlite")).unwrap();
    refused(&mut p, &newer, "newer version");
    assert_eq!(std::fs::read(newer.join("library.sqlite")).unwrap(), before);

    // The one that was opened to ask about it is given back when the user says no.
    let other = empty(&of("other"));
    ask_for(&mut p, &other);
    assert!(app(&mut p).databases.asks());
    assert!(matches!(Library::open(&other), Err(Error::InUse)));
    p.get_by_label("Cancel").click();
    p.run_steps(2);
    drop(open_again(&other));
    assert_eq!(app(&mut p).browser.total(), Some(3));
}

/// The drive with the database that was open last is not connected when the program starts.
#[test]
fn a_start_without_the_last_database_makes_nothing_and_offers_the_others() {
    let folder = tempfile::tempdir().unwrap();
    let gone = folder.path().join("drive/Studies");
    let (last, other) = (gone.clone(), empty(&folder.path().join("other")));
    let mut p: Program = egui_kittest::Harness::builder()
        .with_size([1200.0, 800.0])
        .build_ui_state(
            move |ui, whole: &mut Option<App>| {
                let app = whole.get_or_insert_with(|| {
                    let mut app = App::make(ui.ctx(), last.clone(), Vec::new()).unwrap();
                    app.listed = true;
                    app.open_library();
                    app
                });
                app.logic(ui.ctx());
                if app.can_change()
                    && let Some(old) = whole.take()
                {
                    *whole = Some(old.change(ui.ctx()).unwrap());
                }
                whole.as_mut().unwrap().ui(ui);
            },
            None,
        );
    let started = Instant::now();
    while app(&mut p).library_error().is_none() {
        assert!(started.elapsed() < Duration::from_secs(20));
        p.step();
    }
    p.run_steps(2);
    assert!(
        app(&mut p)
            .library_error()
            .unwrap()
            .contains("connect that")
    );
    assert!(!folder.path().join("drive").exists());
    p.get_by_label("Other databases\u{2026}").click();
    p.run_steps(3);
    p.get_by_label("Add a database\u{2026}");
    let tasks = crate::tasks::Tasks::new(&p.ctx).unwrap();
    app(&mut p).databases.open(other.clone(), None, &tasks);
    while !app(&mut p).databases.asks() {
        assert!(started.elapsed() < Duration::from_secs(40));
        p.step();
    }
    p.run_steps(3);
    p.get_by_label("Open it").click();
    p.run_steps(2);
    let wanted = plain(&other);
    while !app(&mut p).library_open() {
        assert!(started.elapsed() < Duration::from_secs(60));
        p.step();
    }
    assert_eq!(plain(app(&mut p).folder()), wanted);
    assert!(!folder.path().join("drive").exists());
}

/// What a database has on for others: a listener, a web server, and calls of programs.
struct Served {
    dicom: u16,
    web: u16,
    calls: u16,
}

impl Served {
    fn new() -> Self {
        Self {
            dicom: free_port(),
            web: free_port(),
            calls: free_port(),
        }
    }

    fn switch_on(&self, root: &Path) {
        let library = Library::open(root).unwrap();
        let service = PacsService::open(library.clone()).unwrap();
        let mut settings = service.settings();
        settings.ae_title = "VIEWER".into();
        settings.listener.enabled = true;
        settings.listener.port = self.dicom;
        service.set_settings(&settings).unwrap();
        service.shutdown();
        let web = WebServer::open(library.clone()).unwrap();
        let account = AccountConfig {
            name: "ward".into(),
            albums: None,
            files: false,
            ..AccountConfig::default()
        };
        web.add_account(&account, "seven quiet lamps").unwrap();
        let mut settings = web.settings();
        (settings.enabled, settings.port) = (true, self.web);
        web.set_settings(&settings).unwrap();
        web.shutdown();
        let mut settings = Settings::load(library.root());
        (settings.control.calls, settings.control.port) = (true, self.calls);
        settings.control.token = viewer_pacs::Secret::new(&"a".repeat(40)).unwrap();
        settings.browser.view = crate::browser::View::Table;
        settings.save(library.root()).unwrap();
    }

    fn all(&self) -> [bool; 3] {
        [self.dicom, self.web, self.calls].map(answers)
    }
}

/// Another computer with the five made-up studies of an archive.
struct Sender {
    service: PacsService,
    library: Library,
    folder: tempfile::TempDir,
}

impl Sender {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let library = Library::open(folder.path().join("library")).unwrap();
        let data = folder.path().join("data");
        std::fs::create_dir(&data).unwrap();
        for (name, bytes) in make_test_data::pacs::archive() {
            std::fs::write(data.join(name), bytes).unwrap();
        }
        let import = library.import(vec![data], ImportOptions::default());
        import.unwrap().wait();
        let service = PacsService::open(library.clone()).unwrap();
        Self {
            service,
            library,
            folder,
        }
    }

    fn send_all(&self, port: u16) {
        let config = NodeConfig::new("viewer", "127.0.0.1", port, "VIEWER");
        let to = self.service.add_node(&config).unwrap();
        for row in self.library.studies(&StudyQuery::default()).unwrap().rows {
            self.service.send_study(row.id, to, Schedule::Now).unwrap();
        }
    }
}

#[test]
fn what_works_for_one_database_never_writes_into_another() {
    let folder = tempfile::tempdir().unwrap();
    let first = empty(&folder.path().join("library"));
    let second = empty(&folder.path().join("Second"));
    let served = Served::new();
    served.switch_on(&first);
    let mut p = with_studies(folder.path());
    let started = Instant::now();
    while served.all() != [true; 3] {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?}",
            served.all()
        );
        p.step();
    }

    // An import that has just begun, and the listener has images on their way.
    let sender = Sender::new();
    sender.send_all(served.dicom);
    let more = folder.path().join("more");
    make_test_data::base::make(&more, 200).unwrap();
    app(&mut p).import(vec![more]);
    p.step();
    ask_for(&mut p, &second);
    for line in [
        "The DICOM listener",
        "The web server",
        "Calls of other programs",
    ] {
        p.get_by_label_contains(line);
    }
    p.get_by_label("Open it").click();
    p.run_steps(2);
    let wanted = plain(&second);
    until(&mut p, "the second one", |a| {
        a.library_open() && plain(a.folder()) == wanted
    });
    assert_eq!(served.all(), [false; 3]);
    let there = app(&mut p).library().unwrap().clone();
    assert_eq!(images(&there), 0);

    // Nobody else has the first one now, and all that was taken in is complete.
    let old = open_again(&first);
    let had = images(&old);
    assert!(had >= 64, "{had}");
    assert!(old.loss().is_none());
    // What arrives late goes nowhere: also the images that the sender tries again.
    p.run_steps(20);
    assert_eq!((images(&old), images(&there)), (had, 0));
    drop(old);
    drop(there);

    // The same port in the second one is its own.
    let of_second = Served::new();
    let dicom = served.dicom;
    change(&mut p, &first);
    let started = Instant::now();
    while served.all() != [true; 3] {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?}",
            served.all()
        );
        p.step();
    }
    Served { dicom, ..of_second }.switch_on(&second);
    change(&mut p, &second);
    until(&mut p, "listener", |_| answers(dicom));
    let before = images(&open_again(&first));
    let again = Sender::new();
    again.send_all(dicom);
    until(&mut p, "received", |a| {
        a.browser.total().is_some_and(|n| n >= 3)
    });
    let all = images(&again.library);
    let there = app(&mut p).library().unwrap().clone();
    let started = Instant::now();
    while images(&there) < all {
        assert!(started.elapsed() < Duration::from_secs(60));
        p.step();
    }
    assert_eq!(images(&open_again(&first)), before);
    drop(there);
    again.service.shutdown();
    sender.service.shutdown();
    drop((again.folder, sender.folder));
}

#[test]
fn rois_are_saved_in_the_database_that_they_belong_to() {
    let folder = tempfile::tempdir().unwrap();
    let second = empty(&folder.path().join("Second"));
    let mut p = crate::roi::tests::program(folder.path());
    crate::roi::tests::take(&mut p, egui::Key::L);
    crate::roi::tests::pull(&mut p, &[(30.0, 50.0), (70.0, 50.0)]);
    let first = app(&mut p).folder().to_owned();
    let files = |library: &Library| {
        let study = library.studies(&StudyQuery::default()).unwrap().rows[0].id;
        library.study_files(study).unwrap().len()
    };
    let before = files(app(&mut p).library().unwrap());
    ask_for(&mut p, &second);
    p.get_by_label_contains("1 open study: ROIs are saved first");
    p.get_by_label("Open it").click();
    p.run_steps(2);
    let wanted = plain(&second);
    until(&mut p, "the second one", |a| {
        a.library_open() && plain(a.folder()) == wanted
    });
    // The pages of the first one are gone.
    assert!(view(app(&mut p)).is_none());
    assert_eq!(app(&mut p).browser.total(), Some(0));
    assert!(files(&open_again(&first)) > before);

    change(&mut p, &first);
    until(&mut p, "list", |a| a.browser.total() == Some(1));
    open(&mut p, "Regions");
    p.step();
    assert_eq!(crate::roi::tests::rois(&mut p).on_image(0).len(), 1);
}

/// Another copy of the program can have a database while this one shows another.
#[test]
fn sizes_by_hand_are_read_again_with_their_database() {
    let folder = tempfile::tempdir().unwrap();
    let second = empty(&folder.path().join("Second"));
    let mut p = crate::roi::tests::program(folder.path());
    let first = app(&mut p).folder().to_owned();
    let root = app(&mut p).library().unwrap().root().to_owned();
    crate::roi::tests::take(&mut p, egui::Key::L);
    crate::roi::tests::pull(&mut p, &[(30.0, 50.0), (70.0, 50.0)]);
    let study = {
        let library = app(&mut p).library().unwrap();
        library.studies(&StudyQuery::default()).unwrap().rows[0].id
    };
    let library = app(&mut p).library().unwrap().clone();
    let series = library.series(study).unwrap()[0].id;
    let entries = library.frame_entries(series).unwrap();
    drop(library);
    let key = |entry: &viewer_library::FrameEntry| {
        let file = viewer_dicom_core::DicomFile::open(&entry.source.path).unwrap();
        let uid = file.metadata().sop_instance_uid.clone();
        (uid.unwrap(), entry.source.frame)
    };
    let keys: Vec<_> = entries.iter().map(key).collect();
    let size = |mm: f64| -> Vec<_> {
        let is = std::sync::Arc::new(crate::roi::Calibration {
            spacing: [mm, mm],
            at_detector: false,
            line: None,
            when: "2026-12-25 10:00".into(),
        });
        let all = keys.iter().cloned();
        all.map(|key| (key, Some(is.clone()))).collect()
    };
    crate::roi::Book::open(&root).calibrate(size(0.5)).unwrap();
    change(&mut p, &second);
    assert!(crate::roi::Book::open(&root).calibrate(size(0.6)).is_err());

    let path = root.join("calibrations.json");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("0.5"));
    std::fs::write(&path, text.replace("0.5", "0.75")).unwrap();
    change(&mut p, &first);
    until(&mut p, "list", |a| a.browser.total() == Some(1));
    open(&mut p, "Regions");
    p.step();
    // 40 pixels of 0.75 mm.
    let wanted = "Length 3.000 cm calibrated by hand";
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let lines = crate::roi::tests::lines(&mut p);
        if lines.iter().any(|l| l.contains(wanted)) {
            break;
        }
        assert!(Instant::now() < end, "{lines:?}");
        p.step();
    }
    // And it stays with the next change.
    let other = vec![(("1.2.3".to_owned(), 0), size(0.6)[0].1.clone())];
    crate::roi::Book::open(&root).calibrate(other).unwrap();
    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(kept.contains("0.75"));
}

#[test]
fn a_new_database_has_the_look_but_not_the_connections() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).settings_mut().control.links = true;
    app(&mut p).settings_mut().browser.albums = false;
    app(&mut p).settings_mut().print.rows = 3;
    let printer = viewer_dicom_print::Printer {
        name: "Ward".into(),
        ..Default::default()
    };
    app(&mut p).settings_mut().print.dicom_printers = vec![printer];
    app(&mut p).settings_mut().print.dicom = Some("Ward".into());
    let new = folder.path().join("New");
    std::fs::create_dir(&new).unwrap();
    app(&mut p).browser_request(Request::Databases(None));
    p.run_steps(3);
    p.get_by_label("Open now");
    app(&mut p).add_database(new.clone());
    until(&mut p, "a look", |a| a.databases.is_settled());
    p.run_steps(2);
    p.get_by_label("Make a new database here?");
    p.get_by_label("Make and open it").click();
    p.run_steps(2);
    until(&mut p, "made", |a| a.databases.is_settled());
    p.run_steps(2);
    p.get_by_label("Open it").click();
    p.run_steps(2);
    let wanted = plain(&new);
    until(&mut p, "the new one", |a| {
        a.library_open() && plain(a.folder()) == wanted
    });
    assert_eq!(app(&mut p).browser.total(), Some(0));
    let settings = app(&mut p).settings_mut();
    assert!(!settings.control.links && !settings.browser.albums);
    assert_eq!(settings.print.rows, 3);
    assert!(settings.print.dicom_printers.is_empty() && settings.print.dicom.is_none());

    // Both are in the list, and the one that is not open can go from it.
    app(&mut p).browser_request(Request::Databases(None));
    p.run_steps(3);
    let first = folder.path().join("library");
    let before = all_files(&first);
    p.get_by_label("Remove from the list: library").click();
    p.run_steps(3);
    assert!(p.query_by_label("Remove from the list: library").is_none());
    assert!(app(&mut p).databases.others().is_empty());
    assert_eq!(all_files(&first), before);
}

/// On a second disk of Windows, or in a folder that an administrator has made.
#[cfg(windows)]
#[test]
fn where_users_may_only_change_files() {
    let folder = tempfile::tempdir().unwrap();
    let disk = folder.path().join("disk");
    std::fs::create_dir(&disk).unwrap();
    // Everybody may read, write and delete, and nobody may change these rights.
    let done = std::process::Command::new("icacls")
        .arg(&disk)
        .args(["/inheritance:r", "/grant:r", "*S-1-1-0:(OI)(CI)M"])
        .output()
        .unwrap();
    assert!(done.status.success());
    let mut p = with_studies(folder.path());
    let new = disk.join("Studies");
    std::fs::create_dir(&new).unwrap();
    app(&mut p).add_database(new.clone());
    until(&mut p, "a look", |a| a.databases.is_settled());
    p.run_steps(2);
    p.get_by_label("Make and open it").click();
    p.run_steps(2);
    until(&mut p, "made", |a| a.databases.is_settled());
    p.run_steps(2);
    p.get_by_label("Open it").click();
    p.run_steps(2);
    let wanted = plain(&new);
    until(&mut p, "the new one", |a| {
        a.library_open() && plain(a.folder()) == wanted
    });
    let data = folder.path().join("data");
    app(&mut p).import(vec![data]);
    until(&mut p, "import", |a| a.report.is_some());
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    app(&mut p).report = None;
    change(&mut p, &folder.path().join("library"));
    change(&mut p, &new);
    until(&mut p, "list", |a| a.browser.total() == Some(3));
}

/// Files can be read there, but not written.
#[cfg(unix)]
#[test]
fn where_nothing_can_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let other = empty(&folder.path().join("other"));
    let rights = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    rights(&other.join("library.lock"), 0o400);
    rights(&other, 0o500);
    refused(&mut p, &other, "cannot be opened");
    rights(&other, 0o700);
}
