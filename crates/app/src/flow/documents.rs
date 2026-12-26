//! Structured reports as text. Data: `examples/make_test_data/documents.rs`.

use super::base::ShowTab;
use super::measure::widths;
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::documents::{self, DocumentPage};
use crate::feature::{FeatureTab, Kind};
use eframe::egui;

type Check = Result<(), String>;

fn page(app: &mut App) -> Result<&mut DocumentPage, String> {
    let page = app.features.documents.pages.values_mut().last();
    page.ok_or_else(|| "the tab is missing".into())
}

fn title(app: &mut App) -> Result<String, String> {
    Ok(page(app)?.title().to_owned())
}

/// Turns to the document with a title.
struct TurnTo {
    name: &'static str,
    title: &'static str,
    at: usize,
}

impl Step for TurnTo {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Check {
        page(app)?.go_to(0);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) || !page(app)?.settled() {
            return Ok(false);
        }
        if title(app)? == self.title {
            return Ok(true);
        }
        self.at += 1;
        if self.at >= page(app)?.count() {
            return Err(format!("no document {}", self.title));
        }
        page(app)?.go_to(self.at);
        Ok(false)
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let turn = |name, title| Box::new(TurnTo { name, title, at: 0 }) as Box<dyn Step>;
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(ShowTab::new(
            "documents",
            FeatureTab(Kind::Documents, 1),
            |app| {
                let mut rows = (0..3).filter_map(|i| app.browser.row(i));
                let with = |r: &&viewer_library::StudyRow| r.modalities.iter().any(|m| m == "SR");
                let study = rows.find(with).ok_or("the study is missing")?;
                Ok(documents::ask(study.id, None))
            },
        )),
        turn("a-report", "Chest CT Report"),
    ];
    widths(&mut steps);
    steps.extend([
        turn("a-long-one", "Long Report"),
        Box::new(Act {
            name: "at-its-end",
            begin: |_, app, _| {
                let page = page(app)?;
                page.scroll_to(page.height());
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        turn("key-objects", "For Referring Provider"),
        turn("a-pdf", "Letter with two pages"),
        Box::new(Act {
            name: "the-question",
            begin: |_, app, _| {
                page(app)?.copying.asks = true;
                Ok(())
            },
            check: |_, app| {
                let page = page(app)?;
                // Windows draws the pages. Elsewhere the page says that it cannot.
                match (cfg!(windows), page.pages(), page.no_picture()) {
                    (true, 2, None) | (false, _, Some(_)) => Ok(()),
                    (_, pages, why) => Err(format!("{pages} pages, {why:?}")),
                }
            },
        }),
    ]);
    widths(&mut steps);
    steps.extend([
        Box::new(Act {
            name: "merged-by-hand",
            begin: |_, app, _| {
                let library = app.library().ok_or("no library")?.clone();
                let mut rows = (0..3).filter_map(|i| app.browser.row(i));
                let other = rows
                    .find(|r| r.patient_id == "EX-9921")
                    .ok_or("no study")?
                    .id;
                let series = library.series(other).map_err(|e| e.to_string())?;
                let reports = series
                    .iter()
                    .find(|s| documents::may_have(s))
                    .ok_or("no report")?;
                let page = page(app)?;
                library
                    .merge_studies(page.study, &[other])
                    .map_err(|e| e.to_string())?;
                page.show(Some(reports.id));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        turn("of-another-patient", "Report of Another"),
        turn("back-to-the-report", "Chest CT Report"),
        Box::new(Act {
            name: "the-image-it-names",
            begin: |stage, app, _| {
                let rows = page(app)?.rows();
                let way = rows.iter().find(|r| r.name == "Measured on");
                let way = way.and_then(|r| r.way.clone()).ok_or("no way")?;
                let study = way.study;
                app.request(DocumentPage::request(&way));
                stage.tab = None;
                stage.view = app.open(study, None);
                Ok(())
            },
            check: |stage, app| {
                let content = stage.view(app).and_then(|v| v.active()).ok_or("no image")?;
                match content.viewport.state().frame {
                    6 => Ok(()),
                    other => Err(format!("image {} is shown", other + 1)),
                }
            },
        }),
    ]);
    widths(&mut steps);
    steps
}
