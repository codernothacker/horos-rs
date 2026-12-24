//! Steps for the start screen with the patients. Data: `examples/make_test_data/body.rs`.

use super::Step;
use super::browser::{Do, Narrow, idle};
use crate::app::App;
use crate::browser::View;

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin, end| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    vec![
        step("patients", patients, large_picture),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1920.0)),
        step("next-patient", |app| choose(app, 4), large_picture),
        step("magnetic-resonance", |app| find(app, "EX-20271"), one),
        step("long-name", |app| find(app, "EX-20285"), one),
        step("other-letters", |app| find(app, "EX-20310"), one),
        step("everybody", |app| find(app, ""), all),
        step("earlier-study", earlier, large_picture),
        step("albums", |app| drawer(app, true), idle),
        step("albums-closed", |app| drawer(app, false), idle),
        Box::new(Narrow(1000.0)),
        step("table", |app| show(app, View::Table), idle),
        step("patients-again", patients, large_picture),
    ]
}

fn show(app: &mut App, view: View) -> Result<(), String> {
    app.settings_mut().browser.view = view;
    Ok(())
}

fn patients(app: &mut App) -> Result<(), String> {
    show(app, View::Patients)
}

fn choose(app: &mut App, place: u32) -> Result<(), String> {
    let study = app.browser.row(place).ok_or("too few patients")?.id;
    app.browser.select(place, study);
    Ok(())
}

fn find(app: &mut App, text: &str) -> Result<(), String> {
    app.browser.search(text);
    Ok(())
}

fn drawer(app: &mut App, open: bool) -> Result<(), String> {
    app.browser.show_drawer(open);
    Ok(())
}

/// The first study of the first patient.
fn earlier(app: &mut App) -> Result<(), String> {
    choose(app, 0)?;
    app.browser.step_to_oldest();
    Ok(())
}

/// The page shows a study, and the large picture is finished.
fn large_picture(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    if ready.is_some() && app.browser.page_row().is_none() {
        return Err("nobody is on the page".into());
    }
    Ok(ready)
}

fn count(app: &mut App, wanted: fn(u32) -> bool) -> Result<Option<String>, String> {
    let ready = large_picture(app)?;
    match app.browser.total() {
        Some(n) if ready.is_some() && !wanted(n) => Err(format!("{n} patients")),
        _ => Ok(ready),
    }
}

fn one(app: &mut App) -> Result<Option<String>, String> {
    count(app, |n| n == 1)
}

fn all(app: &mut App) -> Result<Option<String>, String> {
    count(app, |n| n == 10)
}
