//! Steps for taking over the database of Horos. Data: `examples/make_test_data/migrate.rs`.
//!
//! The database is in `data-horos`, or where `VIEWER_FLOW_HOROS` says.

use super::base::{Dock, OpenStudy, ShowTab, TearOff};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::migrate::work::Purpose;
use crate::migrate::{Migrate, State};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::time::Duration;
use viewer_library::StudyQuery;

type Begin = Box<dyn FnMut(&mut App) -> Result<(), String>>;
type Done = Box<dyn FnMut(&mut App) -> Result<bool, String>>;

/// A step that is one command.
struct Do {
    name: &'static str,
    begin: Begin,
    done: Done,
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.begin)(app)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app) && (self.done)(app)?)
    }

    fn limit(&self) -> Duration {
        Duration::from_secs(120)
    }
}

fn step(
    name: &'static str,
    begin: impl FnMut(&mut App) -> Result<(), String> + 'static,
    done: impl FnMut(&mut App) -> Result<bool, String> + 'static,
) -> Box<dyn Step> {
    let (begin, done) = (Box::new(begin), Box::new(done));
    Box::new(Do { name, begin, done })
}

fn with<R>(
    app: &mut App,
    work: impl FnOnce(&mut Migrate, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.migrate.wrong.clone() {
        Some(why) => Err(why),
        None => work(&mut f.migrate, cx),
    });
    done.ok_or("the library is not open")?
}

/// Every file with its bytes, to see that nothing was changed.
fn contents(folder: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(folder).map_err(|e| e.to_string())?;
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            out.extend(contents(&path)?);
        } else {
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            out.push((path, bytes));
        }
    }
    out.sort();
    Ok(out)
}

fn select(app: &mut App, patient: &str) -> Result<(), String> {
    let library = app.with_features(|_, cx| cx.services.library.clone());
    let library = library.ok_or("the library is not open")?;
    let query = StudyQuery::default();
    let rows = library.studies(&query).map_err(|e| e.to_string())?.rows;
    let index = rows.iter().position(|r| r.patient_id == patient);
    let index = index.ok_or("a study was not taken over")?;
    app.browser.select(index as u32, rows[index].id);
    Ok(())
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let folder = std::env::var_os("VIEWER_FLOW_HOROS").map(PathBuf::from);
    let folder = folder.unwrap_or_else(|| "data-horos".into());
    let show = ShowTab::new("migrate", FeatureTab(Kind::Migrate, 1), |_| {
        Ok(Request::To(Kind::Migrate, Command::Open))
    });
    let before = contents(&folder);
    let there = folder.clone();
    let mut steps: Vec<Box<dyn Step>> = vec![Box::new(show)];
    steps.push(step(
        "in-use",
        move |app| {
            with(app, |m, cx| {
                m.picked(Purpose::Horos, there.clone(), cx);
                Ok(())
            })
        },
        |app| {
            with(app, |m, _| match &m.state {
                State::InUse(_) => Ok(true),
                State::Working(_) => Ok(false),
                _ => Err("it did not ask whether Horos is closed".into()),
            })
        },
    ));
    steps.push(step(
        "preview",
        |app| {
            with(app, |m, cx| {
                m.is_closed(cx);
                Ok(())
            })
        },
        |app| {
            with(app, |m, _| match &m.state {
                State::Ready(looked) => {
                    let f = &looked.preview.files;
                    let is = [f.found, f.missing, looked.preview.albums.len() as u64];
                    match is {
                        [100, 1, 4] => Ok(true),
                        _ => Err(format!("found, missing, albums: {is:?}")),
                    }
                }
                _ => Ok(false),
            })
        },
    ));
    steps.push(Box::new(TearOff(1)));
    steps.push(Box::new(Dock(1)));
    steps.push(step(
        "taken-over",
        |app| {
            with(app, |m, cx| {
                m.start(cx);
                Ok(())
            })
        },
        move |app| {
            let done = with(app, |m, _| match &m.state {
                State::Done(outcome) => {
                    let r = &outcome.report;
                    let is = [
                        r.files.imported,
                        r.files.missing,
                        r.reports.taken,
                        r.rois.usable,
                    ];
                    match (is, r.adds_up(), r.source_unchanged) {
                        // The library has eight of the images already.
                        ([91, 1, 1, 14], true, true) => Ok(true),
                        _ => Err(format!("imported, missing, reports, ROIs: {is:?}")),
                    }
                }
                _ => Ok(false),
            })?;
            if done && contents(&folder)? != before.clone()? {
                return Err("the folder of Horos was changed".into());
            }
            Ok(done)
        },
    ));
    steps.push(step(
        "save-question",
        |app| {
            with(app, |m, _| {
                m.asks_save = true;
                Ok(())
            })
        },
        |_| Ok(true),
    ));
    steps.push(step(
        "study",
        |app| {
            app.request(Request::Close(FeatureTab(Kind::Migrate, 1)));
            select(app, "EX-9001")
        },
        |app| Ok(app.browser.idle() && app.browser.papers().is_some()),
    ));
    steps.push(step(
        "notes-and-attachments",
        |app| {
            app.browser.show_papers();
            Ok(())
        },
        |app| Ok(app.browser.asks()),
    ));
    steps.push(step(
        "end",
        |app| {
            app.browser.close_dialog();
            Ok(())
        },
        |app| Ok(!app.browser.asks()),
    ));
    steps.push(Box::new(OpenStudy {
        // The latest study comes first, and the second one has the ROIs.
        place: 4,
        layout: Some((1, 1)),
        name: "study-with-rois".into(),
    }));
    steps.push(Box::new(RoisOf {
        name: "rois-of-every-kind",
        image: 3,
        count: 12,
    }));
    steps.push(Box::new(RoisOf {
        name: "rois-of-two-files",
        image: 4,
        count: 2,
    }));
    steps
}

/// An image with ROIs that were drawn in Horos.
struct RoisOf {
    name: &'static str,
    image: usize,
    count: usize,
}

impl Step for RoisOf {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = None;
        let to = viewer_engine::Command::GoTo(self.image);
        stage.view_mut(app)?.apply(to);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app) && app.pictures_ready())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let rois = stage.view(app).ok_or("no open study")?.rois();
        match rois.on_image(0).len() {
            n if n == self.count => Ok(()),
            n => Err(format!("{n} ROIs on the image instead of {}", self.count)),
        }
    }
}
