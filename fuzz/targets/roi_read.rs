//! `viewer_roi_store::read`: reports, segmentations and Horos ROI files. The
//! input is the length of the first file in two bytes, that file, and the
//! segmentation that the reader may ask for.
#![no_main]

use viewer_roi::Spacing;
use viewer_roi_store::read;

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((len, data)) = data.split_first_chunk() else { return };
    let len = usize::from(u16::from_le_bytes(*len)).min(data.len());
    let (file, segmentation) = data.split_at(len);
    let mut asked = |_: &str| (!segmentation.is_empty()).then(|| segmentation.to_vec());
    match read(file.to_vec(), &mut asked) {
        Ok(report) => {
            for problem in &report.problems {
                let _ = problem.to_string();
            }
            let rois = report.images.iter().flat_map(|i| &i.rois);
            for loaded in rois.take(20) {
                viewer_fuzz::use_roi(&loaded.roi, Spacing::millimetres(0.5, 0.75).unwrap());
            }
        }
        Err(e) => drop(e.to_string()),
    }
});
