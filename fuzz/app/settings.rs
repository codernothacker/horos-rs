//! The settings, those of a file from somebody else, and the session file of the program. Damage gives defaults, and
//! what was read can be written and read again. The program is not a library,
//! so its modules are included here, all of them because they need each other.
#![no_main]
#![allow(dead_code, unused_imports)]

// The modules of `main.rs`, see build.rs.
include!(concat!(env!("OUT_DIR"), "/modules.rs"));

/// As in `main.rs` of the program.
pub fn report_error(message: &str, _unattended: bool) {
    eprintln!("error: {message}");
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    let folder = viewer_fuzz::folder();
    if kind % 4 == 2 {
        let current = settings::Settings::default();
        let Ok(read) = settings::file::read(data, &current) else { return };
        // What nobody may set from outside.
        assert_eq!(read.settings.control, current.control);
        assert_eq!(read.settings.pacs, current.pacs);
        let text = settings::file::write(&read.settings).unwrap();
        let again = settings::file::read(&text, &current).unwrap();
        assert_eq!(again.settings, read.settings);
        return;
    }
    if kind % 4 == 0 {
        std::fs::write(folder.join("viewer-settings.json"), data).unwrap();
        let read = settings::Settings::load(folder);
        let text = serde_json::to_vec(&read).unwrap();
        std::fs::write(folder.join("viewer-settings.json"), text).unwrap();
        assert_eq!(settings::Settings::load(folder), read);
        return;
    }
    std::fs::write(folder.join("viewer-session.json"), data).unwrap();
    let Some(read) = session::Session::take(folder) else { return };
    assert!(!folder.join("viewer-session.json").exists());
    let _ = read.window.size();
    for study in &read.studies {
        let _ = (study.view.study(), study.own_window.and_then(|w| w.size()));
    }
    for tab in &read.tabs {
        let _ = tab.tab();
    }
    let _ = serde_json::to_vec(&read).unwrap();
});
