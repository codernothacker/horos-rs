//! A zip file that was fetched. Nothing of it may lie outside of its folder.
#![no_main]

use std::fs::File;
use std::sync::atomic::AtomicBool;
use viewer_fetch::{Limits, is_zip, unpack};

/// Smaller than those of the program, so that a small file reaches them.
const LIMITS: Limits = Limits {
    download: 0,
    unpacked: 8 << 20,
    files: 100,
    free: 0,
    connect: std::time::Duration::ZERO,
    idle: std::time::Duration::ZERO,
    slow: (std::time::Duration::ZERO, 0),
    total: std::time::Duration::ZERO,
};

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let folder = viewer_fuzz::folder();
    let (zip, into) = (folder.join("it.zip"), folder.join("into"));
    let _ = std::fs::remove_dir_all(&into);
    std::fs::create_dir(&into).unwrap();
    std::fs::write(&zip, data).unwrap();
    let mut file = File::open(&zip).unwrap();
    // It is asked first, but a file that only looks like none must not do harm either.
    let _ = is_zip(&mut file).unwrap();
    let cancel = AtomicBool::new(false);
    let done = unpack(file, &into, &LIMITS, &|| Ok(1 << 40), &cancel, &|total| {
        assert!(total <= LIMITS.unpacked);
    });
    // The zip file and the folder, and in the folder files with names of our own.
    assert_eq!(folder.read_dir().unwrap().count(), 2);
    let (mut files, mut bytes) = (0, 0);
    for file in into.read_dir().unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        assert!(name.len() == 6 && name.bytes().all(|b| b.is_ascii_digit()));
        let about = file.metadata().unwrap();
        assert!(about.is_file());
        (files, bytes) = (files + 1, bytes + about.len());
    }
    assert!(files <= LIMITS.files && bytes <= LIMITS.unpacked);
    if let Ok(done) = done {
        assert_eq!(done.files, files);
    }
});
