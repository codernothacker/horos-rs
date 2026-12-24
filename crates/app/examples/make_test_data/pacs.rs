//! For the PACS part of the flow. Studies are numbered from 2000.
//!
//! `data` gets what is imported. Beside it, `data-archive` gets studies that only the DICOM
//! node of the tests has.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, MR_CLASS};
use std::path::{Path, PathBuf};

const SCREENSHOT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.7";
const REPORT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.88.11";

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for i in 1..=6 {
        files.write(&format!("local-{i}.dcm"), local(i).bytes(EXPLICIT))?;
    }
    files.write("screenshot.dcm", screenshot().bytes(EXPLICIT))?;
    files.write("report.dcm", report().bytes(EXPLICIT))?;
    let there = archive_folder(folder);
    let mut others = Files::new(&there);
    for (name, bytes) in archive() {
        others.write(&name, bytes)?;
    }
    Ok(files.count + others.count)
}

/// Where [`make`] puts the studies of the node.
pub fn archive_folder(folder: &Path) -> PathBuf {
    let mut name = folder.file_name().unwrap_or_default().to_owned();
    name.push("-archive");
    folder.with_file_name(name)
}

/// Three studies: 12 images in two series, 5 images, and 3 images.
pub fn archive() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut add = |study: u32, series: u32, n: u32| {
        for i in 1..=n {
            let name = format!("{study}-{series}-{i:02}.dcm");
            out.push((name, remote(study, series, i).bytes(EXPLICIT)));
        }
    };
    add(2010, 1, 8);
    add(2010, 2, 4);
    add(2011, 1, 5);
    add(2012, 1, 3);
    out
}

/// A study that is only in the library.
fn local(i: u32) -> Dicom {
    let mut c = Canvas::new(64, 64, 0.0);
    c.text(&i.to_string(), 32, 32, 5, 100.0);
    Dicom::new(2000, 1, i, CT_CLASS, "CT", "Local")
        .patient("Example^Local", "EX-2000", "19750101", "O")
        .study("20260501", "Only here")
        .signed(&c, 0.0, 1.0)
}

/// Says itself that there is text in the pixels.
fn screenshot() -> Dicom {
    let mut c = Canvas::new(96, 64, 20.0);
    c.text("2001", 48, 32, 4, 230.0);
    let bytes = c.values.iter().map(|v| *v as u8).collect();
    Dicom::new(2001, 1, 1, SCREENSHOT_CLASS, "OT", "Screenshot")
        .patient("Example^Screen", "EX-2001", "19750101", "O")
        .study("20260501", "Only here")
        .set(0x0028, 0x0301, "CS", "YES")
        .pixels(96, 64, 1, "MONOCHROME2", 8, bytes)
}

fn report() -> Dicom {
    Dicom::new(2001, 2, 1, REPORT_CLASS, "SR", "Report")
        .patient("Example^Screen", "EX-2001", "19750101", "O")
        .study("20260501", "Only here")
}

fn remote(study: u32, series: u32, i: u32) -> Dicom {
    let mut c = Canvas::new(128, 128, 0.0);
    c.square(8, 8, 112, 40.0 + 10.0 * series as f32);
    c.text(&format!("{study}"), 64, 40, 6, 200.0);
    c.text(&format!("{i}"), 64, 90, 8, 240.0);
    let (class, modality) = match study {
        2011 => (MR_CLASS, "MR"),
        _ => (CT_CLASS, "CT"),
    };
    let text = format!("Series {series}");
    Dicom::new(study, series, i, class, modality, &text)
        .patient(
            &format!("Example^Remote{study}"),
            &format!("EX-{study}"),
            "19620304",
            "O",
        )
        .study("20260602", &format!("In the archive {study}"))
        .set(0x0008, 0x0050, "SH", &format!("ACC{study}"))
        .plane(
            [0.0, 0.0, f64::from(i) * 5.0],
            "1\\0\\0\\0\\1\\0",
            [1.0, 1.0],
            5.0,
        )
        .signed(&c, 0.0, 1.0)
}
