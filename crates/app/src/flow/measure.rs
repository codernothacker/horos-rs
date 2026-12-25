//! What is set by hand: the size of pixels, and pixel values; and ROIs between drawn ones.
//! Then the program starts again. Data: those of the part "roi".

use super::base::OpenStudy;
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{self, FeatureTab, Kind, Request};
use crate::viewer::State;
use crate::viewer::fusion::Laid;
use crate::viewer::slab::Slab;
use eframe::egui::{self, ViewportCommand, ViewportId, vec2};
use viewer_engine::Command;
use viewer_library::SeriesId;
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
            name: "slices",
            begin: |stage, app, _| {
                show(stage, app, "Slices")?;
                let rois = stage.view_mut(app)?.rois_mut();
                rois.close_panels();
                rois.set_tool(Some(Tool::Select));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        // What follows asks about the true size.
        Box::new(Menu { chosen: false }),
        Box::new(Menu { chosen: true }),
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
        Box::new(refused("no-mpr-with-a-size-by-hand", Kind::Mpr, 1)),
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
                rois.select_on(0, 0);
                rois.start_volume(&ui(ctx));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "values-as-a-table",
            begin: |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.close_panels();
                rois.start_table();
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "region-growing",
            begin: |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.close_panels();
                rois.try_growing(0, [60.0, 90.0], 10.0)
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
        Box::new(changed("mpr-of-changed-values", Kind::Mpr, 2)),
        Box::new(changed("3d-of-changed-values", Kind::Volume3d, 1)),
        Box::new(Volume {
            command: feature::Command::OpenEndoscopy,
            ..changed("endoscopy-of-changed-values", Kind::Volume3d, 2)
        }),
        Box::new(changed("curved-from-changed-values", Kind::Cpr, 1)),
        Box::new(back()),
        Box::new(Act {
            name: "slices-again",
            begin: |stage, app, _| show(stage, app, "Slices"),
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "true-size-replaced-again",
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
        Box::new(Act {
            name: "volume-with-a-size-by-hand",
            begin: |stage, app, ctx| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.close_panels();
                rois.select_on(0, 0);
                rois.start_volume(&ui(ctx));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        // The windows with the volume of the files are still open.
        Box::new(refused("no-3d-with-a-size-by-hand", Kind::Volume3d, 3)),
        Box::new(Volume {
            command: feature::Command::OpenEndoscopy,
            ..refused("no-endoscopy-with-a-size-by-hand", Kind::Volume3d, 4)
        }),
        Box::new(refused("no-curved-with-a-size-by-hand", Kind::Cpr, 2)),
        Box::new(back()),
        Box::new(Act {
            name: "no-slab-with-a-size-by-hand",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.rois_mut().close_panels();
                view.apply(Command::GoTo(0));
                let kind = viewer_engine::SlabKind::Max;
                view.slab_in(0, Some(Slab { kind, images: 3 }))
            },
            check: |stage, app| {
                let view = stage.view(app).ok_or("no open study")?;
                match view.tiles()[0].content().map(|c| c.state()) {
                    Some(State::Failed(why)) if why.contains("calibrated by hand") => Ok(()),
                    state => Err(format!("{state:?}")),
                }
            },
        }),
        Box::new(Act {
            name: "no-fusion-on-a-size-by-hand",
            begin: |stage, app, _| {
                stage.view_mut(app)?.slab_in(0, None)?;
                fuse(stage, app, |s| s.contains("Changed by hand"))
            },
            check: |stage, app| {
                let view = stage.view(app).ok_or("no open study")?;
                let cells = view.tiles()[0].content().map(|c| c.cells());
                let slice = cells.and_then(|c| c.first()?.slice()).ok_or("no fusion")?;
                match slice.laid() {
                    Laid::NoPlace => Ok(()),
                    laid => Err(format!("{laid:?}")),
                }
            },
        }),
        Box::new(Act {
            name: "derived-series-again",
            begin: |stage, app, _| {
                stage.view_mut(app)?.end_fusion(0);
                let new = named(stage, app, |s| s.contains("Changed by hand"))?;
                let id = stage.view.ok_or("no open study")?;
                app.with_view(id, |v, s| v.show_series(0, new, s));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "no-fusion-of-a-size-by-hand",
            begin: |stage, app, _| fuse(stage, app, |s| s == "Slices"),
            check: |stage, app| {
                let view = stage.view(app).ok_or("no open study")?;
                let over = view.tiles()[0].content().and_then(|c| c.over());
                match over.and_then(|o| o.trouble()) {
                    Some(why) if why.contains("calibrated by hand") => Ok(()),
                    other => Err(format!("not refused: {other:?}")),
                }
            },
        }),
        Box::new(Act {
            name: "slices-at-the-end",
            begin: |stage, app, _| {
                stage.view_mut(app)?.end_fusion(0);
                show(stage, app, "Slices")
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "size-of-the-file-at-the-end",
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
        Box::new(Lose),
    ];
    steps.extend(more);
    steps
}

/// Each with a picture. Nothing may cover something else.
pub(super) fn widths(steps: &mut Steps) {
    for points in [1600.0, 2752.0, 1000.0] {
        steps.push(Box::new(Width {
            points,
            asked: None,
        }));
    }
}

pub(super) fn show(stage: &mut Stage, app: &mut App, series: &str) -> Result<(), String> {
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
pub(super) fn ui(ctx: &egui::Context) -> egui::Ui {
    let area = egui::UiBuilder::new().max_rect(ctx.content_rect());
    egui::Ui::new(ctx.clone(), egui::Id::unique("command-of-the-flow"), area)
}

pub(super) fn says(stage: &Stage, app: &App, wanted: &str) -> Result<(), String> {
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
    fn resizes(&self) -> bool {
        true
    }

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

/// The menu of the right button on an image while a tool for ROIs is used, and what is chosen
/// there. All with the mouse.
struct Menu {
    chosen: bool,
}

impl Step for Menu {
    fn name(&self) -> String {
        let name = if self.chosen {
            "a-true-size-is-asked-about"
        } else {
            "menu-of-the-right-button"
        };
        name.into()
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let (pos, button) = if self.chosen {
            let at = ctx.data(|d| d.get_temp::<egui::Pos2>(crate::roi::in_menu()));
            let at = at.ok_or("the menu has no such entry")?;
            (at, egui::PointerButton::Primary)
        } else {
            ctx.data_mut(|d| d.remove::<egui::Pos2>(crate::roi::in_menu()));
            let at = viewer_roi::Point::new(60.0, 60.0);
            let at = stage.view(app).and_then(|v| v.rois().to_screen(0, at));
            (at.ok_or("no image")?, egui::PointerButton::Secondary)
        };
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let events = vec![egui::Event::PointerMoved(pos), press(true), press(false)];
        super::send_events(ctx, events);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let open = egui::Popup::is_any_open(ctx);
        let entry = ctx.data(|d| d.get_temp::<egui::Pos2>(crate::roi::in_menu()));
        let panel = stage.view_mut(app)?.rois_mut().is_calibrating();
        Ok(if self.chosen {
            !open && panel && stage.settled(app)
        } else {
            open && entry.is_some() && !panel
        })
    }
}

/// A window that needs a volume of the slices.
struct Volume {
    name: &'static str,
    kind: Kind,
    /// Its tab, counted from 1 in each kind.
    tab: u32,
    command: fn(SeriesId) -> feature::Command,
    refused: bool,
}

/// What has to say that the values were changed.
fn changed(name: &'static str, kind: Kind, tab: u32) -> Volume {
    Volume {
        name,
        kind,
        tab,
        command: feature::Command::OpenSeries,
        refused: false,
    }
}

/// What the size by hand forbids.
fn refused(name: &'static str, kind: Kind, tab: u32) -> Volume {
    Volume {
        refused: true,
        ..changed(name, kind, tab)
    }
}

impl Volume {
    fn error(&self, app: &App) -> Option<String> {
        let f = &app.features;
        match self.kind {
            Kind::Mpr => f.mpr.window(self.tab)?.error(),
            Kind::Volume3d => f.volume3d.window(self.tab)?.error(),
            _ => f.cpr.window(self.tab)?.error(),
        }
    }

    /// What is written on its picture.
    fn marks(&self, app: &App) -> Option<Vec<String>> {
        let f = &app.features;
        Some(match self.kind {
            Kind::Mpr => {
                let scene = f.mpr.window(self.tab)?.scene()?;
                scene.marks(viewer_mpr::View::Axial)
            }
            Kind::Volume3d => {
                let marks = f.volume3d.window(self.tab)?.scene()?.marks();
                marks.into_iter().map(str::to_owned).collect()
            }
            _ => f.cpr.window(self.tab)?.marks(),
        })
    }
}

impl Step for Volume {
    fn name(&self) -> String {
        self.name.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> std::time::Duration {
        super::volume3d::FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let series = named(stage, app, |s| s == "Slices")?;
        // What a tab refuses ends the flow.
        stage.tab = (!self.refused).then_some(FeatureTab(self.kind, self.tab));
        app.request(Request::To(self.kind, (self.command)(series)));
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        if self.refused {
            return Ok(self.error(app).is_some());
        }
        let tab = FeatureTab(self.kind, self.tab);
        // The images are behind it, so nobody asks whether they are ready.
        let ready = app.features.get(self.kind).settled();
        if app.feature_window(tab) != Some(false) || !ready {
            return Ok(false);
        }
        if self.kind == Kind::Cpr {
            let window = app.features.cpr.window_mut(self.tab);
            let window = window.ok_or("no window")?;
            if window.curve.points().is_empty() {
                // Through the slices, from one corner to the other.
                let ends = [[-30.0, -40.0, 4.0], [0.0, 10.0, 9.0], [35.0, 40.0, 14.0]];
                return match window.curve.replace(&ends) {
                    true => Ok(false),
                    false => Err("the path was refused".into()),
                };
            }
        }
        Ok(true)
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &[super::Picture],
    ) -> Result<(), String> {
        if self.refused {
            let why = self.error(app).ok_or("it was not refused")?;
            stage.note = Some(why.clone());
            // Its failure would end the flow at the next one.
            app.request(Request::Close(FeatureTab(self.kind, self.tab)));
            return match why.contains("calibrated by hand") {
                true => Ok(()),
                false => Err(why),
            };
        }
        let marks = self.marks(app).ok_or("no volume")?;
        match marks.iter().any(|m| m == viewer_engine::CHANGED) {
            true => Ok(()),
            false => Err(format!("only {marks:?} is said")),
        }
    }
}

fn named(stage: &Stage, app: &App, is: fn(&str) -> bool) -> Result<SeriesId, String> {
    let view = stage.view(app).ok_or("no open study")?;
    let row = view.series_rows().iter().find(|s| is(&s.description));
    Ok(row.ok_or("no such series")?.id)
}

/// Over the images of the only tile.
fn fuse(stage: &Stage, app: &mut App, over: fn(&str) -> bool) -> Result<(), String> {
    let series = named(stage, app, over)?;
    let id = stage.view.ok_or("no open study")?;
    app.with_view(id, |v, s| v.fuse(0, series, s));
    Ok(())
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
