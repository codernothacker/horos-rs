//! Steps for patients whose files have several spellings, for names that sound alike, and for
//! comments that are made of the fields of files. Data: `make_persons` in
//! `examples/make_test_data/browser.rs`.

use super::Step;
use super::browser::{Do, idle};
use super::data::{File, Size, Yes};
use crate::app::App;
use crate::browser::View;
use crate::preferences::table::Section;
use std::path::Path;
use viewer_library::StudyRow;

type Begin = fn(&mut App) -> Result<(), String>;
type End = fn(&mut App) -> Result<Option<String>, String>;

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    vec![
        step("patients", |app| view(app, View::Patients), idle),
        step("alike", |app| ask(app, "Meier^Hanna", "EX-501"), read),
        size(1000.0),
        size(1600.0),
        size(2752.0),
        size(1600.0),
        step("agreed", agree, read),
        size(1000.0),
        size(1600.0),
        Box::new(Yes("joined", four)),
        size(1000.0),
        size(1600.0),
        step("table", |app| view(app, View::Table), idle),
        step(
            "history",
            |app| select(app, "Meier^Hanna", "EX-501"),
            history,
        ),
        size(1000.0),
        size(1600.0),
        step("separate", |app| ask(app, "Meier^Hanna", "EX-501"), read),
        step("others", others, read),
        step("closed", closed, idle),
        step("search", |app| search(app, false), |app| found(app, 0)),
        step(
            "search-by-sound",
            |app| search(app, true),
            |app| found(app, 4),
        ),
        step("filters", filters, idle),
        size(1000.0),
        size(1600.0),
        step("settings", settings, idle),
        Box::new(File("comments", comments, commented)),
        size(2752.0),
    ]
}

fn view(app: &mut App, view: View) -> Result<(), String> {
    app.settings_mut().browser.view = view;
    Ok(())
}

fn select(app: &mut App, name: &str, id: &str) -> Result<(), String> {
    let total = app.browser.total().unwrap_or(0);
    let is = |r: &StudyRow| r.patient_name == name && r.patient_id == id;
    let mut all = 0..total;
    let place = all.find(|i| app.browser.row(*i).is_some_and(is));
    let place = place.ok_or("the study is not in the list")?;
    let study = app.browser.row(place).map(|r| r.id);
    app.browser.select(place, study.ok_or("the study is gone")?);
    Ok(())
}

fn ask(app: &mut App, name: &str, id: &str) -> Result<(), String> {
    select(app, name, id)?;
    app.browser.ask_persons();
    Ok(())
}

fn read(app: &mut App) -> Result<Option<String>, String> {
    Ok(app.browser.persons_read().then(String::new))
}

fn agree(app: &mut App) -> Result<(), String> {
    app.browser.agree();
    Ok(())
}

/// Five before, with one entry for each spelling.
fn four(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    Ok(ready.filter(|_| app.browser.total() == Some(4)))
}

fn history(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    Ok(ready.filter(|_| app.browser.history_len() == 2))
}

/// The question for studies that were chosen in the table: another ID and birth date.
fn others(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    let total = app.browser.total().unwrap_or(0);
    for i in 0..total {
        let row = app.browser.row(i).ok_or("a study is missing")?;
        let (id, wanted) = (row.id, row.patient_id == "EX-733");
        if wanted {
            app.browser.toggle(i, id);
        }
    }
    app.browser.ask_persons();
    Ok(())
}

fn closed(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    Ok(())
}

fn search(app: &mut App, sounds: bool) -> Result<(), String> {
    app.settings_mut().browser.sounds_alike = sounds;
    app.browser.search("mayr");
    Ok(())
}

fn found(app: &mut App, wanted: u32) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    Ok(ready.filter(|_| app.browser.total() == Some(wanted)))
}

fn filters(app: &mut App) -> Result<(), String> {
    app.browser.set_filters_visible(true);
    Ok(())
}

fn settings(app: &mut App) -> Result<(), String> {
    app.browser.set_filters_visible(false);
    app.browser.clear_filters();
    let mut new = app.settings_mut().clone();
    new.browser.comments.fields = vec!["0018,0015".into(), "0008,1010".into()];
    app.change_settings(new);
    app.preferences.turn_to(Section::List);
    Ok(())
}

/// One study comes in again, now with a comment of its fields.
fn comments(app: &mut App, dir: &Path) -> Result<(), String> {
    app.preferences.close();
    select(app, "Berger^Otto", "EX-120")?;
    let study = app.browser.selected()[0];
    let library = app.library().ok_or("the library is not open")?;
    let failed = |e: viewer_library::Error| e.to_string();
    let folder = dir.join("again");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    for (n, file) in library
        .study_files(study)
        .map_err(failed)?
        .iter()
        .enumerate()
    {
        let to = folder.join(format!("{n}.dcm"));
        std::fs::copy(&file.path, to).map_err(|e| e.to_string())?;
    }
    library.delete_studies(&[study]).map_err(failed)?;
    app.report = None;
    app.import(vec![folder]);
    Ok(())
}

fn commented(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?.filter(|_| app.report.is_some());
    let total = app.browser.total().unwrap_or(0);
    let mut rows = (0..total).filter_map(|i| app.browser.row(i));
    let good = rows.any(|r| r.patient_id == "EX-120" && r.comment == "SPINE / ROOM 2");
    Ok(ready.filter(|_| good))
}
