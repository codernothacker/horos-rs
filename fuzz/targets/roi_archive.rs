//! ROI archives of Horos and OsiriX (`typedstream`), and what is measured of
//! the ROIs in them.
#![no_main]

use viewer_roi::horos::{Limits, decode_rois_with_limits};
use viewer_roi::{Spacing, typedstream};

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let _ = typedstream::Archive::parse(data);
    let Ok(rois) = decode_rois_with_limits(data, Limits::default()) else { return };
    for roi in rois.into_iter().flatten().take(20) {
        let Ok(roi) = roi.to_roi() else { continue };
        viewer_fuzz::use_roi(&roi, Spacing::millimetres(0.5, 0.75).unwrap());
    }
});
