//! Shutters: those of files, one that is set by hand, and both on paper. Data:
//! `examples/make_test_data/shutter.rs`.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::images::Glass;
use super::measure::{ui, widths};
use super::tools::Beside;
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureTab, Kind, Request};
use eframe::egui;
use viewer_engine::{Command as Do, Zoom};
use viewer_roi_tools::Tool;

type Steps = Vec<Box<dyn Step>>;

fn act(
    name: &'static str,
    begin: fn(&mut Stage, &mut App, &egui::Context) -> Result<(), String>,
    check: fn(&mut Stage, &mut App) -> Result<(), String>,
) -> Box<dyn Step> {
    Box::new(Act { name, begin, check })
}

fn toggle(stage: &Stage, app: &mut App, ctx: &egui::Context, tile: usize) -> Result<(), String> {
    let settings = app.settings_mut().viewer.clone();
    let view = stage.view_mut(app)?;
    view.activate(tile);
    view.toggle_shutter(&ui(ctx), &settings);
    Ok(())
}

fn expect(stage: &Stage, app: &App, wanted: [&[usize]; 2]) -> Result<(), String> {
    let found = stage.view(app).ok_or("no open study")?.covered();
    match found.each_ref().map(Vec::as_slice) == wanted {
        true => Ok(()),
        false => Err(format!("{found:?} are covered, not {wanted:?}")),
    }
}

/// Takes up the rectangle. What is known of an image is asked for only then.
struct ATool;

impl Step for ATool {
    fn name(&self) -> String {
        "a-tool".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let view = stage.view_mut(app)?;
        view.apply_to_all(&Do::SetRotation(0.0));
        view.activate(5);
        view.rois_mut().set_tool(Some(Tool::Rect));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let described = |s: &Stage| s.view(app).is_some_and(|v| v.rois().is_described(5));
        Ok(described(stage) && stage.settled(app))
    }
}

pub fn steps() -> Steps {
    let mut steps: Steps = vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((2, 3)),
            name: "shutters-of-the-files".into(),
        }),
        act(
            "all-are-on",
            |_, _, _| Ok(()),
            |stage, app| expect(stage, app, [&[0, 1, 2, 3, 4], &[]]),
        ),
        Box::new(Pixels),
        act(
            "turned",
            |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                let view = stage.view_mut(app)?;
                view.apply_to_all(&Do::SetZoom(Zoom::Fit));
                view.apply_to_all(&Do::SetRotation(0.4));
                Ok(())
            },
            |_, _| Ok(()),
        ),
        Box::new(Pixels),
        Box::new(ATool),
        act(
            "by-hand",
            |stage, app, ctx| {
                app.settings_mut().viewer.annotations = true;
                let view = stage.view_mut(app)?;
                view.apply_to_all(&Do::SetZoom(Zoom::Fit));
                let rois = view.rois_mut();
                rois.draw(5, Tool::Rect, &[[60.0, 40.0], [180.0, 140.0]], false)?;
                rois.select_on(5, 0);
                toggle(stage, app, ctx, 5)
            },
            |stage, app| expect(stage, app, [&[0, 1, 2, 3, 4, 5], &[5]]),
        ),
    ];
    widths(&mut steps);
    steps.extend([
        act(
            "next-image-too",
            |stage, app, _| {
                let view = stage.view_mut(app)?;
                // There is no magnifying glass while one is in use.
                view.rois_mut().set_tool(None);
                view.apply_to_all(&Do::GoTo(1));
                Ok(())
            },
            |stage, app| expect(stage, app, [&[0, 1, 2, 3, 4, 5], &[5]]),
        ),
        // Below what is said on the image, so that the glass is free.
        Box::new(Glass("shutter", 5, [0.35, 0.68])),
        act(
            "off-in-one",
            |stage, app, ctx| {
                app.settings_mut().viewer.annotations = true;
                stage.view_mut(app)?.magnify(false);
                toggle(stage, app, ctx, 1)
            },
            |stage, app| expect(stage, app, [&[0, 2, 3, 4, 5], &[5]]),
        ),
        Box::new(Beside("on-paper", FeatureTab(Kind::Print, 1), |view| {
            let command = Command::Print {
                study: view.study,
                shown: Some(Box::new(view.save())),
            };
            Some(Request::To(Kind::Print, command))
        })),
    ]);
    widths(&mut steps);
    steps.push(act(
        "setting-is-off",
        |stage, app, _| {
            stage.tab = None;
            let view = app.open_views().first().copied().ok_or("no view")?;
            let study = app.view(view).ok_or("no view")?.study;
            stage.view = app.open(study, None);
            app.settings_mut().viewer.shutter = false;
            Ok(())
        },
        // What was chosen for a tile stays.
        |stage, app| {
            app.settings_mut().viewer.shutter = true;
            expect(stage, app, [&[5], &[5]])
        },
    ));
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps
}
