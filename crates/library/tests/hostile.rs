//! Files that lie, and damaged files, through everything that reads them:
//! import, hashing, comparison with a known object, thumbnails and recovery.

#[path = "../../dicom-core/tests/common/hostile.rs"]
mod hostile;

use std::path::Path;
use std::time::Duration;

use hostile::{Watch, each_case, enough, in_child, limited};
use viewer_library::*;

#[global_allocator]
static WATCH: Watch = Watch;

/// Import a file like one from the network, and use what came of it.
fn exercise(library: &Library, bytes: &[u8]) -> Received {
    let path = library.incoming_dir().join("1.dcm");
    std::fs::write(&path, bytes).unwrap();
    let received = library.import_received(&path).unwrap();
    if let Received::Conflict { conflict, .. } = received {
        let _ = library.differences(conflict);
    }
    if let Received::Conflict { image, .. } | Received::Imported { image, .. } = received {
        let _ = library.thumbnail(image, 0);
    }
    received
}

/// A library that knows the object already.
fn library(folder: &Path) -> Library {
    let library = Library::open(folder.join("library")).unwrap();
    let first = exercise(&library, &hostile::good());
    assert!(matches!(first, Received::Imported { .. }));
    library
}

#[test]
fn hostile_files() {
    in_child("hostile_files_child");
}

#[test]
#[ignore = "started by hostile_files"]
fn hostile_files_child() {
    let run = || {
        let folder = tempfile::tempdir().unwrap();
        let mut library = library(folder.path());
        each_case(Duration::from_secs(20), |name, bytes| {
            let received = exercise(&library, bytes);
            let known = matches!(received, Received::Conflict { .. });
            assert!(
                known || matches!(received, Received::Quarantined(_)),
                "{name}"
            );
        });
        // Recovery reads the files again.
        for (n, bytes) in hostile::cases().iter().map(|(_, make)| make()).enumerate() {
            let path = library.incoming_dir().join(format!("left-{n}.dcm"));
            std::fs::write(path, bytes).unwrap();
        }
        drop(library);
        library = Library::open(folder.path().join("library")).unwrap();
        let options = WatchOptions {
            min_free_bytes: 0,
            interval: Duration::from_millis(20),
            settle: Duration::ZERO,
            ..Default::default()
        };
        let job = library.watch_incoming(options).unwrap();
        while library.incoming_dir().read_dir().unwrap().count() > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        job.cancel();
        job.wait();
    };
    std::thread::spawn(run).join().unwrap();
}

/// Each version puts the value to look into on the other side.
#[test]
fn alternating_versions() {
    in_child("alternating_versions_child");
}

#[test]
#[ignore = "started by alternating_versions"]
fn alternating_versions_child() {
    let run = || {
        for levels in [10, 20_000] {
            let folder = tempfile::tempdir().unwrap();
            let library = Library::open(folder.path().join("library")).unwrap();
            let [first, second] = hostile::alternating(levels).map(|f| exercise(&library, &f));
            assert!(matches!(first, Received::Imported { .. }), "{first:?}");
            // Not that deep, it is understood.
            let same = matches!(second, Received::Duplicate { .. });
            assert_eq!(same, levels == 10, "{second:?}");
        }
    };
    std::thread::spawn(run).join().unwrap();
}

#[test]
fn damaged_files() {
    in_child("damaged_files_child");
}

#[test]
#[ignore = "started by damaged_files"]
fn damaged_files_child() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path());
    let mut files = vec![hostile::good()];
    files.extend(hostile::alternating(10));
    files.extend(hostile::corpus(200_000));
    // Then some of the damaged ones are changed versions of a known object.
    for file in files.iter().step_by(4) {
        exercise(&library, file);
    }
    let mut counts = [0; 4];
    hostile::mutations(&files, 1_000, |n, bytes| {
        // A compressed frame can be larger than the file.
        let limit = enough(bytes.len()) + (64 << 20);
        let received = limited(&n.to_string(), limit, || exercise(&library, bytes));
        counts[match received {
            Received::Imported { .. } => 0,
            Received::Duplicate { .. } => 1,
            Received::Conflict { .. } => 2,
            _ => 3,
        }] += 1;
    });
    println!("imported, known, in conflict, refused: {counts:?}");
}
