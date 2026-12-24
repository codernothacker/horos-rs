//! The films that ffmpeg made, with the decoder of this system.

mod common;

use common::*;
use viewer_dicom_core::DicomFile;
use viewer_engine::{CancelToken, DicomSource, FrameSource, LoadError};
use viewer_types::{FrameRef, Pixels};
use viewer_video::{Container, Film, Films, Limits, VideoSource};

/// Without a decoder this tests the message, and says so.
#[test]
fn every_film_plays_or_says_what_is_missing() {
    let results: Vec<_> = EXAMPLES.iter().map(|e| play(e, false)).collect();
    let played = results.iter().filter(|r| matches!(r, Ok(Some(())))).count();
    say(&format!("{played} of {} films were played", EXAMPLES.len()));
    let problems: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    assert!(problems.is_empty(), "{problems:#?}");
}

/// Damaged films: no crash and no endless wait. What Windows makes of missing
/// data is only printed.
#[test]
fn damaged_films_do_no_harm() {
    let mut checked = 0;
    for example in &EXAMPLES {
        let whole = example.stream;
        let mut films = vec![
            whole[..whole.len() / 2].to_vec(),
            whole[..whole.len() - 7].to_vec(),
        ];
        let mut holes = whole.to_vec();
        for i in (whole.len() / 2..whole.len()).step_by(1000) {
            holes[i] ^= 0x55;
        }
        films.push(holes);
        for stream in films {
            let result = open(dicom(example.syntax, &stream, 4096, "60"));
            let Ok(film) = result else { continue };
            let Ok(count) = film.frame_count(&|| false) else {
                continue;
            };
            for frame in 0..count.min(FRAMES) {
                if let Ok(seen) = look(&film, example, frame) {
                    checked += 1;
                    if seen.shows != frame || seen.difference > TOLERANCE {
                        let (shows, by) = (seen.shows, seen.difference);
                        println!("{} {frame}: shows {shows}, differs by {by}", example.name);
                    }
                }
            }
        }
    }
    println!("{checked} pictures of damaged films");
}

#[test]
fn what_is_refused_before_a_decoder_sees_it() {
    let mp4 = EXAMPLES[0].stream;
    let refused = |bytes: Vec<u8>, reason: &str| {
        let e = open(bytes).err().unwrap().to_string();
        assert!(e.contains(reason), "{e}");
    };
    let syntax = |n: &str| format!("1.2.840.10008.1.2.4.{n}");
    refused(dicom(&syntax("106"), mp4, 4096, "60"), "Stereo");
    refused(dicom(&syntax("108"), mp4, 4096, "60"), "10 bits");
    refused(dicom(&syntax("50"), mp4, 4096, "60"), "transfer syntax");
    let avi = b"RIFF\0\0\0\0AVI LIST";
    refused(dicom(&syntax("102"), avi, 4096, "60"), "neither MP4 nor");
    refused(dicom(&syntax("102"), &[], 4096, "60"), "neither MP4 nor");
    // Larger than any level of the codecs allows.
    let mut large = dicom(&syntax("102"), mp4, 4096, "60");
    let rows = [0x28, 0, 0x10, 0, b'U', b'S', 2, 0, 90, 0];
    let at = large.windows(10).position(|w| w == rows).unwrap();
    large[at + 8..at + 10].copy_from_slice(&[0xFF, 0xFF]);
    large[at + 18..at + 20].copy_from_slice(&[0xFF, 0xFF]);
    refused(large, "65535 x 65535");
}

#[test]
#[cfg(not(windows))]
fn elsewhere_only_the_message() {
    use viewer_video::{Codec, VideoError};
    for example in &EXAMPLES {
        let e = open(dicom(example.syntax, example.stream, 4096, "60")).err();
        let codec = match example.name.split('_').next().unwrap() {
            "h264" => Codec::H264,
            "hevc" => Codec::Hevc,
            _ => Codec::Mpeg2,
        };
        assert_eq!(e, Some(VideoError::OnlyWindows(codec)), "{}", example.name);
    }
}

#[test]
fn containers_of_the_films() {
    for example in &EXAMPLES {
        let expected = match example.name.rsplit('.').next().unwrap() {
            "mp4" => Container::Mp4,
            "ts" => Container::TransportStream,
            _ => Container::ProgramStream,
        };
        let head = &example.stream[..Container::HEAD];
        assert_eq!(Container::sniff(head), Some(expected), "{}", example.name);
    }
}

fn make_rgb(file: &mut [u8]) {
    let at = file.windows(15).position(|w| w == b"YBR_PARTIAL_420");
    file[at.unwrap()..][..15].copy_from_slice(b"RGB            ");
}

/// As the engine sees it.
#[test]
fn source_for_the_engine() {
    let folder = std::env::temp_dir().join(format!("viewer-video-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let write = |name: &str, bytes: Vec<u8>| {
        let path = folder.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let example = &EXAMPLES[0];
    let film = write(
        "film.dcm",
        dicom(example.syntax, example.stream, 4096, "60"),
    );
    // Uncompressed, and a compressed picture that is damaged.
    let mut plain = dicom(EXPLICIT, &[], 2, "1");
    let start = plain.len() - 28;
    make_rgb(&mut plain);
    plain.truncate(start);
    plain.extend([0xE0, 0x7F, 0x10, 0, b'O', b'B', 0, 0]);
    plain.extend((WIDTH as u32 * HEIGHT as u32 * 3).to_le_bytes());
    plain.extend(vec![9; WIDTH * HEIGHT * 3]);
    let plain = write("plain.dcm", plain);
    let mut broken = dicom(JPEG, &[1; 100], 4096, "1");
    make_rgb(&mut broken);
    let broken = write("broken.dcm", broken);

    let source = VideoSource::new(DicomSource::default(), Films::default());
    let at = |path: &std::path::Path, frame| FrameRef {
        path: path.to_owned(),
        frame,
    };
    let cancel = CancelToken::default();
    let loaded = source.decode(&at(&plain, 0), &cancel).unwrap();
    assert_eq!(
        loaded.frame.pixels,
        Pixels::Rgba8([9, 9, 9, 255].repeat(WIDTH * HEIGHT).into())
    );
    assert!(source.films().film(&plain).is_none());
    let e = source.decode(&at(&broken, 0), &cancel).unwrap_err();
    assert!(e.to_string().contains("JPEG"), "{e}");
    assert!(source.films().film(&broken).is_none());

    let header = source.header(&at(&film, 59)).unwrap();
    assert_eq!((header.width, header.height, header.color), (160, 90, true));
    for frame in [30, 31, 0] {
        match source.decode(&at(&film, frame), &cancel) {
            Ok(loaded) => {
                let Pixels::Rgba8(rgba) = &loaded.frame.pixels else {
                    panic!("a film is in colour");
                };
                assert_eq!(number(&grid(rgba)), frame);
                assert_eq!(loaded.header.frame, frame);
            }
            Err(e) => {
                let e = e.to_string();
                say(&format!("PLAYING WAS NOT TESTED: {e}"));
                let known = ["only on Windows", "Media Feature Pack"];
                assert!(known.iter().any(|k| e.contains(k)), "{e}");
            }
        }
    }
    assert!(source.films().film(&film).is_some());
    let cancelled = CancelToken::default();
    cancelled.cancel();
    let e = source.decode(&at(&film, 5), &cancelled);
    // Without a decoder the reason is known already.
    assert!(e.is_err() || cfg!(windows));
    if source.films().film(&film).unwrap().is_ok() {
        assert!(!matches!(e, Err(LoadError::Decode(_))));
    }
    drop(source);
    std::fs::remove_dir_all(&folder).unwrap();
}

const EXPLICIT: &str = "1.2.840.10008.1.2.1";
const JPEG: &str = "1.2.840.10008.1.2.4.50";

/// The stream of a file whose end is missing.
#[test]
fn cut_off_files_say_so() {
    let example = &EXAMPLES[2];
    let mut bytes = dicom(example.syntax, example.stream, 4096, "60");
    bytes.truncate(bytes.len() * 2 / 3);
    let file = DicomFile::from_bytes(bytes).unwrap();
    assert!(file.encoded_stream().unwrap().is_cut_off());
    match Film::open(&file, Limits::default()) {
        Ok(film) => {
            assert!(film.info().cut_off);
            if let Ok(notes) = film.notes(&|| false) {
                println!("{notes:?}");
                assert!(notes.iter().any(|n| n.contains("incomplete")));
            }
        }
        Err(e) => say(&format!("PLAYING WAS NOT TESTED: {e}")),
    }
}
