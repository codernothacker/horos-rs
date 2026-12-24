//! Files that lie, and damaged files, through what reads them here: before
//! sending, after receiving, and as a match of a query. The PDUs around them
//! are tested in `assoc.rs` and `tests/limits.rs`.

#[path = "../../dicom-core/tests/common/hostile.rs"]
mod data;

use crate::dataset::{self, scan_identity};
use crate::uid;
use data::{Watch, each_case, enough, in_child, limited};
use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

#[global_allocator]
static WATCH: Watch = Watch;

/// Read a file as before sending, and its data set as if a peer had sent it.
/// Tells whether each could be read.
fn exercise(path: &Path, bytes: &[u8]) -> [bool; 2] {
    std::fs::write(path, bytes).unwrap();
    let sent = dataset::inspect(path)
        .is_ok_and(|info| dataset::reencode(path, &info, uid::IMPLICIT_VR_LE).is_ok());
    // The mutations may have moved it.
    let start = 132.min(bytes.len());
    let mut received = false;
    for ts in uid::UNCOMPRESSED
        .iter()
        .copied()
        .chain([uid::EXPLICIT_VR_BE])
    {
        for start in [start, bytes.len().min(230)] {
            let data = &bytes[start..];
            let _ = scan_identity(Cursor::new(bytes), start as u64, bytes.len() as u64, ts);
            received |= dataset::decode(data, ts).is_ok();
        }
    }
    [sent, received]
}

#[test]
fn hostile_files() {
    in_child("hostile_tests::hostile_files_child");
}

#[test]
#[ignore = "started by hostile_files"]
fn hostile_files_child() {
    let run = || {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        assert_eq!(exercise(&path, &data::good()), [true; 2]);
        each_case(Duration::from_secs(30), |name, bytes| {
            let read = exercise(&path, bytes);
            // Only its bytes are passed on.
            let unread = name == "deep: UN of known sequences";
            let kind = name.split(':').next().unwrap();
            assert!(read == [false; 2] || unread || !["deep", "endless", "tiny"].contains(&kind));
        });
    };
    std::thread::spawn(run).join().unwrap();
}

#[test]
fn damaged_files() {
    in_child("hostile_tests::damaged_files_child");
}

#[test]
#[ignore = "started by damaged_files"]
fn damaged_files_child() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file");
    let mut files = vec![data::good()];
    files.extend(data::corpus(200_000));
    let mut counts = [0; 2];
    data::mutations(&files, 20_000, |n, bytes| {
        let read = limited(&n.to_string(), enough(bytes.len()), || {
            exercise(&path, bytes)
        });
        counts[0] += usize::from(read[0]);
        counts[1] += usize::from(read[1]);
    });
    println!("read from a file, from a peer: {counts:?}");
}
