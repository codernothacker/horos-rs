//! Files that lie, and damaged files, through what reads them here: the
//! identifiers of a received file, and decompressing for a node. What a
//! message can hold is tested in `viewer-net`, the import in `viewer-library`.

#[path = "../../../dicom-core/tests/common/hostile.rs"]
mod data;

use data::{Watch, each_case, enough, in_child, limited};
use viewer_dicom_core::DicomFile;

use super::*;
use crate::transcode::transcode;

#[global_allocator]
static WATCH: Watch = Watch;

/// True when it can be read and decompressed.
fn exercise(path: &Path, bytes: &[u8]) -> bool {
    std::fs::write(path, bytes).unwrap();
    let ids = crate::values::ids(path);
    // The syntax is looked at only to refuse two of them.
    let done = [false, true].map(|implicit| transcode(path, uids::RLE_LOSSLESS, implicit));
    ids.is_some() && done.iter().all(Option::is_some)
}

#[test]
fn hostile_files() {
    in_child("tests::hostile::hostile_files_child");
}

#[test]
#[ignore = "started by hostile_files"]
fn hostile_files_child() {
    let run = || {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        assert!(exercise(&path, &data::good()));
        each_case(Duration::from_secs(20), |name, bytes| {
            assert!(!exercise(&path, bytes), "{name}");
        });
    };
    std::thread::spawn(run).join().unwrap();
}

#[test]
fn damaged_files() {
    in_child("tests::hostile::damaged_files_child");
}

#[test]
#[ignore = "started by damaged_files"]
fn damaged_files_child() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file");
    let mut files = vec![data::good()];
    let rle = write(
        dir.path(),
        "rle",
        &super::transcode::rle_slice(1, 1),
        uids::RLE_LOSSLESS,
    );
    files.push(std::fs::read(rle).unwrap());
    files.extend(data::corpus(200_000));
    let mut done = 0;
    data::mutations(&files, 1_500, |n, bytes| {
        let mut limit = enough(bytes.len());
        if let Ok(image) = DicomFile::from_bytes(bytes).and_then(|f| f.image()) {
            // As in the test of `viewer-dicom-core`.
            let samples = image.pixels() * u64::from(image.samples_per_pixel);
            limit += 4 * samples.min(1 << 28) as usize;
        }
        done += usize::from(limited(&n.to_string(), limit, || exercise(&path, bytes)));
    });
    println!("{done} of them could be decompressed");
}
