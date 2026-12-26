//! Steps for the window with all settings: its sections, the search, and settings of a file,
//! which are shown before they are used.

use super::Step;
use super::browser::{Do, idle};
use super::data::{File, Size};
use crate::app::App;
use crate::browser::{Request, View};
use crate::preferences::table::Section;
use crate::settings::Settings;
use crate::settings::file::write;
use std::path::Path;

type Begin = fn(&mut App) -> Result<(), String>;
type End = fn(&mut App) -> Result<Option<String>, String>;

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    vec![
        step("table", table, idle),
        step("program", show, open),
        size(2752.0),
        size(1600.0),
        size(1000.0),
        step("list-of-studies", |app| turn(app, Section::List), open),
        step("images", |app| turn(app, Section::Images), open),
        step("mouse", |app| turn(app, Section::Mouse), open),
        step("rois", |app| turn(app, Section::Rois), open),
        size(1600.0),
        step("volumes", |app| turn(app, Section::Volumes), open),
        step("printing", |app| turn(app, Section::Print), open),
        step("export", |app| turn(app, Section::Export), open),
        step("network", |app| turn(app, Section::Network), open),
        step("search", |app| search(app, "zoom"), open),
        step(
            "search-without-result",
            |app| search(app, "nothing like it"),
            open,
        ),
        Box::new(File("save", save, noted)),
        Box::new(File("other-file", other_file, refused)),
        Box::new(File("question", load, asks)),
        size(1000.0),
        size(1600.0),
        step("loaded", agree, loaded),
        step("changed", |app| turn(app, Section::Print), open),
        step("reset", reset, asks),
        step("as-usual", agree, usual),
    ]
}

fn table(app: &mut App) -> Result<(), String> {
    app.settings_mut().browser.view = View::Table;
    Ok(())
}

fn show(app: &mut App) -> Result<(), String> {
    app.browser_request(Request::Settings);
    Ok(())
}

fn turn(app: &mut App, section: Section) -> Result<(), String> {
    app.preferences.turn_to(section);
    Ok(())
}

fn search(app: &mut App, text: &str) -> Result<(), String> {
    app.preferences.search(text);
    Ok(())
}

fn open(app: &mut App) -> Result<Option<String>, String> {
    Ok(app.preferences.is_shown().then(String::new))
}

fn asks(app: &mut App) -> Result<Option<String>, String> {
    match app.preferences.note() {
        Some(Err(e)) => Err(e.clone()),
        _ => Ok(app.preferences.asks().then(String::new)),
    }
}

fn noted(app: &mut App) -> Result<Option<String>, String> {
    app.preferences.note().cloned().transpose()
}

fn refused(app: &mut App) -> Result<Option<String>, String> {
    match app.preferences.note() {
        Some(Ok(_)) => Err("it was taken for settings".into()),
        Some(Err(why)) => Ok(Some(why.clone())),
        None => Ok(None),
    }
}

fn save(app: &mut App, dir: &Path) -> Result<(), String> {
    app.preferences.turn_to(Section::Program);
    app.save_settings_to(dir.join("Viewer settings.json"));
    Ok(())
}

fn other_file(app: &mut App, dir: &Path) -> Result<(), String> {
    let file = dir.join("something.json");
    std::fs::write(&file, r#"{"name": "something else"}"#).map_err(|e| e.to_string())?;
    app.load_settings(file);
    Ok(())
}

/// Of somebody who likes it otherwise, and with a preset.
fn other() -> Settings {
    let mut s = Settings::default();
    s.browser.view = View::Table;
    s.browser.clean.older_than_days = Some(730);
    s.browser.panes.lower = 260.0;
    (s.viewer.smooth, s.viewer.hide_identity) = (false, true);
    s.viewer.rois.color = [0.2, 0.9, 0.4];
    (s.print.rows, s.print.columns, s.print.landscape) = (3, 5, true);
    s.viewer.filters = vec![viewer_engine::Kernel::sharpen()];
    if let Some(action) = crate::keys::action("invert") {
        let key = crate::keys::Chord::parse("X");
        s.keys.set(action, &key.into_iter().collect::<Vec<_>>());
    }
    s
}

fn load(app: &mut App, dir: &Path) -> Result<(), String> {
    let file = dir.join("Reading room.json");
    let text = write(&other()).map_err(|e| e.to_string())?;
    std::fs::write(&file, text).map_err(|e| e.to_string())?;
    app.load_settings(file);
    Ok(())
}

fn agree(app: &mut App) -> Result<(), String> {
    app.agree_to_settings();
    Ok(())
}

fn loaded(app: &mut App) -> Result<Option<String>, String> {
    let s = app.settings_mut();
    let good = s.print.rows == 3 && !s.viewer.smooth && s.viewer.filters.len() == 1;
    match good {
        true => Ok(Some(String::new())),
        false => Err("the settings are not those of the file".into()),
    }
}

fn reset(app: &mut App) -> Result<(), String> {
    app.ask_to_reset();
    Ok(())
}

fn usual(app: &mut App) -> Result<Option<String>, String> {
    let s = app.settings_mut();
    // Own filters stay, as they are not chosen before the user says so.
    let good = s.print.rows == 5 && s.viewer.smooth && s.viewer.filters.len() == 1;
    match good {
        true => Ok(Some(String::new())),
        false => Err("the settings are not the usual ones".into()),
    }
}
