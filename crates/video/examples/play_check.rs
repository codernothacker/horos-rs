//! Plays films with the decoder of Windows and compares them with ffmpeg.
//!
//! `cargo run -p viewer-video --example play_check` checks the films of this
//! crate. With the name of a DICOM file it plays that file and prints what
//! comes, without a comparison. The exit code is 1 when something is wrong,
//! and 2 when nothing was wrong but some films could not be played.

#[path = "../tests/common/mod.rs"]
mod common;

use std::process::ExitCode;

use common::{EXAMPLES, hash, play};
use viewer_dicom_core::DicomFile;
use viewer_video::{Film, Limits};

fn main() -> ExitCode {
    if let Some(path) = std::env::args_os().nth(1) {
        return match file(path.as_ref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                println!("{e}");
                ExitCode::from(1)
            }
        };
    }
    let (mut played, mut wrong) = (0, 0);
    for example in &EXAMPLES {
        match play(example, true) {
            Ok(Some(())) => played += 1,
            Ok(None) => {}
            Err(e) => {
                println!("FAILED {e}");
                wrong += 1;
            }
        }
    }
    let all = EXAMPLES.len();
    println!(
        "{played} of {all} films right, {wrong} wrong, {} not played",
        all - played - wrong
    );
    match (wrong, played == all) {
        (0, true) => ExitCode::SUCCESS,
        (0, false) => ExitCode::from(2),
        _ => ExitCode::from(1),
    }
}

fn file(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let never = || false;
    let film = Film::open(&DicomFile::open(path)?, Limits::default())?;
    let count = film.frame_count(&never)?;
    println!("{:?}", film.info());
    println!("{count} frames, {:?} per second", film.rate(&never)?);
    println!("notes: {:?}", film.notes(&never)?);
    for frame in 0..count {
        let time = film.time(frame, &never)?.as_secs_f64();
        match film.picture(frame, &never) {
            Ok(p) => println!("  {frame:6}  {time:9.4} s  {:016x}", hash(&p.to_rgba())),
            Err(e) => println!("  {frame:6}  {time:9.4} s  {e}"),
        }
    }
    Ok(())
}
