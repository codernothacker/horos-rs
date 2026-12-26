//! Steps for what is handed on: pictures that become images of the study. Data:
//! `examples/make_test_data/handout.rs`.

use super::data::Size;
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{FeatureContext, FeatureTab, Kind, Request};
use crate::movie::{MoviePage, ask_marked};
use eframe::egui;
use viewer_engine::Command as Change;
use viewer_library::StudyId;
use viewer_roi_tools::Tool;

type Begin = fn(&mut App, &mut Stage) -> Result<(), String>;
/// What the report says, as soon as it is done.
type End = fn(&mut App) -> Result<Option<String>, String>;

struct Do(&'static str, Begin, End);

impl Step for Do {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.1)(app, stage)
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

/// The tilted slices with a measurement on the third of them, which is turned.
struct Measured;

const LENGTH: [[f64; 2]; 2] = [[8.0, 12.0], [50.0, 30.0]];

impl Step for Measured {
    fn name(&self) -> String {
        "measured".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = study(app)?;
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
        let view = stage.view_mut(app)?;
        let rois = view.rois_mut();
        if rois.on_image(0).len() == 1 {
            rois.set_tool(None);
            return Ok(!rois.is_unsaved());
        }
        view.apply(Change::GoTo(2));
        let rois = view.rois_mut();
        if !rois.is_described(0) {
            rois.set_tool(Some(Tool::Select));
            return Ok(false);
        }
        rois.draw(0, Tool::Length, &LENGTH, false)?;
        view.apply(Change::SetRotation(20.0));
        Ok(false)
    }
}

fn study(app: &App) -> Result<StudyId, String> {
    let mut rows = (0..2).filter_map(|i| app.browser.row(i));
    let row = rows.find(|r| r.patient_id == "EX-6200");
    Ok(row.ok_or("the study is missing")?.id)
}

fn page<R>(
    app: &mut App,
    work: impl FnOnce(&mut MoviePage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.movie.pages.values_mut().last() {
        Some(page) => work(page, cx),
        None => Err("the tab is missing".into()),
    });
    done.ok_or("the library is not open")?
}

fn capture(app: &mut App, stage: &mut Stage) -> Result<(), String> {
    let command = stage.view_mut(app)?.capture(true);
    let command = command.ok_or("the viewer has no images")?;
    stage.view = None;
    stage.tab = Some(FeatureTab(Kind::Movie, 1));
    app.request(Request::To(Kind::Movie, command));
    Ok(())
}

fn marked(app: &mut App, stage: &mut Stage) -> Result<(), String> {
    let study = study(app)?;
    stage.tab = Some(FeatureTab(Kind::Movie, 2));
    app.request(ask_marked(study, None));
    Ok(())
}

fn ready(app: &mut App) -> Result<Option<String>, String> {
    page(app, |page, _| match (page.settled(), page.trouble()) {
        (false, _) => Ok(None),
        (true, Some(why)) => Err(why.into()),
        (true, None) => Ok(Some(format!("{} pictures", page.count()))),
    })
}

fn save(app: &mut App, _: &mut Stage) -> Result<(), String> {
    page(app, |page, cx| {
        page.save_in_study(cx);
        Ok(())
    })
}

fn stored(app: &mut App) -> Result<Option<String>, String> {
    page(app, |page, _| match (&page.stored, page.settled()) {
        (Some(Err(why)), _) => Err(why.clone()),
        (Some(Ok(stored)), true) if stored.missing == 0 => Ok(Some(format!("{stored:?}"))),
        (Some(Ok(stored)), true) => Err(format!("{stored:?}")),
        _ => Ok(None),
    })
}

/// The new image, as the viewer shows it.
struct New;

impl Step for New {
    fn name(&self) -> String {
        "new-image".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = None;
        let study = study(app)?;
        stage.view = Some(app.open(study, None).ok_or("the study did not open")?);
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
        let id = stage.view.ok_or("no view")?;
        let rows = stage.view_mut(app)?.series_rows();
        let new = |r: &&viewer_library::SeriesRow| r.description.starts_with("Picture: ");
        let new = rows.iter().find(new).ok_or("the series is missing")?.id;
        let shown = stage.view_mut(app)?.active().map(|c| c.row.id);
        if shown == Some(new) {
            return Ok(true);
        }
        app.with_view(id, |v, s| v.show_series(0, new, s));
        Ok(false)
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let content = stage.view_mut(app)?.active().ok_or("no image")?;
        let place = content.header().and_then(|h| h.geometry);
        stage.note = Some(format!("{:?}", place.ok_or("it has no place")?.origin));
        Ok(())
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let wide = |points| -> Box<dyn Step> { Box::new(Wide(Size(points))) };
    vec![
        Box::new(Measured),
        step("image-as-dicom", capture, ready),
        wide(2752.0),
        wide(1600.0),
        wide(1000.0),
        step("image-in-study", save, stored),
        wide(1600.0),
        step("rois-and-key-images", marked, ready),
        wide(1000.0),
        Box::new(New),
        wide(1600.0),
    ]
}
