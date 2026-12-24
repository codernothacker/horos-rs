//! Steps for films out of a series. Data: `examples/make_test_data/print.rs`.
//!
//! Where Windows has no encoder the last film becomes images, and the report says so.

use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{FeatureContext, FeatureTab, Kind, Request};
use crate::movie::{Extent, Format, Height, MoviePage};
use crate::timing::Action;
use eframe::egui;
use std::path::{Path, PathBuf};
use viewer_engine::Command as Change;
use viewer_roi_tools::Tool;
use viewer_video::encode::written;

type Work = fn(&mut MoviePage, &mut FeatureContext, &Path) -> Result<(), String>;
type Check = fn(&MoviePage, &Path) -> Result<String, String>;

const TAB: FeatureTab = FeatureTab(Kind::Movie, 1);
const IMAGES: FeatureTab = FeatureTab(Kind::Movie, 2);
/// Away from the number in the middle of the images.
const LENGTH: [[f64; 2]; 2] = [[12.0, 14.0], [44.0, 14.0]];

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

/// Printers and encoders want the whole path.
fn folder(stage: &Stage) -> Result<PathBuf, String> {
    std::path::absolute(&stage.dir).map_err(|e| e.kind().to_string())
}

/// The numbered series in a viewer, with a measurement on the first image.
struct Show;

impl Step for Show {
    fn name(&self) -> String {
        "measured".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let rows = (0..2).filter_map(|i| app.browser.row(i));
        let mut rows = rows.filter(|r| r.image_count == 24);
        let study = rows.next().ok_or("the study is missing")?.id;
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
        if !rois.is_described(0) {
            rois.set_tool(Some(Tool::Select));
            return Ok(false);
        }
        rois.draw(0, Tool::Length, &LENGTH, false)?;
        view.apply(Change::GoTo(0));
        Ok(false)
    }
}

struct Open;

impl Step for Open {
    fn name(&self) -> String {
        "movie-export".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let command = stage.view_mut(app)?.movie(10.0);
        let command = command.ok_or("the viewer has no images")?;
        // It gives its images back while the other tab is in front.
        stage.view = None;
        stage.tab = Some(TAB);
        app.request(Request::To(Kind::Movie, command));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if app.feature_window(TAB).is_none() || !stage.settled(app) {
            return Ok(false);
        }
        page(app, |page, _| Ok(page.settled() && page.count() == 24))
    }
}

/// "Export to JPEG" of the image in front.
struct OpenImages;

impl Step for OpenImages {
    fn name(&self) -> String {
        "export-to-jpeg".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let id = *app.open_views().first().ok_or("no open study")?;
        let view = app.view_mut(id).ok_or("no open study")?;
        let command = view.images(Format::Jpeg);
        let command = command.ok_or("the viewer has no images")?;
        stage.tab = Some(IMAGES);
        app.request(Request::To(Kind::Movie, command));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if app.feature_window(IMAGES).is_none() || !stage.settled(app) {
            return Ok(false);
        }
        page(app, |page, _| Ok(page.settled() && page.count() == 1))
    }
}

struct Do {
    name: &'static str,
    work: Work,
    check: Check,
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let dir = folder(stage)?;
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
        let dir = folder(stage)?;
        stage.note = Some(page(app, |page, _| (self.check)(page, &dir))?);
        Ok(())
    }
}

fn step(name: &'static str, work: Work, check: Check) -> Box<dyn Step> {
    Box::new(Do { name, work, check })
}

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(Show),
        Box::new(Open),
        step(
            "a-part-of-it",
            |page, _, _| {
                (page.form.first, page.form.last) = (3, 20);
                page.form.height = Height::P720;
                page.form.rate = 12.5;
                page.at = 5;
                Ok(())
            },
            |page, _| match page.count() {
                18 => Ok("18 images".into()),
                n => Err(format!("{n} images")),
            },
        ),
        step(
            "saved-as-images",
            |page, _, _| {
                page.form.format = Format::Png;
                (page.form.first, page.form.last) = (1, 24);
                page.at = 0;
                Ok(())
            },
            |page, _| Ok(format!("{} images", page.count())),
        ),
        step(
            "images-in-a-folder",
            |page, cx, dir| {
                page.save_to(dir.to_owned(), cx);
                Ok(())
            },
            |page, dir| {
                let saved = page.report.clone().ok_or("no report")?;
                let saved = saved.map_err(|e| e.to_string())?;
                let first = dir.join("Movie").join("0001.png");
                match (saved.pictures, saved.missing, first.exists()) {
                    (24, 0, true) => Ok("24 images".into()),
                    other => Err(format!("{other:?}")),
                }
            },
        ),
        step(
            "saved-as-mp4",
            |page, cx, dir| {
                if page.form.format == Format::Png && viewer_video::encode::can_encode().is_ok() {
                    page.form.format = Format::Mp4;
                }
                page.save_to(dir.join("movie.mp4"), cx);
                Ok(())
            },
            |page, dir| {
                if let Err(e) = viewer_video::encode::can_encode() {
                    return Ok(format!("MP4 NOT TESTED: {e}"));
                }
                let saved = page.report.clone().ok_or("no report")?;
                saved.map_err(|e| e.to_string())?;
                let film = written(&dir.join("movie.mp4")).map_err(|e| e.to_string())?;
                match film.pictures {
                    24 if (film.seconds - 1.92).abs() < 0.01 => Ok(format!("{film:?}")),
                    _ => Err(format!("{film:?}")),
                }
            },
        ),
        Box::new(OpenImages),
        step(
            "one-jpeg",
            |page, cx, dir| {
                page.save_to(dir.join("one.jpg"), cx);
                Ok(())
            },
            |page, dir| {
                let saved = page.report.clone().ok_or("no report")?;
                saved.map_err(|e| e.to_string())?;
                let read = image::open(dir.join("one.jpg")).map_err(|e| e.to_string())?;
                Ok(format!("{} x {} pixels", read.width(), read.height()))
            },
        ),
        step(
            "all-of-the-study",
            |page, _, _| {
                page.form.extent = Extent::Study;
                page.form.format = Format::Tiff;
                page.form.height = Height::File;
                Ok(())
            },
            |page, _| Ok(format!("{} images", page.count())),
        ),
        step(
            "as-tiff-in-folders",
            |page, cx, dir| {
                page.save_to(dir.to_owned(), cx);
                Ok(())
            },
            |page, dir| {
                let saved = page.report.clone().ok_or("no report")?;
                let saved = saved.map_err(|e| e.to_string())?;
                match (saved.pictures, saved.missing, dir.join("Images").is_dir()) {
                    (n, 0, true) if n >= 24 => Ok(format!("{n} images")),
                    other => Err(format!("{other:?}")),
                }
            },
        ),
    ]
}
