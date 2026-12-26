//! ROIs as XML, as Horos exports them: property lists in both forms. What is read is written
//! and read again.
#![no_main]

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    viewer_migrate::fuzz_roi_xml(data);
});
