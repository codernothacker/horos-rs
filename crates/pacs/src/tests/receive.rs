//! One test for each line of the table of answers.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use viewer_library::{ConflictId, Error as LibraryError, ImageId, Received, StudyId};

use super::*;

fn counts(side: &Side) -> ActivityCounts {
    let mut sum = ActivityCounts::default();
    for a in side.activity(ActivityKind::Receive) {
        sum.ok += a.counts.ok;
        sum.duplicates += a.counts.duplicates;
        sum.failed += a.counts.failed;
    }
    sum
}

fn assert_nothing_incoming(side: &Side) {
    assert_eq!(files(&side.library.incoming_dir()), [] as [PathBuf; 0]);
}

#[test]
fn imported_is_success() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let events = side.service.events();
    let mut paths = write_study(dir.path(), 1, 3);
    paths.push(write(dir.path(), "sr", &report(1, 2, 1), IMPLICIT));
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0; 4]);
    assert_eq!(side.image_count(), 4);
    assert_nothing_incoming(&side);
    let study = side.studies()[0].id;
    let received = events.try_iter().filter(|e| *e == Event::Received(study));
    assert_eq!(received.count(), 4);
    assert_eq!(counts(&side).ok, 4);
    // One line for all, and the sender is not a node.
    let log = side.activity(ActivityKind::Receive);
    assert_eq!((log.len(), log[0].node.as_deref()), (1, None));
}

#[test]
fn duplicate_is_success() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let node = side.node("CT room 1", 11113, "SENDER");
    let paths = write_study(dir.path(), 1, 2);
    store(port, "SENDER", &paths);
    // The same objects in another encoding are still the same.
    let again = write(dir.path(), "again", &slice(1, 1, 1), IMPLICIT);
    let report = store(port, "SENDER", &[paths[1].clone(), again]);
    assert_eq!(statuses(&report), [0, 0]);
    assert_eq!(side.image_count(), 2);
    assert_nothing_incoming(&side);
    let c = counts(&side);
    assert_eq!((c.ok, c.duplicates, c.failed), (4, 2, 0));
    assert_eq!(side.activity(ActivityKind::Conflict), []);
    let name = side.activity(ActivityKind::Receive)[0].node.clone();
    assert_eq!(name.as_deref(), Some("CT room 1"));
    side.service.remove_node(node).unwrap();
}

#[test]
fn known_uid_with_other_content_keeps_both() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let first = write_study(dir.path(), 1, 1);
    let mut changed = slice(1, 1, 1);
    set(&mut changed, tags::STUDY_DESCRIPTION, VR::LO, "changed");
    let other_text = write(dir.path(), "text", &changed, EXPLICIT);
    let mut changed = slice(1, 1, 1);
    let pixels = PrimitiveValue::U16((0..64).collect());
    changed.put(DataElement::new(tags::PIXEL_DATA, VR::OW, pixels));
    let other_pixels = write(dir.path(), "pixels", &changed, EXPLICIT);

    let again = [other_text.clone()];
    store(port, "SENDER", &first);
    let report = store(port, "SENDER", &[other_text, other_pixels]);
    assert_eq!(statuses(&report), [0, 0]);
    assert_eq!(side.image_count(), 1);
    assert_eq!(side.studies()[0].description, "");
    let log = side.activity(ActivityKind::Conflict);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].counts.ok, 2);
    assert_eq!(log[0].reason, Some(Reason::KeptBoth));
    assert_eq!(side.studies()[0].conflict_count, 2);
    assert_eq!(side.library.conflicts().unwrap().len(), 2);
    assert_nothing_incoming(&side);
    // Nothing that tells whose image it was.
    let text = format!("{log:?}");
    for value in ["Test", "ID1", &study_uid(1)] {
        assert!(!text.contains(value), "{text}");
    }
    // The same again is a duplicate.
    assert_eq!(statuses(&store(port, "SENDER", &again)), [0]);
    assert_eq!(side.library.conflicts().unwrap().len(), 2);
    assert_eq!(counts(&side).duplicates, 1);
}

#[test]
fn what_the_library_did_decides_the_answer() {
    use crate::receive::{Taken, outcome};
    let (image, study, conflict) = (ImageId(1), StudyId(2), ConflictId(3));
    let kept = Received::Conflict {
        image,
        study,
        conflict,
    };
    let both = Some(Ok(Taken::Conflict(study, Reason::KeptBoth)));
    assert_eq!(outcome(kept), both);
    let known = Received::Duplicate { image, study };
    assert_eq!(outcome(known), Some(Ok(Taken::Duplicate(study))));
    assert_eq!(outcome(Received::AlreadyTaken), None);
}

/// The library has moved the file away by then, and `viewer_net` still has to
/// answer and go on.
#[test]
fn quarantined_is_cannot_understand() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let mut damaged = slice(1, 1, 1);
    damaged.remove_element(tags::ROWS);
    let paths = [
        write(dir.path(), "damaged", &damaged, EXPLICIT),
        write(dir.path(), "good", &slice(1, 1, 2), EXPLICIT),
    ];
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0xC000, 0]);
    assert_eq!(side.library.quarantined().unwrap().len(), 1);
    assert_eq!(side.image_count(), 1);
    assert_nothing_incoming(&side);
    let log = side.activity(ActivityKind::Receive);
    let failed = log.iter().find(|a| a.counts.failed == 1).unwrap();
    assert_eq!(failed.reason, Some(Reason::Quarantined));
    assert_eq!(failed.result, ActivityResult::Failed);
}

#[test]
fn nodes_with_the_same_title_are_told_apart_by_address() {
    use crate::receive::senders;
    // 192.0.2.0/24 is reserved for examples, and nothing connects to it here.
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let add = |name: &str, host: &str, ae: &str| {
        let config = NodeConfig::new(name, host, 104, ae);
        side.service.add_node(&config).unwrap()
    };
    let other = add("a other", "192.0.2.1", "CT");
    let here = add("b here", "127.0.0.1", "CT");
    store(port, "CT", &write_study(dir.path(), 1, 1));
    let name = side.activity(ActivityKind::Receive)[0].node.clone();
    assert_eq!(name.as_deref(), Some("b here"));

    let named = add("c named", "ct.invalid", "CT");
    let same_host = add("d same host", "127.0.0.1", "MR");
    let nodes = side.service.nodes().unwrap();
    let find =
        |ae: &str, address: Option<&str>| senders(&nodes, ae, address.map(|a| a.parse().unwrap()));
    assert_eq!(find("CT ", Some("192.0.2.1")), [other]);
    assert_eq!(find("CT", Some("::ffff:192.0.2.1")), [other]);
    // The host name may be this one.
    assert_eq!(find("CT", Some("192.0.2.9")), [named]);
    assert_eq!(find("CT", None), [other, here, named]);
    // Moved, but the only one with this title.
    assert_eq!(find("MR", Some("192.0.2.9")), [same_host]);
    // An address alone is not enough.
    assert_eq!(find("US", Some("127.0.0.1")), []);
}

/// A library that answers as told, once `broken`.
fn fake(
    import: impl Fn(&Library, &Path) -> viewer_library::Result<Received> + Send + Sync + 'static,
    has_space: impl Fn() -> bool + Send + Sync + 'static,
) -> Side {
    fake_that_waits(Duration::from_secs(3), import, has_space)
}

fn fake_that_waits(
    watch_wait: Duration,
    import: impl Fn(&Library, &Path) -> viewer_library::Result<Received> + Send + Sync + 'static,
    has_space: impl Fn() -> bool + Send + Sync + 'static,
) -> Side {
    Side::with(Arc::new(tempfile::tempdir().unwrap()), |library| {
        let library = library.clone();
        Store {
            import: Box::new(move |path| import(&library, path)),
            has_space: Box::new(has_space),
            watch_wait,
        }
    })
}

#[test]
fn full_disk_is_out_of_resources_until_there_is_space() {
    let space = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicU32::new(0));
    let (free, called) = (space.clone(), calls.clone());
    let has_space = space.clone();
    let side = fake(
        move |library, path| {
            called.fetch_add(1, Ordering::SeqCst);
            if free.load(Ordering::SeqCst) {
                library.import_received(path)
            } else {
                Err(LibraryError::DiskFull)
            }
        },
        move || has_space.load(Ordering::SeqCst),
    );
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let paths = write_study(dir.path(), 1, 3);
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0xA700; 3]);
    // The others were refused before their data was stored.
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(side.image_count(), 0);
    assert_nothing_incoming(&side);
    let log = side.activity(ActivityKind::Receive);
    assert_eq!(log[0].reason, Some(Reason::DiskFull));

    space.store(true, Ordering::SeqCst);
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0; 3]);
    assert_eq!(side.image_count(), 3);
}

#[test]
fn other_errors_are_processing_failures() {
    let failures = AtomicU32::new(1);
    let side = fake(
        move |library, path| {
            if failures.swap(0, Ordering::SeqCst) == 1 {
                return Err(LibraryError::Io {
                    action: "test",
                    source: std::io::ErrorKind::PermissionDenied.into(),
                });
            }
            library.import_received(path)
        },
        || true,
    );
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let paths = write_study(dir.path(), 1, 2);
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0x0110, 0]);
    assert_eq!(side.image_count(), 1);
    assert_nothing_incoming(&side);
}

#[test]
fn taken_by_the_watch_is_success_only_when_recorded() {
    let loses = Arc::new(AtomicBool::new(false));
    let lost = loses.clone();
    let side = fake(
        move |library, path| {
            if lost.load(Ordering::SeqCst) {
                let _ = std::fs::remove_file(path);
            } else if path.exists() {
                // The watch is slow.
                let (library, path) = (library.clone(), path.to_owned());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    library.import_received(&path).unwrap();
                });
            }
            Ok(Received::AlreadyTaken)
        },
        || true,
    );
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let paths = write_study(dir.path(), 1, 1);
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0]);
    assert_eq!(side.image_count(), 1);

    loses.store(true, Ordering::SeqCst);
    let unknown = write(dir.path(), "new", &slice(1, 1, 2), EXPLICIT);
    // This UID is in the library, but in another study.
    let mut other = slice(2, 1, 1);
    set(
        &mut other,
        tags::SOP_INSTANCE_UID,
        VR::UI,
        &sop_uid(1, 1, 1),
    );
    let other = write(dir.path(), "other", &other, EXPLICIT);
    let report = store(port, "SENDER", &[unknown, other]);
    assert_eq!(statuses(&report), [0x0110, 0x0110]);
    assert_eq!(side.image_count(), 1);
    assert_nothing_incoming(&side);
}

/// The library knows the UID already, but the answer has to wait until it is
/// done with the new file.
#[test]
fn a_slow_watch_is_waited_for() {
    // Writing to the disk of a busy machine alone can take seconds.
    let side = fake_that_waits(
        Duration::from_secs(60),
        |library, path| {
            // The first call starts the slow watch.
            let started = path.with_extension("started");
            if path.exists() && std::fs::File::create_new(&started).is_ok() {
                let (library, path) = (library.clone(), path.to_owned());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    library.import_received(&path).unwrap();
                    std::fs::remove_file(started).unwrap();
                });
            }
            Ok(Received::AlreadyTaken)
        },
        || true,
    );
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let first = write_study(dir.path(), 1, 1);
    side.import(&first);

    let mut changed = slice(1, 1, 1);
    set(&mut changed, tags::STUDY_DESCRIPTION, VR::LO, "changed");
    let changed = write(dir.path(), "changed", &changed, EXPLICIT);
    let start = Instant::now();
    assert_eq!(statuses(&store(port, "SENDER", &[changed])), [0]);
    assert!(start.elapsed() >= Duration::from_millis(150));
    assert_eq!(side.library.conflicts().unwrap().len(), 1);

    // Its UID is known, but this one ends in the quarantine.
    let mut damaged = slice(1, 1, 1);
    damaged.remove_element(tags::ROWS);
    let damaged = write(dir.path(), "damaged", &damaged, EXPLICIT);
    let start = Instant::now();
    let answer = statuses(&store(port, "SENDER", &[damaged]));
    assert_eq!(answer, [0xC000], "after {:?}", start.elapsed());
    assert_eq!(side.library.quarantined().unwrap().len(), 1);
}

/// The real watch and the listener at the same time, both after the same files.
#[test]
fn watch_and_listener_share_the_incoming_folder() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let watch = side.library.watch_incoming(viewer_library::WatchOptions {
        interval: Duration::from_millis(1),
        settle: Duration::ZERO,
        ..Default::default()
    });
    let watch = watch.unwrap();
    let paths = write_study(dir.path(), 1, 40);
    let report = store(port, "SENDER", &paths);
    assert_eq!(statuses(&report), [0; 40]);
    assert_eq!(side.image_count(), 40);
    watch.cancel();
    watch.wait();
    assert_nothing_incoming(&side);
}
