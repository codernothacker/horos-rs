//! What the targets share.

/// The writer of the tests of `viewer-dicom-core`.
#[path = "../../crates/dicom-core/tests/common/mod.rs"]
pub mod writer;

use std::path::Path;
use std::sync::OnceLock;

use viewer_dicom_core::{Cover, DicomFile, EncodedStream};
use viewer_types::Pixels;
use viewer_video::{Codec, Container, Film, FilmInfo, FilmStream, Limits};

/// Panics that are known, reported, and caught by our own code: part of the
/// file name, part of the message, and the number of the finding in README.md.
/// They are left out so that the search goes on behind them. If one of them is
/// not caught, the target still fails.
const KNOWN: &[(&str, &str, &str)] = &[(
    "tiff-0.11.3/src/decoder/image.rs",
    "attempt to multiply with overflow",
    "7",
)];

/// Call at the start of a target. A panic then ends the process also where our
/// code catches it, except for the known ones.
pub fn setup() {
    let abort = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info.payload_as_str().unwrap_or_default();
        let file = info.location().map_or("", |l| l.file());
        let known = |k: &&(&str, &str, &str)| file.contains(k.0) && message.contains(k.1);
        if std::env::var_os("FUZZ_KNOWN").is_some() || !KNOWN.iter().any(|k| known(&k)) {
            abort(info);
        }
    }));
}

/// A folder of this process, removed by `run.sh`.
pub fn folder() -> &'static Path {
    static FOLDER: OnceLock<tempfile::TempDir> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            tempfile::Builder::new()
                .prefix("viewer-fuzz-")
                .tempdir()
                .unwrap()
        })
        .path()
}

/// Largest image that is decoded here, in samples. Larger ones need more time
/// than a fuzz test has; the limits for them are tested in `viewer-dicom-core`.
const MAX_SAMPLES: u64 = 1 << 22;

/// Everything that a caller can ask of a file.
pub fn use_file(file: &DicomFile) {
    let _ = file.us_regions();
    let _ = file.suv_factor();
    if let Ok(time) = file.acquisition_time() {
        let _ = file.suv_factor_at(time);
    }
    if let Ok(stream) = file.encoded_stream() {
        let mut bytes = vec![0; 70_000];
        for at in [0, stream.len() / 2, stream.len()] {
            if let Ok(n) = stream.read_at(at, &mut bytes) {
                assert!(n as u64 <= stream.len() - at);
            }
        }
    }
    // Checks the header and the container. There is no decoder on Linux.
    let _ = Film::open(file, Limits::default());
    let Ok(image) = file.image() else { return };
    let samples = image.pixels() * u64::from(image.samples_per_pixel);
    let frames = file.frame_count();
    let mut wanted = vec![0, 1, frames / 2, frames.saturating_sub(1), frames];
    wanted.dedup();
    for frame in wanted {
        let _ = file.frame_info(frame);
        if samples > MAX_SAMPLES {
            continue;
        }
        let pixels = image.pixels() as usize;
        if let Ok(decoded) = file.decode_frame(frame) {
            assert_eq!((decoded.width, decoded.height), (image.columns, image.rows));
            match &decoded.pixels {
                Pixels::Gray(v) => assert_eq!(v.len(), pixels),
                Pixels::Rgba8(v) => assert_eq!(v.len(), 4 * pixels),
            }
        }
        if let Ok(stored) = file.decode_stored(frame) {
            assert_eq!(stored.image.pixels() as usize, pixels);
        }
        for overlay in file.overlays(frame).unwrap_or_default() {
            let size = overlay.width as usize * overlay.height as usize;
            assert_eq!(overlay.mask.len(), size);
        }
        if let Ok(Some(shutter)) = file.shutter(frame)
            && let Some(cover) = Cover::new(&shutter, [image.columns, image.rows], 1.0)
        {
            let covers = |p: &[u32; 4]| cover.hides([p[0], p[1]].map(f64::from));
            assert!(cover.pieces().iter().all(covers));
        }
    }
}

/// The way of a film up to the decoder of Windows: the pictures are found, and an MP4 file is
/// made of them while it is read. The first byte chooses the codec.
pub fn use_film(data: &[u8], container: Container) {
    let Some((&choice, data)) = data.split_first() else {
        return;
    };
    let info = FilmInfo {
        codec: [Codec::H264, Codec::Hevc, Codec::Mpeg2][usize::from(choice % 3)],
        container,
        width: 160,
        height: 90,
        declared: 60,
        cut_off: choice & 4 != 0,
    };
    let stream = EncodedStream::from_bytes(data.to_vec());
    let Ok(film) = FilmStream::new(stream, &info, &|| Ok(())) else {
        return;
    };
    let known = film.known().expect("only MP4 is not read");
    assert!(known.count > 0);
    let mut before = None;
    for (first, last) in known.broken {
        assert!(first <= last && last < known.count && before.is_none_or(|b| b < first));
        before = Some(last);
    }
    // The tables have about 40 bytes for each picture, and none is shorter than 4.
    let len = film.len();
    assert!(
        len <= 4096 + 64 * data.len() as u64,
        "{len} of {}",
        data.len()
    );
    // Nothing can fail here any more, as it was all read before.
    let mut whole = Vec::new();
    let mut piece = [0; 5000];
    loop {
        match film.read_at(whole.len() as u64, &mut piece).unwrap() {
            0 => break,
            n => whole.extend_from_slice(&piece[..n]),
        }
    }
    assert_eq!(whole.len() as u64, len);
    for part in [2, 5, 9] {
        let at = whole.len() / part;
        let n = film.read_at(at as u64, &mut piece[..100]).unwrap();
        assert_eq!(piece[..n], whole[at..(at + 100).min(whole.len())]);
    }
}

/// What the program does with an ROI that it shows.
pub fn use_roi(roi: &viewer_roi::Roi, spacing: viewer_roi::Spacing) {
    use viewer_roi::{HitParams, Point};
    let _ = roi.outline();
    let _ = (
        roi.area(spacing),
        roi.length(spacing),
        roi.perimeter(spacing),
    );
    let _ = roi.contains(Point::new(3.0, 4.0));
    let _ = roi.mask(64, 48);
    let _ = roi.hit_test(
        Point::new(3.0, 4.0),
        HitParams {
            scale_x: 1.0,
            scale_y: 1.5,
            radius: 5.0,
        },
    );
}

/// Room for what a file that is no DICOM file becomes. Larger ones need more than a fuzz test
/// has, and the program has limits for them that are tested in `viewer-formats`.
const MAX_MADE: u64 = 64 << 20;

/// Opens a file that is no DICOM file, and makes some of it as an import does.
pub fn use_other_format(data: &[u8]) {
    use viewer_formats::{About, Content, Patient, PlaceFrom, Source, write};
    let path = folder().join("a");
    std::fs::write(&path, data).unwrap();
    let Ok(source) = Source::open(&path) else {
        return;
    };
    if source.bytes() > MAX_MADE || source.images() > 200 {
        return;
    }
    let no = Default::default();
    let _ = source.preview(source.images().saturating_sub(1), None, &no);
    let made = folder().join("made");
    let about = About {
        patient: Patient {
            name: "A".into(),
            ..Patient::default()
        },
        ..About::default()
    };
    let places = match &source.content {
        Content::Nifti(_) => &[PlaceFrom::Qform, PlaceFrom::Sform][..],
        _ => &[PlaceFrom::Nothing],
    };
    for place in places {
        std::fs::create_dir_all(&made).unwrap();
        let mut n = 0;
        let mut uid = || {
            n += 1;
            Ok(format!("2.25.{n}"))
        };
        let all = [(&source, Some(*place))];
        if let Ok(count) = write(&all, &about, &made, &mut uid, &no, &|_| {}) {
            let files: Vec<_> = made.read_dir().unwrap().collect();
            assert_eq!(files.len() as u64, count);
            for file in files.into_iter().take(3) {
                // Our own reader has to understand what our own writer made.
                let file = DicomFile::open(file.unwrap().path()).unwrap();
                if source.content != Content::Pdf {
                    file.decode_frame(0).expect("an image that cannot be shown");
                    let info = file.frame_info(0).unwrap();
                    let volume = matches!(source.content, Content::Nifti(_));
                    assert!(!volume || info.geometry.is_ok(), "a volume without a place");
                }
            }
        }
        std::fs::remove_dir_all(&made).unwrap();
    }
}
