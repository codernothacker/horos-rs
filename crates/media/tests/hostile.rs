//! DICOMDIRs that lie, and damaged ones.

mod common;
#[path = "../../dicom-core/tests/common/hostile.rs"]
mod hostile;

use std::ops::ControlFlow;
use std::path::Path;

use hostile::{Watch, each_case, enough, in_child, limited};
use viewer_media::{Dicomdir, Request, export};

#[global_allocator]
static WATCH: Watch = Watch;

fn exercise(folder: &Path, bytes: &[u8]) {
    let path = folder.join("DICOMDIR");
    std::fs::write(&path, bytes).unwrap();
    let Ok(read) = Dicomdir::open(&path) else {
        return;
    };
    let all = [read.found(), read.unlisted.clone()].concat();
    assert!(all.iter().all(|p| p.starts_with(folder) && p.is_file()));
}

/// As a DICOMDIR, and as a file that is exported.
#[test]
fn hostile_files() {
    in_child("hostile_files_child");
}

#[test]
#[ignore = "started by hostile_files"]
fn hostile_files_child() {
    let run = || {
        each_case(|_, bytes| {
            let folder = tempfile::tempdir().unwrap();
            exercise(folder.path(), bytes);
            let request = Request {
                sources: vec![folder.path().join("DICOMDIR")],
                target: folder.path().join("out"),
                profile: viewer_media::MediaProfile::GeneralPurposeCd,
                ..Request::default()
            };
            let _ = export(&request, None, &mut |_| ControlFlow::Continue(()));
        });
    };
    std::thread::spawn(run).join().unwrap();
}

/// The same lies inside of a directory record.
#[test]
fn hostile_records() {
    in_child("hostile_records_child");
}

#[test]
#[ignore = "started by hostile_records"]
fn hostile_records_child() {
    let run = || {
        let start = [
            hostile::long(0x0004_1220, b"SQ", u32::MAX),
            hostile::plain(hostile::ITEM, u32::MAX),
        ]
        .concat();
        each_case(|_, bytes| {
            let folder = tempfile::tempdir().unwrap();
            // The head of these files ends before the SOP Class UID.
            let class = [8, 0, 0x16, 0, b'U', b'I'];
            let Some(at) = bytes.windows(6).position(|w| w == class) else {
                return;
            };
            let mut inside = bytes.to_vec();
            inside.splice(at..at, start.iter().copied());
            exercise(folder.path(), &inside);
        });
        // A million empty records.
        let many = [
            hostile::long(0x0004_1220, b"SQ", u32::MAX),
            hostile::plain(hostile::ITEM, 0).repeat((1 << 20) + 10),
        ];
        let bytes = hostile::file(hostile::EXPLICIT, &many.concat());
        let folder = tempfile::tempdir().unwrap();
        exercise(folder.path(), &bytes);
    };
    std::thread::spawn(run).join().unwrap();
}

#[test]
fn damaged_dicomdirs() {
    in_child("damaged_dicomdirs_child");
}

#[test]
#[ignore = "started by damaged_dicomdirs"]
fn damaged_dicomdirs_child() {
    let folder = tempfile::tempdir().unwrap();
    let sources = (1..=12u32).map(|n| {
        let file = common::Dicom::new(n % 3, n % 2, 1, n);
        file.write(&folder.path().join("in"), &n.to_string())
    });
    let out = folder.path().join("out");
    let request = Request {
        sources: sources.collect(),
        target: out.clone(),
        ..Request::default()
    };
    export(&request, None, &mut |_| ControlFlow::Continue(())).unwrap();
    let good = std::fs::read(out.join("DICOMDIR")).unwrap();
    hostile::mutations(&[good], 20_000, |n, bytes| {
        limited(&n.to_string(), enough(bytes.len()), || {
            exercise(&out, bytes)
        });
    });
}
