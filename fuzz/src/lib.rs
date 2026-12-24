//! What the targets share.

/// The writer of the tests of `viewer-dicom-core`.
#[path = "../../crates/dicom-core/tests/common/mod.rs"]
pub mod writer;

use std::path::Path;
use std::sync::OnceLock;

use viewer_dicom_core::DicomFile;
use viewer_types::Pixels;

/// Panics that are known, reported, and caught by our own code: part of the
/// file name, part of the message, and the number of the finding in README.md.
/// They are left out so that the search goes on behind them. If one of them is
/// not caught, the target still fails.
const KNOWN: &[(&str, &str, &str)] = &[];

/// Call at the start of a target. A panic then ends the process also where our
/// code catches it, except for the known ones.
pub fn setup() {
    let abort = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info.payload_as_str().unwrap_or_default();
        let file = info.location().map_or("", |l| l.file());
        let known = |k: &&(&str, &str, &str)| file.contains(k.0) && message.contains(k.1);
        if with_known() || !KNOWN.iter().any(|k| known(&k)) {
            abort(info);
        }
    }));
}

/// With FUZZ_KNOWN=1 nothing is left out: to see whether a fault was repaired.
pub fn with_known() -> bool {
    std::env::var_os("FUZZ_KNOWN").is_some()
}

/// Files that would only repeat finding 1: JPEG-LS data without an end marker
/// keeps CharLS busy for ten seconds a frame. `codecs` still tests JPEG-LS.
pub fn left_out(file: &[u8]) -> bool {
    let syntax = b"1.2.840.10008.1.2.4.8";
    !with_known() && file.windows(syntax.len()).any(|w| w == syntax)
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
