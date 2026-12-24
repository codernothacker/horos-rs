//! Steps for film layout and printing. Data: `examples/make_test_data/print.rs`.
//!
//! On Windows the last one goes through a real driver, "Microsoft Print to PDF", without its
//! dialog. `ci/print.py` measures what comes out of it. No other printer is ever used.

use super::base::{Dock, ShowTab, TearOff};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::print::What;
use crate::print::page::{PrintPage, Report, Target};
use eframe::egui;
use std::path::{Path, PathBuf};
use viewer_library::StudyId;

type Work = fn(&mut PrintPage, &mut FeatureContext, &Path) -> Result<(), String>;
type Done = fn(&PrintPage, &Path) -> Result<bool, String>;

/// Changes something in a tab, and looks at it when all is drawn.
struct Do {
    name: &'static str,
    tab: u32,
    begin: Work,
    done: Done,
}

fn work<R>(
    app: &mut App,
    tab: u32,
    work: impl FnOnce(&mut PrintPage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.print.pages.get_mut(&tab) {
        Some(page) => work(page, cx),
        None => Err("the tab is missing".into()),
    });
    done.ok_or("the library is not open")?
}

/// Printers want the whole path.
fn folder(stage: &Stage) -> Result<PathBuf, String> {
    std::path::absolute(&stage.dir).map_err(|e| e.kind().to_string())
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let dir = folder(stage)?;
        work(app, self.tab, |page, cx| (self.begin)(page, cx, &dir))
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let dir = folder(stage)?;
        let settled = stage.settled(app);
        work(app, self.tab, |page, _| {
            if let Some(why) = page.trouble().or(page.wrong.as_deref()) {
                return Err(why.into());
            }
            Ok(settled && page.settled() && (self.done)(page, &dir)?)
        })
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let pages = work(app, self.tab, |page, _| Ok(page.pages()))?;
        stage.note = Some(format!("{pages} pages"));
        Ok(())
    }
}

fn step(name: &'static str, tab: u32, begin: Work, done: Done) -> Box<dyn Step> {
    Box::new(Do {
        name,
        tab,
        begin,
        done,
    })
}

fn study(app: &App, images: u32) -> Result<StudyId, String> {
    let rows = (0..2).filter_map(|i| app.browser.row(i));
    let mut rows = rows.filter(|r| r.image_count == images);
    Ok(rows.next().ok_or("a study is missing")?.id)
}

/// All pages were written, and everything on them.
fn complete(page: &PrintPage, pages: usize) -> Result<bool, String> {
    match &page.report {
        Some(Report::Printed {
            pages: n,
            missing: 0,
            ..
        }) if *n == pages => Ok(true),
        Some(other) => Err(match other {
            Report::Failed(why) => why.clone(),
            Report::Stopped => "it was stopped".into(),
            Report::Printed { pages, missing, .. } => {
                format!("{pages} pages, {missing} images missing")
            }
        }),
        None => Ok(false),
    }
}

/// A printer goes on after the program has given it everything.
fn begun(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.len() > 0)
}

pub fn steps() -> Vec<Box<dyn Step>> {
    fn ask(app: &App, images: u32) -> Result<Request, String> {
        let study = study(app, images)?;
        let command = Command::Print { study, shown: None };
        Ok(Request::To(Kind::Print, command))
    }
    let tab = |n| FeatureTab(Kind::Print, n);
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(ShowTab::new("print", tab(1), |app| ask(app, 24))),
        Box::new(TearOff(1)),
        Box::new(Dock(1)),
        step(
            "second-page",
            1,
            |page, _, _| {
                page.page = 1;
                Ok(())
            },
            |page, _| match page.pages() {
                2 => Ok(true),
                n => Err(format!("{n} pages")),
            },
        ),
        step(
            "across-without-names",
            1,
            |page, cx, _| {
                page.choose(What::AllSeries, cx);
                page.every = 5;
                (page.form.rows, page.form.columns) = (2, 3);
                page.form.landscape = true;
                page.patient = false;
                Ok(())
            },
            |page, _| Ok(page.pages() == 1),
        ),
        step(
            "save",
            1,
            |page, cx, dir| {
                page.save_to(dir.join("pages.pdf"), cx);
                Ok(())
            },
            |page, dir| Ok(complete(page, 1)? && begun(&dir.join("pages.pdf"))),
        ),
        Box::new(ShowTab::new("ruler", tab(2), |app| ask(app, 1))),
        step(
            "true-size",
            2,
            |page, _, _| {
                (page.form.rows, page.form.columns) = (1, 1);
                page.form.true_size = true;
                Ok(())
            },
            |page, _| Ok(page.pages() == 1),
        ),
        step(
            "save-true-size",
            2,
            |page, cx, dir| {
                page.save_to(dir.join("ruler.pdf"), cx);
                Ok(())
            },
            |page, dir| Ok(complete(page, 1)? && begun(&dir.join("ruler.pdf"))),
        ),
    ];
    if cfg!(windows) {
        steps.push(step(
            "printer",
            2,
            |page, cx, dir| {
                to_file(page, dir.join("printed.pdf"));
                page.report = None;
                page.choose_printer(cx);
                Ok(())
            },
            |page, _| Ok(page.ready(Target::Printer)),
        ));
        steps.push(step(
            "printed",
            2,
            |page, cx, _| {
                page.start(Target::Printer, cx);
                Ok(())
            },
            |page, dir| Ok(complete(page, 1)? && begun(&dir.join("printed.pdf"))),
        ));
        steps.push(step(
            "printer-across",
            2,
            |page, _, dir| {
                to_file(page, dir.join("printed-across.pdf"));
                page.report = None;
                page.form.landscape = true;
                Ok(())
            },
            |page, _| Ok(page.ready(Target::Printer)),
        ));
        steps.push(step(
            "printed-across",
            2,
            |page, cx, _| {
                page.start(Target::Printer, cx);
                Ok(())
            },
            |page, dir| Ok(complete(page, 1)? && begun(&dir.join("printed-across.pdf"))),
        ));
    }
    steps
}

#[cfg(windows)]
fn to_file(page: &mut PrintPage, path: PathBuf) {
    let printer = crate::print::windows::ToFile(path);
    page.printing = Some(std::sync::Arc::new(printer));
}

#[cfg(not(windows))]
fn to_file(_: &mut PrintPage, _: PathBuf) {}
