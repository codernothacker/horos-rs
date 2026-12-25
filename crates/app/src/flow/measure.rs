//! What is set by hand: the size of pixels, and pixel values; and ROIs between drawn ones.
//! Then the program starts again. Data: those of the part "roi".

use super::base::OpenStudy;
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{self, FeatureTab, Kind, Request};
use eframe::egui::{self, ViewportCommand, ViewportId, vec2};
use viewer_engine::Command;
use viewer_roi_tools::Tool;

type Steps = Vec<Box<dyn Step>>;

pub fn steps(restarts: usize) -> Steps {
    if restarts > 0 {
        return vec![
            Box::new(OpenStudy {
                place: 0,
                layout: Some((1, 1)),
                name: "after-a-restart".into(),
            }),
            Box::new(Act {
                name: "size-is-still-there",
                begin: |stage, app, _| show(stage, app, "No size"),
                check: |stage, app| says(stage, app, "Length 2.500 cm calibrated by hand"),
            }),
            Box::new(Act {
                name: "values-are-those-of-the-files",
                begin: |stage, app, _| show(stage, app, "Slices"),
                check: |stage, app| {
                    let changed = header(stage, app)?.changed;
                    if changed {
                        Err("still changed".into())
                    } else {
                        Ok(())
                    }
                },
            }),
        ];
    }
    let mut steps: Steps = vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "study".into(),
        }),
        Box::new(Act {
            name: "without-a-size",
            begin: |stage, app, _| {
                show(stage, app, "No size")?;
                tool(stage, app, Some(Tool::Length))
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "a-line",
            begin: |stage, app, _| {
                let points = [[40.0, 60.0], [140.0, 60.0]];
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(0, Tool::Length, &points, false)
            },
            check: |stage, app| says(stage, app, "Length 100.0 pixels"),
        }),
        Box::new(Act {
            name: "calibrate",
            begin: |stage, app, _| {
                stage.view_mut(app)?.rois_mut().fill_calibration(25.0);
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
    ];
    widths(&mut steps);
    steps.push(Box::new(Act {
        name: "calibrated",
        begin: |stage, app, _| {
            stage.view_mut(app)?.rois_mut().press_calibrate();
            Ok(())
        },
        check: |stage, app| says(stage, app, "Length 2.500 cm calibrated by hand"),
    }));
    widths(&mut steps);
    let more: Steps = vec![
        Box::new(Act {
            name: "a-true-size-is-asked-about",
            begin: |stage, app, _| {
                show(stage, app, "Slices")?;
                let rois = stage.view_mut(app)?.rois_mut();
                rois.set_tool(Some(Tool::Select));
                rois.start_calibration();
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "true-size-replaced",
            begin: |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.replace_true_size([1.0, 1.0]);
                Ok(())
            },
            check: |stage, app| match header(stage, app)?.by_hand {
                true => Ok(()),
                false => Err("not calibrated".into()),
            },
        }),
        Box::new(Planes {
            tab: 1,
            refused: true,
        }),
        Box::new(back()),
        Box::new(Act {
            name: "size-of-the-file-again",
            begin: |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.take_calibration_back();
                Ok(())
            },
            check: |stage, app| match header(stage, app)?.by_hand {
                false => Ok(()),
                true => Err("still calibrated".into()),
            },
        }),
        Box::new(Act {
            name: "first-of-two",
            begin: |stage, app, _| oval(stage, app, [60.0, 60.0]),
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "last-image",
            begin: |stage, app, _| {
                stage.view_mut(app)?.apply(Command::GoTo(4));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "second-of-two",
            begin: |stage, app, _| oval(stage, app, [120.0, 90.0]),
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "content-erased",
            begin: |stage, app, ctx| {
                let ui = ui(ctx);
                stage.view_mut(app)?.rois_mut().start_content(&ui, false);
                Ok(())
            },
            check: |stage, app| says(stage, app, viewer_engine::CHANGED),
        }),
        Box::new(Act {
            name: "generated-in-the-middle",
            begin: |stage, app, _| {
                stage.view_mut(app)?.apply(Command::GoTo(2));
                Ok(())
            },
            check: |stage, app| says(stage, app, "Generated between drawn ROIs"),
        }),
        Box::new(Act {
            name: "volume",
            begin: |stage, app, ctx| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.select_first(0);
                rois.start_volume(&ui(ctx));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "set-pixel-values",
            begin: |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.close_panels();
                rois.start_pixels();
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
    ];
    steps.extend(more);
    widths(&mut steps);
    let more: Steps = vec![
        Box::new(Act {
            name: "derived-series",
            begin: |stage, app, _| {
                stage.view_mut(app)?.rois_mut().save_series();
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Saved),
        Box::new(Planes {
            tab: 2,
            refused: false,
        }),
        Box::new(back()),
        Box::new(Lose),
    ];
    steps.extend(more);
    steps
}

/// Each with a picture. Nothing may cover something else.
fn widths(steps: &mut Steps) {
    for points in [1600.0, 2752.0, 1000.0] {
        steps.push(Box::new(Width {
            points,
            asked: None,
        }));
    }
}

fn show(stage: &mut Stage, app: &mut App, series: &str) -> Result<(), String> {
    let view = stage.view(app).ok_or("no open study")?;
    let series = view.series_named(series).ok_or("no such series")?;
    let id = stage.view.ok_or("no open study")?;
    app.with_view(id, |v, s| v.show_series(0, series, s));
    Ok(())
}

fn tool(stage: &mut Stage, app: &mut App, tool: Option<Tool>) -> Result<(), String> {
    stage.view_mut(app)?.rois_mut().set_tool(tool);
    Ok(())
}

fn oval(stage: &mut Stage, app: &mut App, [x, y]: [f64; 2]) -> Result<(), String> {
    let rois = stage.view_mut(app)?.rois_mut();
    rois.close_panels();
    rois.draw(0, Tool::Oval, &[[x, y], [x + 25.0, y + 20.0]], false)
}

/// Something that needs the area it is drawn in, as from the menu.
fn ui(ctx: &egui::Context) -> egui::Ui {
    let area = egui::UiBuilder::new().max_rect(ctx.content_rect());
    egui::Ui::new(ctx.clone(), egui::Id::unique("command-of-the-flow"), area)
}

fn says(stage: &Stage, app: &App, wanted: &str) -> Result<(), String> {
    let rois = stage.view(app).ok_or("no open study")?.rois();
    let lines: Vec<&String> = rois.labels().iter().flat_map(|l| &l.lines).collect();
    match lines.iter().any(|l| l.contains(wanted)) {
        true => Ok(()),
        false => Err(format!("{wanted} is not in {lines:?}")),
    }
}

fn header(stage: &Stage, app: &App) -> Result<viewer_engine::FrameHeader, String> {
    use viewer_engine::FrameSource;
    let view = stage.view(app).ok_or("no open study")?;
    let source = view.tiles()[0].content().and_then(|c| c.source());
    let source = source.ok_or("no image")?;
    let header = crate::films::source().header(source);
    header.map_err(|e| e.to_string())
}

/// The machines of GitHub have no screen as wide as the widest window, so all is drawn smaller.
struct Width {
    points: f32,
    /// The size counts in points of the scale that is already in use, so it comes after that.
    asked: Option<f32>,
}

impl Step for Width {
    fn name(&self) -> String {
        format!("width-{:.0}", self.points)
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        ctx.set_zoom_factor((1850.0 / self.points).min(1.0));
        ctx.request_repaint();
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let zoom = ctx.zoom_factor();
        if (zoom - (1850.0 / self.points).min(1.0)).abs() > 1e-3 {
            return Ok(false);
        }
        if self.asked != Some(zoom) {
            let height = if self.points > 1500.0 {
                940.0 / zoom
            } else {
                640.0
            };
            let size = ViewportCommand::InnerSize(vec2(self.points, height));
            ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
            self.asked = Some(zoom);
        }
        let width = app.width_in_points();
        stage.note = Some(format!("{width:.0} points wide"));
        Ok((width - self.points).abs() < 60.0 && stage.settled(app))
    }
}

/// MPR of the series with positions.
struct Planes {
    tab: u32,
    refused: bool,
}

impl Step for Planes {
    fn name(&self) -> String {
        let name = if self.refused {
            "no-mpr-with-a-size-by-hand"
        } else {
            "mpr-of-changed-values"
        };
        name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let view = stage.view(app).ok_or("no open study")?;
        let series = view.series_named("Slices").ok_or("no such series")?;
        // What a tab refuses ends the flow.
        stage.tab = (!self.refused).then_some(FeatureTab(Kind::Mpr, self.tab));
        let command = feature::Command::OpenSeries(series);
        app.request(Request::To(Kind::Mpr, command));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let tab = FeatureTab(Kind::Mpr, self.tab);
        let window = app.features.mpr.window(self.tab);
        if self.refused {
            // The images are behind it, so nobody asks whether they are ready.
            return Ok(window.is_some_and(|w| w.error().is_some()));
        }
        Ok(app.feature_window(tab) == Some(false) && stage.settled(app))
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &[super::Picture],
    ) -> Result<(), String> {
        let window = app.features.mpr.window(self.tab).ok_or("no MPR window")?;
        if self.refused {
            let why = window.error().ok_or("it was not refused")?;
            stage.note = Some(why.clone());
            // Its failure would end the flow at the next one.
            app.request(Request::Close(FeatureTab(Kind::Mpr, self.tab)));
            return match why.contains("by hand") {
                true => Ok(()),
                false => Err(why),
            };
        }
        let marks = window
            .scene()
            .ok_or("no volume")?
            .marks(viewer_mpr::View::Axial);
        match marks.iter().any(|m| m == viewer_engine::CHANGED) {
            true => Ok(()),
            false => Err(format!("only {marks:?} is said")),
        }
    }
}

/// To the images again.
fn back() -> Act {
    Act {
        name: "back-to-the-images",
        begin: |stage, app, _| {
            stage.tab = None;
            let study = stage.view_mut(app)?.study;
            app.open(study, None);
            Ok(())
        },
        check: |_, _| Ok(()),
    }
}

struct Saved;

impl Step for Saved {
    fn name(&self) -> String {
        "derived-series-shown".into()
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
        let rows = view.series_rows();
        let new = rows
            .iter()
            .find(|s| s.description.contains("Changed by hand"));
        let Some(new) = new.map(|s| s.id) else {
            return Ok(false);
        };
        if view.tile_series(0) != Some(new) {
            let id = stage.view.ok_or("no open study")?;
            stage.view_mut(app)?.rois_mut().close_panels();
            app.with_view(id, |v, s| v.show_series(0, new, s));
            return Ok(false);
        }
        Ok(stage.settled(app))
    }
}

/// Right after it, the device is gone, and the program starts again. Never done.
struct Lose;

impl Step for Lose {
    fn name(&self) -> String {
        "lose-the-device".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.gpu().ok_or("no device")?.device.destroy();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(false)
    }
}
