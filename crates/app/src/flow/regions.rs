//! What is made of ROIs: histogram, plot, layer, one brush of several, the repulsor, and files
//! that Horos can load. Data: those of the part "roi".

use super::base::OpenStudy;
use super::measure::{says, show, ui, widths};
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::roi::GraphKind;
use eframe::egui;
use std::path::PathBuf;
use viewer_engine::Command;
use viewer_roi::Shape;
use viewer_roi_tools::Tool;

type Steps = Vec<Box<dyn Step>>;

fn act(
    name: &'static str,
    begin: fn(&mut Stage, &mut App, &egui::Context) -> Result<(), String>,
    check: fn(&mut Stage, &mut App) -> Result<(), String>,
) -> Box<dyn Step> {
    Box::new(Act { name, begin, check })
}

fn nothing(_: &mut Stage, _: &mut App) -> Result<(), String> {
    Ok(())
}

pub fn steps() -> Steps {
    let mut steps: Steps = vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "study".into(),
        }),
        act(
            "slices",
            |stage, app, _| {
                show(stage, app, "Slices")?;
                stage.view_mut(app)?.apply(Command::GoTo(0));
                Ok(())
            },
            nothing,
        ),
        act(
            "an-oval",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(0, Tool::Oval, &[[100.0, 60.0], [135.0, 85.0]], false)
            },
            |stage, app| kinds(stage, app, &["Oval"]),
        ),
        act(
            "histogram",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.select_on(0, 0);
                rois.start_graph(GraphKind::Histogram);
                Ok(())
            },
            // As many as the statistics have counted.
            |stage, app| {
                let rois = stage.view(app).ok_or("no open study")?.rois();
                let text = rois.graph_text().ok_or("no histogram")?;
                says(stage, app, &format!("  {text}"))
            },
        ),
    ];
    widths(&mut steps);
    let more: Steps = vec![
        act(
            "a-line",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.close_panels();
                rois.draw(0, Tool::Length, &[[30.0, 30.0], [90.0, 110.0]], false)
            },
            |stage, app| kinds(stage, app, &["Oval", "Length"]),
        ),
        act(
            "plot",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.select_on(0, 1);
                rois.start_graph(GraphKind::Profile);
                Ok(())
            },
            // 60 columns and 80 rows, and the values 2x - y + 10 from 40 to 80.
            |stage, app| graph(stage, app, "81 pixels, 40 to 80"),
        ),
    ];
    steps.extend(more);
    widths(&mut steps);
    let more: Steps = vec![
        act(
            "a-layer",
            |stage, app, ctx| {
                let ui = ui(ctx);
                let rois = stage.view_mut(app)?.rois_mut();
                rois.close_panels();
                rois.select_on(0, 0);
                rois.start_layer(&ui);
                Ok(())
            },
            |stage, app| kinds(stage, app, &["Oval", "Length", "Layer"]),
        ),
        act(
            "the-layer-is-moved",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(0, Tool::Select, &[[110.0, 50.0], [150.0, 110.0]], false)
            },
            |stage, app| {
                let rois = stage.view(app).ok_or("no open study")?.rois();
                match rois.on_image(0).last().map(|r| r.shape.ends()[0]) {
                    Some(at) if (at.x - 115.0).abs() < 1.5 && (at.y - 85.0).abs() < 1.5 => Ok(()),
                    at => Err(format!("it is at {at:?}")),
                }
            },
        ),
        act(
            "two-brushes",
            |stage, app, _| {
                stage.view_mut(app)?.apply(Command::GoTo(1));
                Ok(())
            },
            nothing,
        ),
        act(
            "two-brushes-drawn",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(0, Tool::Brush, &[[40.0, 40.0], [70.0, 45.0]], false)?;
                rois.deselect();
                rois.draw(0, Tool::Brush, &[[110.0, 60.0], [130.0, 90.0]], false)
            },
            |stage, app| kinds(stage, app, &["Brush", "Brush"]),
        ),
        act(
            "one-brush",
            |stage, app, ctx| {
                let ui = ui(ctx);
                let rois = stage.view_mut(app)?.rois_mut();
                rois.select_all_on(0)?;
                rois.merge_brushes(&ui);
                Ok(())
            },
            |stage, app| kinds(stage, app, &["Brush"]),
        ),
        act(
            "a-line-to-push",
            |stage, app, _| {
                let points = [[30.0, 120.0], [90.0, 125.0], [160.0, 118.0]];
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(0, Tool::OpenPolygon, &points, true)
            },
            |stage, app| kinds(stage, app, &["Brush", "Open polygon"]),
        ),
        act(
            "pushed-by-the-repulsor",
            |stage, app, _| {
                let points = [[90.0, 145.0], [90.0, 138.0], [92.0, 130.0], [94.0, 122.0]];
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(0, Tool::Repulsor, &points, false)
            },
            |stage, app| {
                let rois = stage.view(app).ok_or("no open study")?.rois();
                match rois.on_image(0).last().map(|r| r.shape.clone()) {
                    Some(Shape::OpenPolygon(p)) if p.len() > 3 => Ok(()),
                    shape => Err(format!("{shape:?}")),
                }
            },
        ),
        act(
            "saved-for-horos",
            |stage, app, _| {
                let path = file(stage);
                stage.view_mut(app)?.rois_mut().save_for_horos(path)
            },
            |stage, app| {
                let there = file(stage).is_file();
                told(stage, app, "saved for Horos")?;
                there.then_some(()).ok_or("there is no file".into())
            },
        ),
        act(
            "loaded-again",
            |stage, app, _| {
                let path = file(stage);
                let rois = stage.view_mut(app)?.rois_mut();
                rois.forget_notes();
                rois.open_files(vec![path]);
                Ok(())
            },
            |stage, app| {
                told(stage, app, "placed on the images of the series")?;
                let all = ["Brush", "Open polygon", "Brush", "Open polygon"];
                kinds(stage, app, &all)
            },
        ),
        act(
            "one-step-back",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.undo(true);
                rois.forget_notes();
                Ok(())
            },
            |stage, app| kinds(stage, app, &["Brush", "Open polygon"]),
        ),
    ];
    steps.extend(more);
    steps
}

fn file(stage: &Stage) -> PathBuf {
    stage.dir.join("made-up.rois_series")
}

fn kinds(stage: &Stage, app: &App, wanted: &[&str]) -> Result<(), String> {
    let rois = stage.view(app).ok_or("no open study")?.rois();
    let on_image = rois.on_image(0);
    let there: Vec<&str> = on_image
        .iter()
        .map(|r| crate::roi::kind(&r.shape))
        .collect();
    (there == wanted)
        .then_some(())
        .ok_or(format!("{there:?} instead of {wanted:?}"))
}

fn graph(stage: &Stage, app: &App, wanted: &str) -> Result<(), String> {
    let rois = stage.view(app).ok_or("no open study")?.rois();
    match rois.graph_text() {
        Some(text) if text.contains(wanted) => Ok(()),
        text => Err(format!("{text:?} instead of {wanted:?}")),
    }
}

fn told(stage: &Stage, app: &App, wanted: &str) -> Result<(), String> {
    let notes = stage.view(app).ok_or("no open study")?.rois().notes();
    match notes.iter().any(|n| n.contains(wanted)) {
        true => Ok(()),
        false => Err(format!("{wanted} is not in {notes:?}")),
    }
}
