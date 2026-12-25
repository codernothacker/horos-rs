//! Files with albums: property lists as XML and in the binary form, and the rules in them.
#![no_main]

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    viewer_migrate::fuzz_albums(data);
});
