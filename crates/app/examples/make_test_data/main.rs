//! Writes made-up DICOM studies, for tests and pictures of the program:
//!
//! `cargo run -p viewer-app --example make_test_data -- PART FOLDER [CT SLICES]`
//!
//! The parts are those of `--flow-part`; `restart` uses the data of `base`
//!
//! Nothing here comes from a patient. Every image carries its number, so that a picture
//! proves which one is shown.

pub mod base;
pub mod body;
pub mod browser;
pub mod compare;
pub mod contours;
pub mod cpr;
pub mod dicom;
pub mod documents;
pub mod fly;
pub mod grow;
pub mod handout;
pub mod media;
pub mod metadata;
pub mod migrate;
pub mod mpr;
pub mod network;
pub mod output;
pub mod pacs;
pub mod phases;
pub mod plugins;
pub mod print;
pub mod report;
pub mod roi;
pub mod shutter;
pub mod space;
pub mod tools;
pub mod video;
pub mod viewer;
pub mod volume3d;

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
        // The tour makes its own studies. These are the ones that it must not take.
        Some("viewer" | "hand" | "guide") => Some(viewer::make(&folder)),
        Some("video") => Some(video::make(&folder)),
        Some("browser") => Some(browser::make(&folder)),
        Some("persons") => Some(browser::make_persons(&folder)),
        Some("home" | "data" | "formats" | "databases" | "settings") => Some(body::make(&folder)),
        Some("compare" | "arrange") => Some(compare::make(&folder)),
        Some("pacs") => Some(pacs::make(&folder)),
        Some("serve") => {
            let made = pacs::make(&folder);
            Some(made.and_then(|n| Ok(n + media::with_rois(&folder)?)))
        }
        Some("network" | "share") => Some(network::make(&folder)),
        // The same studies: they have what belongs together, and what does not.
        Some("mpr" | "combine" | "fused3d") => Some(mpr::make(&folder)),
        Some("volume3d") => Some(volume3d::make(&folder)),
        Some("space3d" | "bodies3d" | "beat3d" | "appearance3d" | "hands3d") => {
            Some(space::make(&folder))
        }
        Some("fly") => Some(fly::make(&folder)),
        Some("cpr") => Some(cpr::make(&folder)),
        Some("phases") => Some(phases::make(&folder)),
        Some("plugins") => Some(plugins::make(&folder, 512, 60)),
        Some("metadata") => Some(metadata::make(&folder)),
        Some("print" | "movie") => Some(print::make(&folder)),
        Some("media") => {
            let made = media::make(&folder);
            Some(made.and_then(|n| Ok(n + media::with_rois(&folder)?)))
        }
        Some("output") => Some(output::make(&folder)),
        Some("report") => Some(report::make(&folder)),
        Some("tools" | "images" | "pet") => Some(tools::make(&folder)),
        Some("roi" | "measure" | "regions") => Some(roi::make(&folder)),
        Some("contours") => Some(contours::make(&folder)),
        Some("shutter") => Some(shutter::make(&folder)),
        Some("documents") => Some(documents::make(&folder)),
        Some("grow") => Some(grow::make(&folder)),
        Some("handout") => Some(handout::make(&folder)),
        Some("migrate") => Some(migrate::make(&folder)),
        _ => None,
    };
    match made {
        Some(Ok(files)) => println!("{files} files in {}", folder.display()),
        Some(Err(e)) => {
            eprintln!("{}: {e}", folder.display());
            std::process::exit(1);
        }
        None => {
            eprintln!("usage: make_test_data PART FOLDER [CT SLICES]");
            std::process::exit(2);
        }
    }
}
