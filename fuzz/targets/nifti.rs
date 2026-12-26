//! NIfTI volumes. Files with another beginning are for the target `pictures`.
#![no_main]

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    viewer_fuzz::use_other_format(data);
});
