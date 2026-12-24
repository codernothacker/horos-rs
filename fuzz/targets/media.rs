//! DICOMDIR and folders to export, of MED-1. Not built yet: `crates/media` is
//! not on main. To finish: enable the target and the dependency in Cargo.toml,
//! and call the reader of that crate in `read`. The seeds are there already.
#![no_main]

use std::path::Path;

/// Reads the DICOMDIR of a folder and everything that it refers to. A file
/// name in it must never lead out of the folder: check what comes back.
fn read(_folder: &Path) {
    todo!("viewer_media")
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let folder = viewer_fuzz::folder().join("disc");
    std::fs::create_dir_all(folder.join("IMAGES")).unwrap();
    std::fs::write(folder.join("DICOMDIR"), data).unwrap();
    read(&folder);
});
