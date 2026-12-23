//! Copies every file of the test corpus and compares the decoded pixels.
//!
//! Set `VIEWER_CORPUS` to the folder that holds `manifest.json`. Without it
//! the test prints a notice and passes. With `VIEWER_DEID_OUT` the copies go
//! to that folder, for `tools/check_deid.py`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use viewer_deid::{Profile, Session};
use viewer_dicom_core::DicomFile;
use viewer_types::Pixels;

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in folder.read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn same(a: &Pixels, b: &Pixels) -> bool {
    match (a, b) {
        (Pixels::Gray(a), Pixels::Gray(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(a, b)| a.to_bits() == b.to_bits())
        }
        (Pixels::Rgba8(a), Pixels::Rgba8(b)) => a == b,
        _ => false,
    }
}

/// Number of frames compared.
fn compare(source: &Path, copy: &Path) -> Result<u32, String> {
    let new = DicomFile::open(copy).map_err(|e| format!("the copy does not open: {e}"))?;
    let old = match DicomFile::open(source) {
        Ok(old) => old,
        Err(e) => return Err(format!("the viewer cannot open the source: {e}")),
    };
    if old.metadata().transfer_syntax_uid != new.metadata().transfer_syntax_uid {
        return Err("another transfer syntax".into());
    }
    if old.frame_count() != new.frame_count() {
        return Err("another number of frames".into());
    }
    let mut compared = 0;
    for i in 0..old.frame_count() {
        match (old.decode_frame(i), new.decode_frame(i)) {
            (Ok(a), Ok(b)) => {
                if !same(&a.pixels, &b.pixels)
                    || (a.width, a.height, a.inverted) != (b.width, b.height, b.inverted)
                    || a.geometry != b.geometry
                    || a.default_window != b.default_window
                {
                    return Err(format!("frame {i} differs"));
                }
                compared += 1;
            }
            (Err(_), Err(_)) => {}
            _ => return Err(format!("frame {i} decodes in only one of the files")),
        }
    }
    Ok(compared)
}

#[test]
fn pixels_are_identical() {
    let Some(corpus) = std::env::var_os("VIEWER_CORPUS") else {
        println!("SKIPPED: VIEWER_CORPUS is not set");
        return;
    };
    let data = Path::new(&corpus).join("data");
    let mut paths = Vec::new();
    files(&data, &mut paths);
    paths.sort();
    let temporary = tempfile::tempdir().unwrap();
    let out = std::env::var_os("VIEWER_DEID_OUT")
        .map_or_else(|| temporary.path().to_owned(), PathBuf::from);
    let mut session = Session::new(Profile::default());
    let mut syntaxes: BTreeMap<String, u32> = BTreeMap::new();
    let mut warnings: BTreeMap<String, u32> = BTreeMap::new();
    let (mut copied, mut without_pixels) = (0, 0);
    let mut problems = Vec::new();
    for source in &paths {
        let name = source.strip_prefix(&data).unwrap();
        let target = out.join(name);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let report = match session.deidentify_file(source, &target) {
            Ok(report) => report,
            Err(e) => {
                assert!(!target.exists());
                println!("not copied: {}: {e}", name.display());
                continue;
            }
        };
        copied += 1;
        for w in report.warnings {
            *warnings.entry(format!("{w:?}")).or_default() += 1;
        }
        match compare(source, &target) {
            Ok(0) => {
                println!("no pixels to compare: {}", name.display());
                without_pixels += 1;
            }
            Ok(_) => *syntaxes.entry(report.transfer_syntax_uid).or_default() += 1,
            Err(e) => problems.push(format!("{}: {e}", name.display())),
        }
    }
    println!(
        "{} files, {copied} copied, {without_pixels} without pixels",
        paths.len()
    );
    println!("identical pixels by transfer syntax: {syntaxes:#?}\nwarnings: {warnings:#?}");
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(copied > 400 && syntaxes.len() >= 15);
}
