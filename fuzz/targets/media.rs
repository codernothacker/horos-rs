//! DICOMDIR of a disc. Not part of the build yet, as `crates/media` is not on main: after
//! that, enable the target and the dependency in Cargo.toml. It has run with branch med1.
#![no_main]

use std::path::Path;
use viewer_media::{Dicomdir, Location};

/// A file of the disc for each kind of place: one that a DICOMDIR may name, and one
/// beside the disc that must never be found.
const FILES: [&str; 3] = ["disc/IMAGES/IM000001", "disc/IM2.dcm", "secret"];

fn read(disc: &Path) {
    let Some(path) = Dicomdir::find(disc) else {
        return;
    };
    let Ok(dir) = Dicomdir::open(&path) else {
        return;
    };
    let _ = (dir.not_found(), format!("{dir:?}"));
    let named = dir.files().filter_map(|f| match &f.location {
        Location::Found(path) => Some(path),
        _ => None,
    });
    for file in named.chain(&dir.unlisted).chain(&dir.found()) {
        // As it is on the disk, so that no `..` or link deceives.
        let real = file.canonicalize().expect("a file that is not there");
        assert!(real.starts_with(disc), "a file outside of the disc");
    }
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let folder = viewer_fuzz::folder().canonicalize().unwrap();
    let disc = folder.join("disc");
    if !disc.exists() {
        std::fs::create_dir_all(disc.join("IMAGES")).unwrap();
        for file in FILES {
            std::fs::write(folder.join(file), [&[0; 128][..], b"DICM"].concat()).unwrap();
        }
    }
    std::fs::write(disc.join("DICOMDIR"), data).unwrap();
    read(&disc);
});
