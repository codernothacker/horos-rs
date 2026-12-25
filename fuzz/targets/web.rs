//! What a browser or another program can ask the web server for: names, headers, cookies,
//! addresses, conditions and bodies. The HTTP itself is read by `hyper`.
#![no_main]

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    viewer_web::fuzz(data);
});
