//! Files that lie, and damaged files.

#[path = "../../dicom-core/tests/common/hostile.rs"]
mod hostile;

use std::time::Duration;

use hostile::{Watch, each_case, enough, in_child, limited};
use viewer_deid::{Profile, Session};

#[global_allocator]
static WATCH: Watch = Watch;

#[test]
fn hostile_files() {
    in_child("hostile_files_child");
}

#[test]
#[ignore = "started by hostile_files"]
fn hostile_files_child() {
    let run = || {
        let mut session = Session::new(Profile::default());
        each_case(Duration::from_secs(20), |name, bytes| {
            let done = session.deidentify_bytes(bytes);
            let kind = name.split(':').next().unwrap();
            // The value is private or unknown, and is left out.
            let dropped = name == "deep: UN of known sequences";
            assert!(done.is_err() || dropped || !["deep", "endless", "tiny"].contains(&kind));
        });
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
    let mut files = vec![hostile::good()];
    files.extend(hostile::alternating(10));
    files.extend(hostile::corpus(200_000));
    let mut session = Session::new(Profile::default());
    let mut copied = 0;
    hostile::mutations(&files, 600_000, |n, bytes| {
        let done = limited(&n.to_string(), enough(bytes.len()), || {
            session.deidentify_bytes(bytes)
        });
        copied += usize::from(done.is_ok());
    });
    println!("{copied} of them were copied");
}
