//! A received file through the library: import, comparison with a known object,
//! thumbnail. The library remembers earlier inputs, so a finding may need them:
//! then repeat with the same seed and corpus.
#![no_main]

use std::cell::RefCell;

use viewer_library::{Library, Received};

struct State {
    _folder: tempfile::TempDir,
    library: Library,
    runs: u32,
}

fn open() -> State {
    let folder = tempfile::tempdir_in(viewer_fuzz::folder()).unwrap();
    let library = Library::open(folder.path().join("library")).unwrap();
    State {
        _folder: folder,
        library,
        runs: 0,
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    if viewer_fuzz::left_out(data) {
        return;
    }
    STATE.with_borrow_mut(|state| {
        if state.as_ref().is_some_and(|s| s.runs >= 2000) {
            *state = None;
        }
        let state = state.get_or_insert_with(open);
        state.runs += 1;
        let library = &state.library;
        let path = library.incoming_dir().join("1.dcm");
        std::fs::write(&path, data).unwrap();
        let received = library.import_received(&path).expect("no damaged file is an error");
        assert!(!path.exists(), "the file was dealt with");
        if let Received::Conflict { conflict, .. } = received {
            let _ = library.differences(conflict);
        }
        if let Received::Conflict { image, study, .. } | Received::Imported { image, study } = received {
            let _ = library.thumbnail(image, 0);
            for series in library.series(study).unwrap() {
                library.frames(series.id).unwrap();
            }
        }
    });
});
