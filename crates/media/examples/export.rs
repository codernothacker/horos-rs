//! Export from the command line, to try media in other programs.
//!
//! `export folder|iso|zip TARGET SOURCE...`: every file in the sources.
//! `export made-up FOLDER`: 2,000 made-up files to export.
//! `export read FOLDER`: count what the DICOMDIR of a medium names.

#[path = "../tests/common/mod.rs"]
mod common;

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use viewer_media::{Container, Dicomdir, Forbidden, MediaProfile, Request, export};

fn collect(path: &Path, out: &mut Vec<PathBuf>) {
    match path.read_dir() {
        Ok(entries) => {
            let mut all: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            all.sort();
            all.iter().for_each(|p| collect(p, out));
        }
        Err(_) => out.push(path.to_owned()),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, target, sources @ ..] = &args[..] else {
        return Err("export folder|iso|zip|made-up|read PATH [SOURCE...]".into());
    };
    let container = match mode.as_str() {
        "made-up" => {
            let many = common::many(target.as_ref());
            println!("{} files", many.paths.len());
            return Ok(());
        }
        "read" => {
            let path = Dicomdir::find(target.as_ref()).ok_or("no DICOMDIR")?;
            let read = Dicomdir::open(&path)?;
            println!("{read:?}, {} not found", read.not_found());
            return Ok(());
        }
        "folder" => Container::Folder,
        "iso" => Container::Iso,
        "zip" => Container::Zip {
            password: std::env::var("ZIP_PASSWORD").ok(),
        },
        _ => return Err("unknown kind of export".into()),
    };
    let mut files = Vec::new();
    sources.iter().for_each(|s| collect(s.as_ref(), &mut files));
    let request = Request {
        sources: files,
        target: target.into(),
        container,
        profile: match std::env::var("MEDIA_PROFILE").as_deref() {
            Ok("cd") => MediaProfile::GeneralPurposeCd,
            Ok("jpeg") => MediaProfile::GeneralPurposeJpeg,
            Ok("j2k") => MediaProfile::GeneralPurposeJpeg2000,
            _ => MediaProfile::KeepAll,
        },
        forbidden: Forbidden::Convert,
        ..Request::default()
    };
    let report = export(&request, None, &mut |_| ControlFlow::Continue(()))?;
    // Counts only: names and paths can belong to patients.
    println!(
        "{} files, {} patients, {} studies, {} series, {} bytes",
        report.files, report.patients, report.studies, report.series, report.bytes
    );
    let mut counts = std::collections::BTreeMap::new();
    for (_, reason) in &report.left_out {
        *counts.entry(format!("left out: {reason}")).or_insert(0) += 1;
    }
    for (_, note) in &report.notes {
        *counts.entry(format!("note: {note:?}")).or_insert(0) += 1;
    }
    for (text, n) in counts {
        println!("{n:6} {text}");
    }
    for (syntax, n) in &report.beyond_profiles {
        println!("{n:6} in {syntax}, beyond the profiles");
    }
    Ok(())
}
