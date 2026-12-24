//! Writes made-up DICOM studies, for tests and pictures of the program:
//!
//! `cargo run -p viewer-app --example make_test_data -- base|viewer|browser|pacs|mpr FOLDER [CT SLICES]`
//!
//! Nothing here comes from a patient. Every image carries its number, so that a picture
//! proves which one is shown.

pub mod base;
pub mod browser;
pub mod dicom;
pub mod mpr;
pub mod pacs;
pub mod viewer;

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let part = args.next().unwrap_or_default();
    let folder = args.next().map(PathBuf::from).unwrap_or_default();
    let slices = args
        .next()
        .map_or(60, |n| n.to_string_lossy().parse().expect("a number"));
    let made = match part.to_str() {
        _ if folder.as_os_str().is_empty() => None,
        Some("base") => Some(base::make(&folder, slices)),
        Some("viewer") => Some(viewer::make(&folder)),
        Some("browser") => Some(browser::make(&folder)),
        Some("pacs") => Some(pacs::make(&folder)),
        Some("mpr") => Some(mpr::make(&folder)),
        _ => None,
    };
    match made {
        Some(Ok(files)) => println!("{files} files in {}", folder.display()),
        Some(Err(e)) => {
            eprintln!("{}: {e}", folder.display());
            std::process::exit(1);
        }
        None => {
            eprintln!("usage: make_test_data base|viewer|browser|pacs|mpr FOLDER [CT SLICES]");
            std::process::exit(2);
        }
    }
}
