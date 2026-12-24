//! Steps for the list of all elements. Data: `examples/make_test_data/metadata.rs`.

use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{FeatureContext, FeatureTab, Kind, Request};
use crate::metadata::{self, MetaDataPage};
use crate::timing::Action;
use eframe::egui::{self, Modifiers};
use std::path::Path;

type Work = fn(&mut MetaDataPage, &mut FeatureContext, &Path) -> Result<(), String>;
type Check = fn(&MetaDataPage, &Path) -> Result<(), String>;

/// Changes something in the last tab, and looks at it when all is read.
struct Do {
    name: &'static str,
    work: Work,
    check: Check,
}

fn page<R>(
    app: &mut App,
    work: impl FnOnce(&mut MetaDataPage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.meta_data.pages.values_mut().last() {
        Some(page) => work(page, cx),
        None => Err("the tab is missing".into()),
    });
    done.ok_or("the library is not open")?
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let dir = stage.dir.clone();
        page(app, |page, cx| (self.work)(page, cx, &dir))
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let settled = stage.settled(app);
        Ok(settled && page(app, |page, _| Ok(page.settled()))?)
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let dir = stage.dir.clone();
        page(app, |page, _| {
            (self.check)(page, &dir)?;
            stage.note = Some(format!("{} lines", page.rows.len()));
            Ok(())
        })
    }
}

/// Opens it from the list of studies, as a tab, or from the viewer, as a window.
struct Open {
    viewer: bool,
    asked: bool,
}

impl Step for Open {
    fn name(&self) -> String {
        match self.viewer {
            true => "beside-the-viewer".into(),
            false => "from-the-list".into(),
        }
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = app.browser.row(0).ok_or("the study is missing")?.id;
        stage.tab = Some(FeatureTab(Kind::MetaData, 1 + u32::from(self.viewer)));
        if self.viewer {
            stage.view = Some(app.open(study, None).ok_or("the study did not open")?);
        } else {
            app.request(metadata::ask(study, None));
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) || !app.pictures_ready() {
            return Ok(false);
        }
        if self.viewer && !self.asked {
            let command = stage.view_mut(app)?.meta_data();
            let command = command.ok_or("the viewer has no image")?;
            app.request(Request::To(Kind::MetaData, command));
            self.asked = true;
            return Ok(false);
        }
        let window = app.feature_window(stage.tab.ok_or("no tab")?);
        if window != Some(self.viewer) {
            return Ok(false);
        }
        page(app, |page, _| {
            Ok(page.settled() && page.place() == Some((0, 3)))
        })
    }
}

fn step(name: &'static str, work: Work, check: Check) -> Box<dyn Step> {
    Box::new(Do { name, work, check })
}

fn found(page: &MetaDataPage, lines: usize) -> Result<(), String> {
    match page.found.as_ref().map(Vec::len) {
        Some(n) if n == lines => Ok(()),
        n => Err(format!("{n:?} lines are found, not {lines}")),
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let open = |viewer| {
        Box::new(Open {
            viewer,
            asked: false,
        })
    };
    vec![
        open(false),
        open(true),
        step(
            "expanded",
            |page, _, _| {
                page.open_all(true);
                let line = page.line_of("ImageComments").ok_or("no comment")?;
                page.select(line, Modifiers::NONE);
                Ok(())
            },
            |page, _| match page.copied().len() {
                n if n > 9000 => Ok(()),
                n => Err(format!("only {n} letters of the comment")),
            },
        ),
        step(
            "found-inside",
            |page, cx, _| {
                page.look_for("deepest", cx);
                Ok(())
            },
            |page, _| found(page, 1),
        ),
        step(
            "next-image-with-30000-items",
            |page, cx, _| {
                page.look_for("", cx);
                page.step(true);
                Ok(())
            },
            |page, _| match page.rows.len() {
                n if n > 60_000 => Ok(()),
                n => Err(format!("only {n} lines")),
            },
        ),
        step(
            "one-of-30000",
            |page, cx, _| {
                page.look_for("number 0029999", cx);
                Ok(())
            },
            |page, _| found(page, 1),
        ),
        step(
            "damaged",
            |page, cx, _| {
                page.look_for("", cx);
                page.open_all(false);
                page.step(true);
                Ok(())
            },
            |page, _| match page.faults() {
                1 => Ok(()),
                n => Err(format!("{n} faults")),
            },
        ),
        step(
            "saved",
            |page, cx, dir| {
                page.save(dir.join("elements.txt"), cx);
                Ok(())
            },
            |_, dir| {
                let text = std::fs::read_to_string(dir.join("elements.txt"));
                let text = text.map_err(|e| e.kind().to_string())?;
                let all = ["Deepest text", "NOT COMPLETE", "PixelData"];
                match all.iter().find(|t| !text.contains(*t)) {
                    None => Ok(()),
                    Some(missing) => Err(format!("{missing} is not in the file")),
                }
            },
        ),
    ]
}
