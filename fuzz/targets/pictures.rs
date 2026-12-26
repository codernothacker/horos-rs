//! JPEG, PNG, TIFF and PDF files.
#![no_main]

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    viewer_fuzz::use_other_format(data);
});
