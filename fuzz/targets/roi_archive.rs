//! ROI archives of Horos and OsiriX (`typedstream`), and what is measured of
//! the ROIs in them.
#![no_main]

use viewer_roi::horos::{Limits, decode_rois_with_limits, decode_series, encode_series};
use viewer_roi::{Spacing, typedstream};

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let _ = typedstream::Archive::parse(data);
    // The ROIs of a series, and whether what is read can be written.
    if let Ok(volumes) = decode_series(data) {
        for images in volumes.into_iter().take(3) {
            let good = |image: Vec<Result<_, _>>| image.into_iter().flatten().collect();
            let images: Vec<Vec<_>> = images.into_iter().map(good).collect();
            if let Ok(written) = encode_series(&images) {
                assert!(decode_series(&written).is_ok());
            }
        }
    }
    let Ok(rois) = decode_rois_with_limits(data, Limits::default()) else { return };
    for roi in rois.into_iter().flatten().take(20) {
        let Ok(roi) = roi.to_roi() else { continue };
        viewer_fuzz::use_roi(&roi, Spacing::millimetres(0.5, 0.75).unwrap());
    }
});
