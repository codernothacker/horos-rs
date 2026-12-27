mod backups;
mod browse;
mod conflicts;
mod crash;
mod dicom;
mod durable;
mod earlier;
mod large;
mod lost;
mod measures;
mod merges;
mod persons;
mod recoded;
mod taken_over;
mod upgrade;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::*;
use dicom::Dicom;

/// An empty library next to a folder for sources.
struct Setup {
    dir: tempfile::TempDir,
    library: Library,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(dir.path().join("library")).unwrap();
        Self { dir, library }
    }

    fn source(&self) -> PathBuf {
        self.dir.path().join("source")
    }

    fn add(&self, name: &str, file: &Dicom) -> PathBuf {
        let path = self.source().join(name);
        file.write(&path);
        path
    }

    fn import(&self) -> ImportSummary {
        import(&self.library, self.source(), ImportMode::Copy)
    }

    fn only_study(&self) -> StudyRow {
        let page = self.library.studies(&StudyQuery::default()).unwrap();
        assert_eq!(page.rows.len(), 1);
        page.rows.into_iter().next().unwrap()
    }
}

fn import(library: &Library, source: PathBuf, mode: ImportMode) -> ImportSummary {
    let options = ImportOptions {
        mode,
        min_free_bytes: 0,
        ..Default::default()
    };
    let job = library.import(vec![source], options).unwrap();
    job.wait().unwrap()
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in folder.read_dir().into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            out.extend(files_in(&entry.path()));
        } else {
            out.push(entry.path());
        }
    }
    out.sort();
    out
}

/// Every row has its file, every file its row, and nothing is left over.
fn assert_consistent(library: &Library) {
    let mut expected = Vec::new();
    for study in library.studies(&StudyQuery::default()).unwrap().rows {
        for file in library.study_files(study.id).unwrap() {
            viewer_dicom_core::DicomFile::open(&file.path).unwrap();
            if file.path.starts_with(library.root()) {
                expected.push(file.path);
            }
        }
    }
    expected.sort();
    assert_eq!(files_in(&library.root().join("files")), expected);
    let conflicts = library.conflicts().unwrap().into_iter();
    let mut expected: Vec<_> = conflicts.filter(|c| !c.indexed).map(|c| c.path).collect();
    expected.sort();
    assert_eq!(files_in(&library.root().join("conflicts")), expected);
    let studies = library.studies(&StudyQuery::default()).unwrap().rows;
    let attachments = studies
        .iter()
        .flat_map(|s| library.attachments(s.id).unwrap());
    let mut expected: Vec<_> = attachments.map(|a| a.path).collect();
    expected.sort();
    assert_eq!(files_in(&library.root().join("attachments")), expected);
    assert!(files_in(&library.root().join("tmp")).is_empty());
}

#[test]
fn copy_is_complete_and_repeatable() {
    let t = Setup::new();
    let one = t.add("a/IM1", &Dicom::new(1, 1, 1));
    t.add("a/b/CON.dcm", &Dicom::new(1, 1, 2));
    t.add("c.dcm", &Dicom::new(2, 1, 1));
    std::fs::write(t.source().join("notes.txt"), "hello").unwrap();
    std::fs::write(t.source().join("empty"), "").unwrap();
    let first = t.import();
    assert_eq!((first.imported, first.not_dicom, first.failed), (3, 2, 0));
    assert_eq!((first.studies.len(), first.stopped), (2, None));
    assert_consistent(&t.library);
    // Stored unchanged, under a name of our own.
    let study = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let copies = files_in(&t.library.root().join("files"));
    assert!(
        copies
            .iter()
            .any(|c| std::fs::read(c).unwrap() == std::fs::read(&one).unwrap())
    );

    let again = t.import();
    assert_eq!((again.imported, again.duplicates), (0, 3));
    assert_eq!(
        t.library.studies(&StudyQuery::default()).unwrap().rows,
        study
    );
    assert_consistent(&t.library);

    // A lost copy comes back with the same id.
    std::fs::remove_file(&copies[0]).unwrap();
    std::fs::write(&copies[1], "cut off").unwrap();
    let repaired = t.import();
    assert_eq!((repaired.restored, repaired.duplicates), (2, 1));
    let now = t.library.studies(&StudyQuery::default()).unwrap().rows;
    assert_eq!(now, study);
    assert_consistent(&t.library);
    // Sources are never touched.
    assert_eq!(files_in(&t.source()).len(), 5);
}

/// The text of SQLite would name the folder.
#[test]
fn errors_do_not_name_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Qzwfolder");
    std::fs::create_dir_all(root.join("library.sqlite")).unwrap();
    let text = Library::open(&root).err().unwrap().to_string();
    // Which code it is depends on the system.
    assert!(text.starts_with("database error (Some("), "{text}");
    assert!(
        !text.contains("folder") && !text.contains("sqlite"),
        "{text}"
    );
}

#[test]
fn files_indexed_in_place_are_never_deleted() {
    let t = Setup::new();
    let path = t.add("x.dcm", &Dicom::new(1, 1, 1));
    let done = import(&t.library, path.clone(), ImportMode::Index);
    assert_eq!(done.imported, 1);
    let study = t.only_study();
    let series = t.library.series(study.id).unwrap();
    let frames = t.library.frames(series[0].id).unwrap();
    assert_eq!(frames[0].path, path.canonicalize().unwrap());
    assert!(files_in(&t.library.root().join("files")).is_empty());
    let report = t.library.delete_studies(&[study.id]).unwrap();
    assert_eq!((report.files_left, report.files_removed), (1, 0));
    assert!(path.exists());
    // The library does not import itself.
    t.import();
    let own = import(&t.library, t.library.root().to_owned(), ImportMode::Index);
    assert_eq!(own, ImportSummary::default());
}

#[test]
fn problems_are_reported_without_patient_data() {
    let t = Setup::new();
    let secret = Dicom::new(1, 1, 1).set(0x0028, 0x0010, "LO", "SECRETNAME");
    t.add("SECRETNAME.dcm", &secret);
    let mut cut = Dicom::new(1, 1, 2).bytes();
    cut.truncate(150);
    std::fs::write(t.source().join("cut.dcm"), cut).unwrap();
    let options = ImportOptions::default();
    let sources = vec![t.source(), t.dir.path().join("missing")];
    let job = t.library.import(sources, options).unwrap();
    let events: Vec<_> = job.events.iter().collect();
    let text = format!("{events:?}");
    assert!(!text.contains("SECRET"), "{text}");
    let failed = events
        .iter()
        .filter(|e| matches!(e, ImportEvent::FileFailed(_)));
    assert_eq!(failed.count(), 3, "{text}");
    let Some(ImportEvent::Finished(summary)) = events.last() else {
        panic!("{text}");
    };
    assert_eq!((summary.failed, summary.done()), (3, 3));
    // Rows with patient data keep it out of `Debug` as well.
    t.add("ok.dcm", &Dicom::new(1, 1, 3));
    t.import();
    assert!(!format!("{:?}", t.only_study()).contains("Patient"));
}

#[test]
fn network_files_are_taken_over_or_quarantined() {
    let t = Setup::new();
    let incoming = t.library.incoming_dir();
    let good = incoming.join("good.dcm");
    Dicom::new(1, 1, 1).write(&good);
    let Received::Imported { image, study } = t.library.import_received(&good).unwrap() else {
        panic!();
    };
    assert!(!good.exists());
    Dicom::new(1, 1, 1).write(&good);
    let again = t.library.import_received(&good).unwrap();
    assert_eq!(again, Received::Duplicate { image, study });
    assert!(!good.exists());
    assert_eq!(
        t.library.import_received(&good).unwrap(),
        Received::AlreadyTaken
    );

    let bad = incoming.join("Name of patient.dcm");
    std::fs::write(&bad, "not dicom").unwrap();
    let got = t.library.import_received(&bad).unwrap();
    assert_eq!(got, Received::Quarantined(FileProblem::NotDicom));
    assert!(!bad.exists());
    let list = t.library.quarantined().unwrap();
    assert_eq!(list[0].original_name, "Name of patient.dcm");
    assert_eq!(std::fs::read(&list[0].path).unwrap(), b"not dicom");
    t.library.delete_quarantined(list[0].id).unwrap();
    assert!(!list[0].path.exists() && t.library.quarantined().unwrap().is_empty());
    assert_consistent(&t.library);
}

#[test]
fn incoming_folder_is_watched() {
    let t = Setup::new();
    let incoming = t.library.incoming_dir();
    let options = WatchOptions {
        min_free_bytes: 0,
        interval: Duration::from_millis(20),
        settle: Duration::from_millis(60),
        ..Default::default()
    };
    let job = t.library.watch_incoming(options).unwrap();
    for i in 1..=5 {
        Dicom::new(1, 1, i).write(&incoming.join(format!("sub/{i}.dcm")));
    }
    std::fs::write(incoming.join("junk"), "junk").unwrap();
    std::fs::write(incoming.join("copying.part"), "not yet").unwrap();
    let mut done = 0;
    while done < 6 {
        let event = job.events.recv_timeout(Duration::from_secs(20)).unwrap();
        if let ImportEvent::Finished(s) = event {
            assert_eq!(s.stopped, None);
            done += s.done();
        }
    }
    job.cancel();
    job.wait();
    assert_eq!(files_in(&incoming), [incoming.join("copying.part")]);
    assert_eq!(t.only_study().image_count, 5);
    assert_eq!(t.library.quarantined().unwrap().len(), 1);
    assert_consistent(&t.library);
}

#[test]
fn cancelling_keeps_what_was_done() {
    let t = Setup::new();
    for i in 1..=300 {
        t.add(&format!("{i}.dcm"), &Dicom::new(1, 1, i));
    }
    let job = t
        .library
        .import(
            vec![t.source()],
            ImportOptions {
                min_free_bytes: 0,
                ..Default::default()
            },
        )
        .unwrap();
    while !matches!(job.events.recv().unwrap(), ImportEvent::Progress { .. }) {}
    job.cancel();
    let summary = job.wait().unwrap();
    assert_eq!(summary.stopped, Some(StopReason::Cancelled));
    assert!(summary.imported < 300);
    assert_consistent(&t.library);
    let rest = t.import();
    assert_eq!(rest.imported + rest.duplicates, 300);
    assert_consistent(&t.library);
}

#[test]
fn opening_waits_for_the_lock() {
    let t = Setup::new();
    let root = t.library.root().to_owned();
    let (start, limit) = (Instant::now(), Duration::from_millis(300));
    let refused = Library::open_within(&root, limit);
    assert!(matches!(refused, Err(Error::InUse)));
    assert!(start.elapsed() >= limit);

    let Setup { dir: _dir, library } = t;
    let closing = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(library);
    });
    let start = Instant::now();
    Library::open_within(&root, Duration::from_secs(30)).unwrap();
    assert!(start.elapsed() < Duration::from_secs(20));
    closing.join().unwrap();
}

#[test]
fn one_process_at_a_time_and_no_newer_schema() {
    let t = Setup::new();
    let root = t.library.root().to_owned();
    assert!(matches!(Library::open(&root), Err(Error::InUse)));
    let Setup { dir, library } = t;
    drop(library);
    let db = rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
    db.pragma_update(None, "user_version", 99).unwrap();
    drop(db);
    let newer = Library::open(&root);
    assert!(matches!(newer, Err(Error::NewerVersion { found: 99, .. })));
    drop(dir);
}

#[test]
fn a_library_is_known_without_opening_it() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("a");
    assert!(!Library::is_in(&root));
    std::fs::create_dir(&root).unwrap();
    assert!(!Library::is_in(&root) && !Library::is_in(folder.path()));
    drop(Library::open(&root).unwrap());
    assert!(Library::is_in(&root));
    // Its database is lost: the images or the note about its changes are still there.
    std::fs::remove_file(root.join("library.sqlite")).unwrap();
    std::fs::create_dir_all(root.join("images")).unwrap();
    assert!(Library::is_in(&root));
}

/// Run on another thread and fail when it takes too long.
fn within_a_minute(f: impl FnOnce() + Send + 'static) {
    let (done, wait) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        f();
        done.send(()).unwrap();
    });
    match wait.recv_timeout(Duration::from_secs(60)) {
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("it hangs"),
        _ => thread.join().unwrap(),
    }
}

#[test]
fn a_file_is_claimed_once() {
    within_a_minute(|| {
        let dir = tempfile::tempdir().unwrap();
        let fs = Box::new(crate::fs::RealFs);
        let library =
            crate::inner::Inner::open(&dir.path().join("library"), fs, Duration::ZERO, true)
                .unwrap();
        let path = Path::new("file");
        let first = library.claim(path).unwrap();
        assert!(library.claim(path).is_none());
        // The refusal has not given it free.
        assert!(library.claim(path).is_none());
        drop(first);
        assert!(library.claim(path).is_some());
    });
}

#[test]
fn watch_and_network_share_the_incoming_folder() {
    within_a_minute(|| {
        let t = Setup::new();
        let options = WatchOptions {
            min_free_bytes: 0,
            interval: Duration::from_millis(1),
            settle: Duration::ZERO,
            ..Default::default()
        };
        let watch = t.library.watch_incoming(options).unwrap();
        for i in 1..=100 {
            let name = t.library.incoming_dir().join(i.to_string());
            // Appears complete, as from the network.
            let part = name.with_extension("part");
            Dicom::new(1, 1, i).write(&part);
            std::fs::rename(&part, &name).unwrap();
            t.library.import_received(&name).unwrap();
        }
        let left = || files_in(&t.library.incoming_dir()).len();
        while left() > 0 || t.only_study().image_count < 100 {
            std::thread::sleep(Duration::from_millis(5));
        }
        watch.cancel();
        watch.wait();
        assert_eq!(t.only_study().image_count, 100);
        assert_consistent(&t.library);
    });
}
