//! For the video part of the flow, and for the tests of videos. Studies are numbered from 130.

use super::dicom::{Dicom, ENDOSCOPY_CLASS, Files, H264, MPEG2};
use std::path::Path;

/// The films of `crates/video/films`: 60 frames of 160 x 90 pixels, 25 in a second. The top
/// row of 8 fields shows the number of the frame in binary, from 0.
pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let mp4 = include_bytes!("../../../video/films/h264_25.mp4");
    let ts = include_bytes!("../../../video/films/h264_25.ts");
    let mpeg2 = include_bytes!("../../../video/films/mpeg2_25.ts");
    let film = |series, name, frames, time, stream: &[u8]| {
        study(130, series, name).video([160, 90], frames, time, stream)
    };
    files.write("mp4.dcm", film(1, "H.264 MP4", 60, 40, mp4).bytes(H264))?;
    // Not all of the frames, and a wrong speed.
    files.write("ts.dcm", film(2, "H.264 TS", 50, 100, ts).bytes(H264))?;
    files.write(
        "mpeg2.dcm",
        film(3, "MPEG-2 TS", 60, 40, mpeg2).bytes(MPEG2),
    )?;
    Ok(files.count)
}

/// Only the made-up decoder of `films.rs` can play these. It reads in the description how many
/// frames there are, how many in a second, and which one is broken, from 0.
pub fn made_up(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for (series, name, frames) in [
        (1, "PLAY 12 25", 5),
        (2, "PLAY 4 20 2", 6),
        // No decoder for it.
        (3, "PLAY 0 25", 5),
    ] {
        let film = study(131, series, name).video([16, 16], frames, 100, &[1; 64]);
        files.write(&format!("{series}.dcm"), film.bytes(H264))?;
    }
    Ok(files.count)
}

fn study(study: u32, series: u32, name: &str) -> Dicom {
    Dicom::new(study, series, 1, ENDOSCOPY_CLASS, "ES", name)
        .patient("Example^Video", &format!("EX-0{study}"), "19700101", "O")
        .study("20260501", "Videos")
}
