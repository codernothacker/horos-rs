//! `video_ts`: MPEG transport streams with a film.
#![no_main]

use viewer_video::Container;

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    viewer_fuzz::use_film(data, Container::TransportStream);
});
