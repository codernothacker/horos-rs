//! Steps for reports, from a study to a finished one and its next version. Needs LibreOffice.
//! Data: `examples/make_test_data/report.rs`.

use super::base::{Dock, ShowTab, TearOff};
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::report::{Info, Report, Wanted};
use eframe::egui;
use viewer_dicom_core::DicomFile;
use viewer_report::{Content, DateFormat, Day, default_template, fill, study_fields};

const TAB: u32 = 1;

type Work = Box<dyn FnMut(&mut App) -> Result<(), String>>;
type Done = Box<dyn FnMut(&mut App) -> Result<bool, String>>;

/// A step that is one command.
struct Do {
    name: &'static str,
    begin: Work,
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
    work: impl FnOnce(&mut Report, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| work(&mut f.report, cx));
    done.ok_or("the library is not open")?
}

fn want(app: &mut App, wanted: Wanted) -> Result<(), String> {
    with(app, |report, cx| {
        report.want(TAB, wanted, cx);
        Ok(())
    })
}

/// The newest draft of the study.
fn draft(report: &Report) -> Option<Info> {
    let uid = report.pages.get(&TAB)?.uid();
    report.of_study(uid.as_deref()).into_iter().next()
}

fn convert(app: &mut App) -> Result<(), String> {
    with(app, |report, cx| {
        if (report.office)().is_none() {
            return Err("this part needs LibreOffice".into());
        }
        let draft = draft(report).ok_or("no draft")?.id;
        let is_closed = false;
        report.want(TAB, Wanted::Convert { draft, is_closed }, cx);
        Ok(())
    })
}

/// The user sees the PDF, and it has the right name and ID.
fn looked(app: &mut App) -> Result<bool, String> {
    with(app, |report, _| {
        let page = report.pages.get(&TAB).ok_or("the tab is closed")?;
        match page.may_finish() {
            true => Ok(true),
            false => Err("the PDF is not shown, or does not name the patient".into()),
        }
    })
}

/// With this many versions, of which the last is in force.
fn finished(app: &mut App, count: usize) -> Result<bool, String> {
    with(app, |report, _| {
        let page = report.pages.get(&TAB).ok_or("the tab is closed")?;
        if page.done != Some(count as u32) || page.versions.len() != count {
            return Ok(false);
        }
        let replaced = page.versions.iter().filter(|v| v.replaced).count();
        let open = draft(report).is_none_or(|d| d.open);
        match (replaced, open) {
            (n, false) if n + 1 == count => Ok(true),
            is => Err(format!("replaced versions, still a draft: {is:?}")),
        }
    })
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let show = ShowTab::new("report", FeatureTab(Kind::Report, TAB), |app| {
        let study = app.browser.row(0).ok_or("no study")?.id;
        Ok(Request::To(Kind::Report, Command::Reports(study)))
    });
    let keys = step("report-key-images", key_images, |_| Ok(true));
    vec![
        keys,
        Box::new(show),
        Box::new(TearOff(1)),
        Box::new(Dock(1)),
        step(
            "report-new",
            |app| {
                let replaces = Vec::new();
                want(app, Wanted::New { replaces })
            },
            |app| with(app, |report, _| Ok(draft(report).is_some())),
        ),
        step("report-pdf", convert, looked),
        // The key images with their ROIs.
        step(
            "report-pdf-page-2",
            |app| want(app, Wanted::Page(1)),
            |app| {
                with(app, |report, _| {
                    let page = report.pages.get(&TAB).ok_or("the tab is closed")?;
                    Ok(page.page() == Some(1))
                })
            },
        ),
        step(
            "report-finished",
            |app| want(app, Wanted::Finish),
            |app| finished(app, 1),
        ),
        // As the word processor of the user would.
        step(
            "report-saved",
            |app| {
                let draft = with(app, |report, _| draft(report).ok_or("no draft".into()))?;
                let new = draft.document.with_extension("tmp");
                let written = std::fs::write(&new, another(app)?);
                written.map_err(|e| e.to_string())?;
                std::fs::rename(&new, &draft.document).map_err(|e| e.to_string())
            },
            |app| {
                with(app, |report, _| {
                    Ok(draft(report).is_some_and(|d| d.kept.len() == 2 && d.open))
                })
            },
        ),
        step("report-pdf-again", convert, looked),
        step(
            "report-second-version",
            |app| want(app, Wanted::Finish),
            |app| finished(app, 2),
        ),
        step(
            "report-in-the-list",
            |app| {
                app.show_studies();
                Ok(())
            },
            |app| {
                let row = app.browser.row(0).cloned();
                let state = row.map(|row| with(app, |r, _| Ok(r.states.of(&row))));
                Ok(state.transpose()? == Some("Finished"))
            },
        ),
    ]
}

fn key_images(app: &mut App) -> Result<(), String> {
    let study = app.browser.row(0).ok_or("no study")?.id;
    with(app, |_, cx| {
        let library = cx.services.library;
        let series = library.series(study).map_err(|e| e.to_string())?;
        let series = series.iter().find(|s| s.frame_count > 0);
        let frames = library.frame_entries(series.ok_or("no images")?.id);
        let frames = frames.map_err(|e| e.to_string())?;
        for frame in [3, 11] {
            let entry = frames.get(frame).ok_or("an image is missing")?;
            let set = library.set_key_image(entry.image, entry.source.frame, true);
            set.map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

/// Another text about the same patient.
fn another(app: &mut App) -> Result<Vec<u8>, String> {
    let study = app.browser.row(0).ok_or("no study")?.id;
    let files = with(app, |_, cx| {
        let files = cx.services.library.study_files(study);
        files.map_err(|e| e.to_string())
    })?;
    let image = files.iter().find(|f| f.has_pixels).ok_or("no images")?;
    let image = DicomFile::open(&image.path).map_err(|e| e.to_string())?;
    let day = Day::new(2026, 12, 24).ok_or("no such day")?;
    let mut fields = study_fields(&image, 24, day, DateFormat::default());
    fields.insert("institutionName".into(), "Saved again".into());
    let content = Content {
        fields,
        ..Content::default()
    };
    let filled = default_template().and_then(|t| fill(&t, &content));
    Ok(filled.map_err(|e| e.to_string())?.odt)
}
