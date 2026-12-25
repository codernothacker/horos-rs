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
use crate::print::printer::PerSheet;
use crate::roi::Rois;
use crate::timing::Action;
use eframe::egui;
use std::path::{Path, PathBuf};
use viewer_library::StudyId;
use viewer_roi_tools::Tool;

const PDF: &str = "Microsoft Print to PDF";
const FOUR: &str = "Four on a sheet";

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

/// The study with the lines. Files with ROIs count as images, and there are more and more.
fn lines(app: &App) -> Result<StudyId, String> {
    let mut rows = (0..2).filter_map(|i| app.browser.row(i));
    let row = rows.find(|r| r.image_count != 24);
    Ok(row.ok_or("the study with the lines is missing")?.id)
}

/// Draws a length and an area that `ci/print.py` finds on the paper, in the study with the
/// lines.
struct Measure;

/// 100 mm, away from the white lines.
const LENGTH: [[f64; 2]; 2] = [[28.0, 8.0], [228.0, 8.0]];
/// 40 x 32 mm.
const RECT: [[f64; 2]; 2] = [[140.5, 90.5], [220.5, 130.5]];
/// What has to be beside them on the screen.
const VALUES: [&str; 2] = ["Length 10.000 cm", "Area 12.800 cm\u{b2}"];

impl Step for Measure {
    fn name(&self) -> String {
        "measured".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.settings_mut().viewer.rois.color = [0.0, 1.0, 0.0];
        app.settings_mut().viewer.rois.opacity = 1.0;
        let study = study(app, 1)?;
        let view = app.open(study, None).ok_or("the study did not open")?;
        stage.view = Some(view);
        app.set_layout(view, 1, 1);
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
        let rois = stage.view_mut(app)?.rois_mut();
        if rois.on_image(0).len() == 2 {
            rois.set_tool(None);
            return Ok(!rois.is_unsaved() && rois.labels().len() == 2);
        }
        if !rois.is_described(0) {
            // The images are described from now on.
            rois.set_tool(Some(Tool::Select));
            return Ok(false);
        }
        rois.draw(0, Tool::Length, &LENGTH, false)?;
        rois.draw(0, Tool::Rect, &RECT, false)?;
        Ok(false)
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let rois = stage.view_mut(app)?.rois();
        let lines: Vec<String> = rois.labels().iter().flat_map(|l| l.lines.clone()).collect();
        for value in VALUES {
            if !lines.iter().any(|l| l == value) {
                return Err(format!("{value} is not on the screen"));
            }
        }
        stage.note = Some(VALUES.join(", "));
        // Behind the other tabs from now on.
        (stage.view, stage.tab) = (None, None);
        Ok(())
    }
}

/// As the button of the viewer does, for the study with the lines.
fn shown(app: &App) -> Result<Request, String> {
    let study = lines(app)?;
    let view = app.view_of(study).and_then(|id| app.view(id));
    let view = view.ok_or("the study is not open")?;
    let command = Command::Print {
        study,
        shown: Some(Box::new(view.save())),
    };
    Ok(Request::To(Kind::Print, command))
}

type Change = fn(&mut Rois) -> Result<(), String>;

/// Something is set by hand in the study with the lines, which `ci/print.py` finds on the paper
/// again.
struct Hand {
    name: &'static str,
    begin: Option<Change>,
    /// A text beside an ROI afterwards.
    says: &'static str,
}

impl Step for Hand {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = lines(app)?;
        // To the front.
        stage.view = app.open(study, None);
        stage.tab = None;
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
        let rois = stage.view_mut(app)?.rois_mut();
        if rois.tool().is_none() {
            rois.set_tool(Some(Tool::Select));
            return Ok(false);
        }
        if !rois.is_described(0) {
            return Ok(false);
        }
        if let Some(begin) = self.begin.take() {
            begin(rois)?;
            return Ok(false);
        }
        let lines = rois.labels().iter().flat_map(|l| &l.lines);
        let said = lines.into_iter().any(|l| l.contains(self.says));
        Ok(said && !rois.is_unsaved())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        stage.note = Some(self.says.into());
        stage.view_mut(app)?.rois_mut().set_tool(None);
        (stage.view, stage.tab) = (None, None);
        Ok(())
    }
}

/// The page with what [`Hand`] has done, in true size.
fn by_hand(names: [&'static str; 3], tab: u32, save: Work, done: Done) -> [Box<dyn Step>; 3] {
    let [open, page, file] = names;
    [
        Box::new(ShowTab::new(open, FeatureTab(Kind::Print, tab), shown)),
        step(
            page,
            tab,
            |page, _, _| {
                (page.form.rows, page.form.columns) = (1, 1);
                page.form.true_size = true;
                Ok(())
            },
            |page, _| Ok(page.pages() == 1),
        ),
        step(file, tab, save, done),
    ]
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
        Box::new(Measure),
        Box::new(ShowTab::new("ruler", tab(2), shown)),
        step(
            "true-size",
            2,
            |page, _, _| {
                (page.form.rows, page.form.columns) = (1, 1);
                page.form.true_size = true;
                Ok(())
            },
            |page, _| match page.about_rois().first() {
                Some(missing) => Err(missing.clone()),
                None => Ok(page.pages() == 1),
            },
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
        // Made by `ci/print.ps1`, with four pages on a sheet. It only answers questions.
        steps.push(step(
            "four-on-a-sheet",
            2,
            |page, cx, dir| {
                to_file(page, FOUR, dir.join("never.pdf"));
                page.report = None;
                page.choose_printer(cx);
                Ok(())
            },
            |page, _| {
                let Some(printer) = &page.printer else {
                    return Ok(false);
                };
                match printer.per_sheet {
                    PerSheet::Known(4) if !page.ready(Target::Printer) => Ok(true),
                    PerSheet::Known(4) => Err("true size is not refused".into()),
                    other => Err(format!("{other:?} instead of four pages on a sheet")),
                }
            },
        ));
        steps.push(step(
            "printer",
            2,
            |page, cx, dir| {
                to_file(page, PDF, dir.join("printed.pdf"));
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
                to_file(page, PDF, dir.join("printed-across.pdf"));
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
    // 0.4 and 0.64 mm in place of 0.5 and 0.8 mm: all is a fifth shorter.
    steps.push(Box::new(Hand {
        name: "calibrated-by-hand",
        begin: Some(|rois| {
            rois.replace_true_size([0.4, 0.64]);
            Ok(())
        }),
        says: "Length 8.000 cm calibrated by hand",
    }));
    steps.extend(by_hand(
        ["print-by-hand", "true-size-by-hand", "save-by-hand"],
        3,
        |page, cx, dir| {
            page.save_to(dir.join("by-hand.pdf"), cx);
            Ok(())
        },
        |page, dir| Ok(complete(page, 1)? && begun(&dir.join("by-hand.pdf"))),
    ));
    steps.push(Box::new(Hand {
        name: "size-of-the-file-again",
        begin: Some(|rois| {
            rois.take_calibration_back();
            Ok(())
        }),
        says: VALUES[0],
    }));
    // The area is black before.
    steps.push(Box::new(Hand {
        name: "values-changed",
        begin: Some(|rois| {
            rois.select_on(0, 1);
            rois.set_values_inside(600.0)
        }),
        says: viewer_engine::CHANGED,
    }));
    steps.extend(by_hand(
        ["print-changed", "true-size-changed", "save-changed"],
        4,
        |page, cx, dir| {
            page.save_to(dir.join("changed.pdf"), cx);
            Ok(())
        },
        |page, dir| Ok(complete(page, 1)? && begun(&dir.join("changed.pdf"))),
    ));
    steps
}

#[cfg(windows)]
fn to_file(page: &mut PrintPage, printer: &'static str, file: PathBuf) {
    let printer = crate::print::windows::ToFile { printer, file };
    page.printing = Some(std::sync::Arc::new(printer));
}

#[cfg(not(windows))]
fn to_file(_: &mut PrintPage, _: &'static str, _: PathBuf) {}
