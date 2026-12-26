//! Region growing and changed pixel values in all phases of a series in time, and a grown region
//! as a new series.

use super::base::OpenStudy;
use super::measure::{says, show, widths};
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use eframe::egui;
use viewer_roi_tools::Tool;

type Steps = Vec<Box<dyn Step>>;

/// The disc of made-up images.
const MIDDLE: [f64; 2] = [120.0, 90.0];

fn act(
    name: &'static str,
    begin: fn(&mut Stage, &mut App, &egui::Context) -> Result<(), String>,
    check: fn(&mut Stage, &mut App) -> Result<(), String>,
) -> Box<dyn Step> {
    Box::new(Act { name, begin, check })
}

fn go(stage: &mut Stage, app: &mut App, image: usize) -> Result<(), String> {
    let rois = stage.view_mut(app)?.rois_mut();
    rois.go_to_image(image)
        .ok_or_else(|| "no such image".into())
}

/// A region is there.
struct Grown(&'static str);

impl Step for Grown {
    fn name(&self) -> String {
        self.0.into()
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let view = stage.view(app).ok_or("no open study")?;
        Ok(view.rois().has_region() && stage.settled(app))
    }
}

/// The new series is on the screen.
struct Saved;

impl Step for Saved {
    fn name(&self) -> String {
        "region-as-a-new-series".into()
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let view = stage.view(app).ok_or("no open study")?;
        if let Some(Err(why)) = &view.rois().saving_series().said {
            return Err(why.clone());
        }
        let mut rows = view.series_rows().iter();
        let new = rows.find(|s| s.description.starts_with("Region growing"));
        let Some(new) = new.map(|s| s.id) else {
            return Ok(false);
        };
        if view.tile_series(0) != Some(new) {
            let id = stage.view.ok_or("no open study")?;
            stage.view_mut(app)?.rois_mut().end_growing();
            app.with_view(id, |v, s| v.show_series(0, new, s));
            return Ok(false);
        }
        Ok(stage.settled(app))
    }
}

pub fn steps() -> Steps {
    let mut steps: Steps = vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "study".into(),
        }),
        act(
            "a-series-in-time",
            |stage, app, _| show(stage, app, "Dynamic"),
            |_, _| Ok(()),
        ),
        act(
            "growing-in-all-phases",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.set_tool(Some(Tool::Select));
                rois.grow_in_time(0, MIDDLE, 10.0)
            },
            |_, _| Ok(()),
        ),
        Box::new(Grown("regions-in-all-phases")),
    ];
    widths(&mut steps);
    let more: Steps = vec![
        act(
            "region-in-the-third-phase",
            |stage, app, _| go(stage, app, 9),
            |stage, app| match stage.view(app).map(|v| v.rois().has_region()) {
                Some(true) => Ok(()),
                _ => Err("no region".into()),
            },
        ),
        act(
            "save-the-region",
            |stage, app, _| stage.view_mut(app)?.rois_mut().save_grown(),
            |_, _| Ok(()),
        ),
        Box::new(Saved),
        act(
            "the-original-again",
            |stage, app, _| show(stage, app, "Dynamic"),
            |_, _| Ok(()),
        ),
        act(
            "the-second-slice",
            |stage, app, _| go(stage, app, 1),
            |_, _| Ok(()),
        ),
        act(
            "a-rectangle-in-the-first-phase",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(0, Tool::Rect, &[[30.0, 20.0], [80.0, 60.0]], false)
            },
            |stage, app| says(stage, app, "Mean"),
        ),
        act(
            "values-in-all-phases",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.start_pixels_in_time(150.0);
                Ok(())
            },
            |_, _| Ok(()),
        ),
    ];
    steps.extend(more);
    widths(&mut steps);
    let more: Steps = vec![
        act(
            "values-are-set",
            |stage, app, _| {
                stage.view_mut(app)?.rois_mut().press_set();
                Ok(())
            },
            |stage, app| match stage.view(app).and_then(|v| v.rois().said_of_pixels()) {
                Some(Ok(text)) if text.contains("on 3 images") => Ok(()),
                said => Err(format!("{said:?}")),
            },
        ),
        act(
            "also-in-the-third-phase",
            |stage, app, _| go(stage, app, 9),
            |_, _| Ok(()),
        ),
    ];
    steps.extend(more);
    steps
}
