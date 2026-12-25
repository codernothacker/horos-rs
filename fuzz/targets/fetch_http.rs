//! An address that was typed, and the answers of web servers to it.
#![no_main]

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let path = viewer_fuzz::folder().join("answer");
    let mut out = std::fs::File::create(path).unwrap();
    viewer_fetch::fuzz(data, &mut out);
});
