//! The settings and the session file of the program. Damage gives defaults, and
//! what was read can be written and read again. The program is not a library,
//! so its modules are included here, all of them because they need each other.
#![no_main]
#![allow(dead_code, unused_imports)]

macro_rules! modules {
    ($($name:ident $path:literal)*) => {
        $(#[path = $path] mod $name;)*
    };
}

modules! {
    adapter "../../crates/app/src/adapter.rs"
    app "../../crates/app/src/app.rs"
    args "../../crates/app/src/args.rs"
    bench "../../crates/app/src/bench.rs"
    browser "../../crates/app/src/browser/mod.rs"
    desktop "../../crates/app/src/desktop.rs"
    feature "../../crates/app/src/feature.rs"
    flow "../../crates/app/src/flow/mod.rs"
    gpu_info "../../crates/app/src/gpu_info.rs"
    mpr "../../crates/app/src/mpr/mod.rs"
    pacs "../../crates/app/src/pacs/mod.rs"
    prototype "../../crates/app/src/prototype/mod.rs"
    restart "../../crates/app/src/restart.rs"
    session "../../crates/app/src/session.rs"
    settings "../../crates/app/src/settings.rs"
    tasks "../../crates/app/src/tasks.rs"
    theme "../../crates/app/src/theme.rs"
    timing "../../crates/app/src/timing.rs"
    viewer "../../crates/app/src/viewer/mod.rs"
}

/// As in `main.rs` of the program.
pub fn report_error(message: &str, _unattended: bool) {
    eprintln!("error: {message}");
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    let folder = viewer_fuzz::folder();
    if kind % 2 == 0 {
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
