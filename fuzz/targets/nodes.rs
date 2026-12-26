//! A list of nodes as a file. What is read is written and read again as the same.
#![no_main]

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    if let Ok(list) = viewer_pacs::read_nodes(data) {
        let text = viewer_pacs::write_nodes(&list.nodes);
        let again = viewer_pacs::read_nodes(text.as_bytes()).expect("written here");
        assert_eq!((again.nodes, again.unusable), (list.nodes, 0));
    }
});
