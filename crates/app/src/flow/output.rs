//! Steps for what leaves the program: film on a DICOM printer, raw data, and the list of
//! studies as text. Data: `examples/make_test_data/output.rs`.
//!
//! `crates/dicom-print/examples/test_printer.rs` runs on this computer, with its ports in
//! `VIEWER_FLOW_PRINTER_PORT` and `VIEWER_FLOW_FULL_PRINTER_PORT`. No real printer is asked.

use super::base::ShowTab;
use super::browser::{Do as InList, idle};
use super::data::{File, Size, Yes, one_more, raw_is_seen, saved};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::browser::View;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::media::Page;
use crate::media::raw_page::RawPage;
use crate::print::page::{PrintPage, Report, Target};
use eframe::egui;
use std::path::Path;
use viewer_dicom_print::{FilmSize, Printer};
use viewer_library::StudyId;

const FILM: FeatureTab = FeatureTab(Kind::Print, 1);
const RAW: FeatureTab = FeatureTab(Kind::Media, 1);
const EXPORTED: &str = "raw";
const LIST: &str = "list.csv";

type Begin = fn(&mut App, &Path) -> Result<(), String>;
type End = fn(&mut App) -> Result<Option<String>, String>;

struct Do(&'static str, Begin, End);

impl Step for Do {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.1)(app, &stage.dir)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let done = (self.2)(app)?.filter(|_| stage.settled(app));
        let ready = done.is_some();
        stage.note = done.or(stage.note.take());
        Ok(ready)
    }
}

/// Another width, when the tab has followed too.
struct Wide(Size);

impl Step for Wide {
    fn resizes(&self) -> bool {
        self.0.resizes()
    }

    fn name(&self) -> String {
        self.0.name()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        self.0.begin(stage, app, ctx)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        Ok(self.0.done(stage, app, ctx)? && stage.settled(app))
    }
}

/// Back to the list, away from the tab.
struct Leave;

impl Step for Leave {
    fn name(&self) -> String {
        "table".into()
    }

    /// Another view of the list, in a wide window.
    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = None;
        app.settings_mut().browser.view = View::Table;
        app.show_studies();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(idle(app)?.is_some())
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        app.browser.close_notes();
        Ok(())
    }
}

fn film<R>(
    app: &mut App,
    work: impl FnOnce(&mut PrintPage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.print.pages.get_mut(&FILM.1) {
        Some(page) => work(page, cx),
        None => Err("the film is missing".into()),
    });
    done.ok_or("the library is not open")?
}

fn raw<R>(
    app: &mut App,
    work: impl FnOnce(&mut RawPage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.media.pages.get_mut(&RAW.1) {
        Some(Page::Raw(page)) => work(page, cx),
        _ => Err("the export is missing".into()),
    });
    done.ok_or("the library is not open")?
}

fn volume(app: &App) -> Result<StudyId, String> {
    let mut rows = (0..2).filter_map(|i| app.browser.row(i));
    let row = rows.find(|r| r.image_count == 16);
    Ok(row.ok_or("the study with the volume is missing")?.id)
}

fn port(name: &str) -> Result<u16, String> {
    let text = std::env::var(name).map_err(|_| format!("{name} is not set"))?;
    text.parse().map_err(|_| format!("{name} is no port"))
}

fn printer(name: &str, port: u16) -> Printer {
    Printer {
        name: name.into(),
        host: "127.0.0.1".into(),
        port,
        ae_title: "PRINTER".into(),
        our_ae_title: "VIEWER".into(),
        film: FilmSize::In8x10,
        dpi: 150.0,
        ..Printer::default()
    }
}

/// The page can be used, and nothing is wrong with it.
fn good(app: &mut App) -> Result<Option<String>, String> {
    film(app, |page, _| match page.trouble() {
        Some(why) => Err(why.into()),
        None => Ok(Some(format!("{} pages", page.pages()))),
    })
}

fn answers(app: &mut App) -> Result<Option<String>, String> {
    film(app, |page, _| {
        let editor = page.editor.as_ref().ok_or("the form is closed")?;
        match &editor.checked {
            Some(Err(why)) => Err(why.clone()),
            Some(Ok(_)) => Ok(Some("the printer answers".into())),
            None => Ok(None),
        }
    })
}

/// The films are those that are wanted, and the printer has them all.
fn printed(app: &mut App) -> Result<Option<String>, String> {
    film(app, |page, _| match &page.report {
        Some(Report::Printed { pages: 4, .. }) => Ok(Some("4 films".into())),
        Some(other) => Err(format!("{other:?}")),
        None => Ok(None),
    })
}

fn failed(app: &mut App) -> Result<Option<String>, String> {
    film(app, |page, _| match &page.report {
        Some(Report::Failed(why)) if why.contains("Page 1 was accepted") => Ok(Some(why.clone())),
        Some(other) => Err(format!("{other:?}")),
        None => Ok(None),
    })
}

fn exported(app: &mut App) -> Result<Option<String>, String> {
    raw(app, |page, _| {
        if let Some(why) = &page.wrong {
            return Err(why.clone());
        }
        let Some(outcome) = &page.outcome else {
            return Ok(None);
        };
        match (&outcome.stopped, outcome.missing, outcome.files.len()) {
            (None, 0, 3) => Ok(Some("3 files".into())),
            is => Err(format!("stopped, missing, files: {is:?}")),
        }
    })
}

fn asks_for_list(app: &mut App) -> Result<Option<String>, String> {
    match app.browser.list_dialog() {
        Some(_) => idle(app),
        None => Err("the question is not open".into()),
    }
}

/// Three studies below the titles, and the formula is none.
struct Look;

impl Step for Look {
    fn name(&self) -> String {
        "list-in-file".into()
    }

    fn begin(&mut self, stage: &mut Stage, _: &mut App, _: &egui::Context) -> Result<(), String> {
        let text = std::fs::read_to_string(stage.dir.join(LIST)).map_err(|e| e.to_string())?;
        match (text.lines().count(), text.contains("\"'=2+5\"")) {
            (4, true) => Ok(()),
            is => Err(format!("lines, formula is text: {is:?}")),
        }
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(idle(app)?.is_some())
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let wide = |width| -> Box<dyn Step> { Box::new(Wide(Size(width))) };
    let show_film = ShowTab::new("film", FILM, |app| {
        let (study, shown) = (volume(app)?, None);
        Ok(Request::To(Kind::Print, Command::Print { study, shown }))
    });
    let show_raw = ShowTab::new("raw-export", RAW, |app| {
        let command = Command::ExportRaw(vec![volume(app)?]);
        Ok(Request::To(Kind::Media, command))
    });
    vec![
        // Film
        Box::new(show_film),
        step(
            "film-printer",
            |app, _| {
                let port = port("VIEWER_FLOW_PRINTER_PORT")?;
                film(app, |page, cx| {
                    page.edit(None);
                    let editor = page.editor.as_mut().ok_or("no form")?;
                    editor.printer = printer("Film printer", port);
                    page.check_printer(cx);
                    Ok(())
                })
            },
            answers,
        ),
        wide(2752.0),
        wide(1600.0),
        wide(1000.0),
        step(
            "film-preview",
            |app, _| {
                film(app, |page, cx| {
                    page.save_printer(cx);
                    (page.form.rows, page.form.columns) = (2, 2);
                    Ok(())
                })
            },
            good,
        ),
        wide(2752.0),
        wide(1600.0),
        step(
            "film-printed",
            |app, _| {
                film(app, |page, cx| {
                    page.start(Target::Printer, cx);
                    Ok(())
                })
            },
            printed,
        ),
        wide(1000.0),
        step(
            "film-without-name",
            |app, _| {
                film(app, |page, _| {
                    page.patient = false;
                    Ok(())
                })
            },
            |app| {
                film(app, |page, _| match page.ready(Target::Printer) {
                    true => Err("a film without a name could be printed".into()),
                    false => Ok(Some(String::new())),
                })
            },
        ),
        step(
            "film-other-printer",
            |app, _| {
                let port = port("VIEWER_FLOW_FULL_PRINTER_PORT")?;
                film(app, |page, cx| {
                    page.patient = true;
                    page.edit(None);
                    let editor = page.editor.as_mut().ok_or("no form")?;
                    editor.printer = printer("Printer with a full queue", port);
                    page.save_printer(cx);
                    Ok(())
                })
            },
            good,
        ),
        step(
            "film-failed",
            |app, _| {
                film(app, |page, cx| {
                    page.start(Target::Printer, cx);
                    Ok(())
                })
            },
            failed,
        ),
        wide(1600.0),
        // Raw data
        Box::new(show_raw),
        step(
            "raw-choices",
            |app, dir| {
                raw(app, |page, _| {
                    let _ = std::fs::remove_dir_all(dir.join(EXPORTED));
                    page.picked(&std::path::absolute(dir).map_err(|e| e.to_string())?);
                    page.name = EXPORTED.into();
                    page.patient = true;
                    Ok(())
                })
            },
            |_| Ok(Some(String::new())),
        ),
        wide(2752.0),
        wide(1600.0),
        wide(1000.0),
        step(
            "raw-exported",
            |app, _| {
                raw(app, |page, cx| {
                    page.patient = false;
                    page.start(cx);
                    Ok(())
                })
            },
            exported,
        ),
        wide(1600.0),
        Box::new(Leave),
        Box::new(File(
            "raw-comes-back",
            |app, dir| {
                app.browser
                    .open_raw(dir.join(EXPORTED).join("Series 1.raw"));
                Ok(())
            },
            raw_is_seen,
        )),
        wide(1000.0),
        Box::new(Yes("raw-imported", one_more)),
        // The list
        Box::new(InList(
            "list-as-text",
            |app| {
                app.browser.ask_save_list();
                Ok(())
            },
            asks_for_list,
        )),
        wide(2752.0),
        wide(1600.0),
        wide(1000.0),
        Box::new(File(
            "list-saved",
            |app, dir| {
                app.browser.save_list(dir.join(LIST));
                Ok(())
            },
            saved,
        )),
        Box::new(Look),
    ]
}
