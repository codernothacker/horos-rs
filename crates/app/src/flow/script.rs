//! The steps of a file that is given with `--flow-script`, for studies that are not made for
//! a test. Nothing is judged here: what the program shows and measures goes into one JSON file
//! for each step, to be compared with other programs.
//!
//! These files hold the UIDs that the script names, and the pictures hold what the images do.
//! `tools/compare_script.py` compares them with reference values.
//!
//! Positions in an image are in pixels, with an integer in the middle of a pixel. Positions in
//! the patient are in mm, as in DICOM.

use super::hand::{Moment, Way};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command as Ask, FeatureTab, Kind, Request};
use crate::mpr;
use crate::viewer::{Content, StudyView, Tile, ViewId};
use crate::volume3d::{Mode, Panel, Tool as Tool3d};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use viewer_engine::{Command, EdgeLabels, ViewTransform, Zoom, header_edge_labels};
use viewer_library::{SeriesRow, StudyId};
use viewer_mpr::{Command as Move, SlabMode};
use viewer_render::headless::reslice;
use viewer_render::{ReslicePlane, Slab, ViewFrom};
use viewer_roi::{Channel, Roi, Shape, Spacing};
use viewer_roi_tools::Tool;
use viewer_types::{Pixels, PlaneGeometry, Window};

/// Large volumes on a software adapter.
const LIMIT: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    steps: Vec<Entry>,
}

#[derive(Clone, Deserialize)]
struct Entry {
    /// For the names of the pictures and results: letters, digits and `-`.
    name: String,
    #[serde(flatten)]
    action: Do,
}

/// Studies, series and images are named by their UIDs. The UID of an image stands for the series
/// that it is in, for series that the library splits.
#[derive(Clone, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum Do {
    /// Rows and columns of the layout, and a series for each tile. Without series it is laid out
    /// as for a user.
    Open {
        study: String,
        series: Vec<String>,
        layout: [u32; 2],
    },
    /// Another study beside the one that is open, linked with it.
    Beside {
        study: String,
        series: String,
    },
    /// What both studies show now is the same place, from here on.
    Match,
    /// All images of the series in a tile, in the order of the program.
    Order {
        tile: usize,
    },
    /// Shows an image. The others follow as they do for a user.
    Image {
        /// Of the study that was opened beside the first one.
        #[serde(default)]
        other: bool,
        tile: usize,
        instance: String,
        /// From 0, in a file with several.
        #[serde(default)]
        frame: u32,
        /// Centre and width.
        window: Option<[f64; 2]>,
        /// Screen pixels for each pixel of the image. Without it, all of it is shown.
        zoom: Option<f64>,
    },
    /// Draws a length, a rectangle and an oval on the image in a tile, and reads its values.
    Measure {
        tile: usize,
        points: Vec<[u32; 2]>,
        length: [[f64; 2]; 2],
        /// Two corners.
        rect: [[f64; 2]; 2],
        /// The middle and the two half axes.
        oval: [[f64; 2]; 2],
    },
    /// Goes through all images of a tile, one by one.
    Walk {
        tile: usize,
    },
    /// The planes of the patient through a point, with the values at `points`.
    Mpr {
        series: String,
        /// A series to put over it.
        over: Option<String>,
        at: [f64; 3],
        points: Vec<[f64; 3]>,
        window: Option<[f64; 2]>,
        /// Thickness in mm, and `mean`, `max` or `min`.
        slab: Option<(f64, String)>,
        /// More planes to compute as those on the screen, without a slab.
        #[serde(default)]
        planes: Vec<Plane>,
    },
    Volume {
        series: String,
        /// `mip` or `volume`.
        mode: String,
        /// `front`, `left` or `feet`.
        from: String,
        window: Option<[f64; 2]>,
        /// The window that the user has set in the 2D viewer, from which it is opened.
        #[serde(default)]
        images: Option<[f64; 2]>,
        /// Clicks here with the tool that removes what is connected, for example bone, and
        /// has at least this value.
        remove: Option<([f64; 3], f64)>,
        /// The panel that is open: `presets` or `editor`.
        #[serde(default)]
        panel: Option<String>,
    },
    /// The mouse, the wheel and keys, as a person uses them, on the first image of a tile.
    Hand {
        tile: usize,
        /// `ctrl`, `alt` and `shift`, held all the time.
        #[serde(default)]
        hold: Vec<String>,
        moves: Vec<Gesture>,
    },
    Close,
}

/// Places are in pixels of the image.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Gesture {
    Drag([[f64; 2]; 2]),
    RightDrag([[f64; 2]; 2]),
    Click([f64; 2]),
    RightClick([f64; 2]),
    DoubleClick([f64; 2]),
    /// Notches; above 0 is away from the user.
    Wheel([f64; 2], i32),
    /// A letter or `Escape`, without the keys that are held.
    #[serde(deserialize_with = "key")]
    Key(egui::Key),
}

fn key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<egui::Key, D::Error> {
    let name = String::deserialize(d)?;
    egui::Key::from_name(&name).ok_or_else(|| serde::de::Error::custom("no such key"))
}

fn way(view: &StudyView, tile: usize, hold: &[String], moves: &[Gesture]) -> Result<Way, String> {
    use egui::PointerButton::{Primary, Secondary};
    let mut keys = egui::Modifiers::NONE;
    for name in hold {
        keys = keys.plus(match name.as_str() {
            "ctrl" => egui::Modifiers::COMMAND,
            "alt" => egui::Modifiers::ALT,
            "shift" => egui::Modifiers::SHIFT,
            other => return Err(format!("no key {other} can be held")),
        });
    }
    let at = |[x, y]: [f64; 2]| {
        let place = view.rois().to_screen(tile, viewer_roi::Point::new(x, y));
        place.ok_or("no image in the tile")
    };
    let mut way = Way::default();
    for gesture in moves {
        match *gesture {
            Gesture::Drag([from, to]) => way.drag(at(from)?, at(to)?, Primary, keys),
            Gesture::RightDrag([from, to]) => way.drag(at(from)?, at(to)?, Secondary, keys),
            Gesture::Click(p) => way.click(at(p)?, Primary),
            Gesture::RightClick(p) => way.click(at(p)?, Secondary),
            Gesture::DoubleClick(p) => way.double_click(at(p)?),
            Gesture::Wheel(p, notches) => way.wheel(at(p)?, notches, keys),
            Gesture::Key(key) => way.key(key, egui::Modifiers::NONE),
        }
    }
    Ok(way)
}

/// The middle of the first pixel, and the directions along a row and down a column.
#[derive(Clone, Debug, Deserialize)]
struct Plane {
    name: String,
    origin: [f64; 3],
    row: [f64; 3],
    column: [f64; 3],
    spacing: f64,
    size: [u32; 2],
}

pub fn steps(file: Option<&Path>) -> Result<Vec<Box<dyn Step>>, String> {
    let file = file.ok_or("--flow-part script needs --flow-script")?;
    let failed = |e: String| format!("{}: {e}", file.display());
    let text = std::fs::read(file).map_err(|e| failed(e.to_string()))?;
    let script: Script = serde_json::from_slice(&text).map_err(|e| failed(e.to_string()))?;
    let mut steps: Vec<Box<dyn Step>> = Vec::new();
    let mut tabs = [0; 2];
    for entry in script.steps {
        let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if entry.name.is_empty() || !entry.name.chars().all(is_plain) {
            return Err(failed(format!("a step cannot be called {:?}", entry.name)));
        }
        let tab = match &entry.action {
            Do::Mpr { .. } => next(&mut tabs[0]),
            Do::Volume { .. } => next(&mut tabs[1]),
            _ => 0,
        };
        steps.push(Box::new(Work {
            entry,
            tab,
            stage: 0,
            walked: Vec::new(),
            way: None,
        }));
    }
    Ok(steps)
}

fn next(tab: &mut u32) -> u32 {
    *tab += 1;
    *tab
}

struct Work {
    entry: Entry,
    /// Of the window for MPR or 3D.
    tab: u32,
    /// What has been done of it.
    stage: u32,
    /// Images that were on the screen, one after the other.
    walked: Vec<usize>,
    /// The rest of a [`Do::Hand`].
    way: Option<std::vec::IntoIter<Moment>>,
}

impl Step for Work {
    fn name(&self) -> String {
        self.entry.name.clone()
    }

    fn limit(&self) -> Duration {
        LIMIT
    }

    /// The times are written down. Limits are for the made-up studies.
    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.input();
        match &self.entry.action {
            Do::Open {
                study,
                layout,
                series,
            } => {
                leave(stage, app);
                let study = find_study(app, study)?;
                let view = app.open(study, None).ok_or("the study did not open")?;
                if !series.is_empty() {
                    app.set_layout(view, layout[0], layout[1]);
                }
                stage.view = Some(view);
            }
            Do::Beside { study, .. } => {
                let study = find_study(app, study)?;
                let first = stage.view.ok_or("no open study")?;
                let second = app.open_beside(first, study).ok_or("it did not open")?;
                app.set_layout(second, 1, 1);
            }
            Do::Match => {
                let view = stage.view.ok_or("no open study")?;
                let (pair, views) = app.pair_mut(view).ok_or("no pair")?;
                pair.match_shown(views)?;
            }
            Do::Measure { .. } => {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.set_tool(Some(Tool::Select));
            }
            Do::Walk { tile } => {
                let view = stage.view_mut(app)?;
                view.activate(*tile);
                view.apply(Command::GoTo(0));
            }
            Do::Mpr { series, over, .. } => {
                let base = find_series(app, series)?.id;
                let over = over.as_ref().map(|s| find_series(app, s)).transpose()?;
                let command = match over {
                    Some(over) => Ask::Fuse(base, over.id),
                    None => Ask::OpenSeries(base),
                };
                self.open_tab(stage, app, Kind::Mpr, command);
            }
            Do::Volume {
                series,
                images,
                mode,
                ..
            } => {
                let series = find_series(app, series)?.id;
                let command = match images {
                    None => Ask::OpenSeries(series),
                    Some([center, width]) => {
                        let mut planes = crate::feature::Planes::of(series);
                        planes.window = Some(viewer_engine::Windowing {
                            window: Window {
                                center: *center,
                                width: *width,
                            },
                            function: viewer_types::VoiFunction::Linear,
                        });
                        planes.set = true;
                        Ask::OpenVolume(planes, mode == "volume")
                    }
                };
                self.open_tab(stage, app, Kind::Volume3d, command);
            }
            Do::Close => leave(stage, app),
            Do::Hand { tile, hold, moves } => {
                let view = stage.view(app).ok_or("no open study")?;
                self.way = Some(way(view, *tile, hold, moves)?.moments());
            }
            Do::Order { .. } | Do::Image { .. } => {}
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        if let Some(way) = &mut self.way {
            ctx.request_repaint();
            match way.next() {
                Some(now) => {
                    stage.input();
                    now.send(ctx);
                    return Ok(false);
                }
                None if self.stage < 4 => {
                    self.stage += 1;
                    return Ok(false);
                }
                None => {}
            }
        }
        let settled = stage.settled(app) && app.views_settled() && app.pictures_ready();
        // Links and lines wait for the positions of all images.
        let is_placed = |view: ViewId| {
            let tiles = app.view(view).map(StudyView::tiles).unwrap_or_default();
            tiles
                .iter()
                .filter_map(Tile::content)
                .all(Content::is_placed)
        };
        if !settled || !app.open_views().into_iter().all(is_placed) {
            return Ok(false);
        }
        match &self.entry.action {
            Do::Open { series, .. } => {
                let view = stage.view.ok_or("no open study")?;
                self.fill(app, view, &series.clone())
            }
            Do::Beside { series, .. } => {
                let view = other(stage, app)?;
                self.fill(app, view, std::slice::from_ref(&series.clone()))
            }
            Do::Measure {
                tile,
                length,
                rect,
                oval,
                ..
            } => {
                let rois = stage.view_mut(app)?.rois_mut();
                if self.stage == 0 {
                    if !rois.is_described(*tile) {
                        return Ok(false);
                    }
                    let [middle, half] = *oval;
                    let end = [middle[0] + half[0], middle[1] + half[1]];
                    let shapes = [
                        (Tool::Length, *length),
                        (Tool::Rect, *rect),
                        (Tool::Oval, [middle, end]),
                    ];
                    for (tool, points) in shapes {
                        rois.draw(*tile, tool, &points, false)?;
                    }
                    rois.set_tool(None);
                    self.stage = 1;
                    return Ok(false);
                }
                let labels = rois.labels().iter().filter(|l| l.tile == *tile);
                let ready = labels.count() >= rois.on_image(*tile).len();
                Ok(ready && !rois.is_unsaved())
            }
            Do::Walk { tile } => {
                let view = stage.view_mut(app)?;
                let shown = content(Some(view), *tile)?.shown().ok_or("no image")?.0;
                let count = content(Some(view), *tile)?.viewport.frame_count();
                self.walked.push(shown);
                if self.walked.len() >= count {
                    return Ok(true);
                }
                view.apply(Command::Scroll(1));
                stage.input();
                // The limit is for one image.
                stage.restart_clock();
                Ok(false)
            }
            Do::Mpr { .. } => {
                if self.stage == 0 {
                    self.stage = 1;
                    self.set_planes(app)?;
                    stage.input();
                    return Ok(false);
                }
                Ok(true)
            }
            Do::Volume { .. } => {
                self.stage += 1;
                match self.stage {
                    1 => self.set_camera(app)?,
                    2 => self.remove(app)?,
                    // The click is answered later than the next frame.
                    3..=8 => {}
                    _ => return Ok(true),
                }
                Ok(false)
            }
            Do::Image { .. } if self.stage == 0 => {
                self.stage = 1;
                self.show(stage, app)?;
                stage.input();
                Ok(false)
            }
            Do::Order { .. } | Do::Image { .. } | Do::Match | Do::Close | Do::Hand { .. } => {
                Ok(true)
            }
        }
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let found = match &self.entry.action {
            Do::Open { .. } | Do::Beside { .. } | Do::Image { .. } | Do::Match => shown(stage, app),
            Do::Order { tile } => order(content(stage.view(app), *tile)?),
            Do::Measure { tile, points, .. } => measured(stage, app, *tile, points)?,
            Do::Walk { .. } => json!({ "shown": self.walked }),
            Do::Mpr {
                points, at, planes, ..
            } => {
                let window = app.features.mpr.window(self.tab);
                let scene = window.and_then(mpr::Window::scene).ok_or("no volume")?;
                let volume = scene.base.volume.as_ref().ok_or("no volume")?;
                let of = |p: &[f64; 3]| match &scene.over {
                    Some(over) => {
                        let both = over.fusion.read(*p);
                        json!({ "at": p, "value": sample(both.base), "over": sample(both.overlay) })
                    }
                    None => json!({ "at": p, "value": sample(volume.sample(*p)) }),
                };
                let gfx = app.features.mpr.gfx.as_ref().ok_or("no shaders")?;
                let planes = self.planes(stage, gfx, scene, planes)?;
                json!({
                    "wanted": at,
                    "planes": planes,
                    "crosshair": scene.planes.get().crosshair(),
                    "dims": volume.grid().dims(),
                    "points": points.iter().map(of).collect::<Vec<_>>(),
                    "notices": scene.notices(),
                    "adding": matches!(window.map(|w| &w.adding), Some(mpr::Adding::Refused(..))),
                })
            }
            Do::Volume { .. } => {
                let window = app.features.volume3d.window(self.tab);
                let scene = window.and_then(|w| w.scene()).ok_or("no volume")?;
                let l = scene.letters();
                json!({
                    "dims": scene.dims(),
                    "letters": [l.left, l.right, l.top, l.bottom],
                    "mm_per_pixel": scene.pixel_mm(),
                    "hidden_ml": scene.cuts.state.ml,
                    "hidden_voxels": scene.cuts.state.voxels,
                    "said": scene.marked_text(),
                    "notices": scene.notices(),
                    "drafts_ms": scene.picture.steps,
                })
            }
            Do::Hand { tile, .. } => {
                let view = stage.view(app).ok_or("no open study")?;
                let shapes = view.rois().on_image(*tile);
                let labels = view.rois().labels().iter();
                json!({
                    "shown": shown(stage, app),
                    "alone": view.is_enlarged(),
                    "rois": shapes.iter().map(|r| format!("{:?}", r.shape)).collect::<Vec<_>>(),
                    "texts": labels.map(|l| l.lines.clone()).collect::<Vec<_>>(),
                })
            }
            Do::Close => json!({}),
        };
        let text = serde_json::to_vec_pretty(&found).map_err(|e| e.to_string())?;
        let file = stage.dir.join(format!("{}.json", self.entry.name));
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
    }
}

impl Work {
    fn open_tab(&self, stage: &mut Stage, app: &mut App, kind: Kind, command: Ask) {
        stage.tab = Some(FeatureTab(kind, self.tab));
        app.request(Request::To(kind, command));
    }

    /// Puts the series into the tiles when those of the study are known.
    fn fill(&mut self, app: &mut App, view: ViewId, series: &[String]) -> Result<bool, String> {
        if self.stage > 0 {
            return Ok(true);
        }
        if app.view(view).is_none_or(|v| v.series_rows().is_empty()) {
            return Ok(false);
        }
        self.stage = 1;
        for (tile, uid) in series.iter().enumerate() {
            let id = find_series(app, uid)?.id;
            app.with_view(view, |v, services| v.show_series(tile, id, services));
        }
        if let Some(view) = app.view_mut(view) {
            view.activate(0);
        }
        Ok(false)
    }

    fn show(&self, stage: &Stage, app: &mut App) -> Result<(), String> {
        let Do::Image {
            other: beside,
            tile,
            instance,
            frame,
            window,
            zoom,
        } = &self.entry.action
        else {
            return Ok(());
        };
        let view = match beside {
            true => other(stage, app)?,
            false => stage.view.ok_or("no open study")?,
        };
        let index = {
            let content = content(app.view(view), *tile)?;
            let mut all = 0..content.viewport.frame_count();
            all.find(|i| {
                content.header_of(*i).is_some_and(|h| {
                    h.file.instance_uid.as_ref() == Some(instance) && h.frame == *frame
                })
            })
            .ok_or("the image is not in the series")?
        };
        let view = app.view_mut(view).ok_or("no open study")?;
        view.activate(*tile);
        view.apply(Command::GoTo(index));
        if let Some([center, width]) = *window {
            view.apply(Command::SetWindowValues(Window { center, width }));
        }
        view.apply(Command::SetZoom(zoom.map_or(Zoom::Fit, Zoom::Scale)));
        view.apply(Command::SetCenter(None));
        Ok(())
    }

    fn set_planes(&self, app: &mut App) -> Result<(), String> {
        let Do::Mpr {
            at, window, slab, ..
        } = &self.entry.action
        else {
            return Ok(());
        };
        let tab = app.features.mpr.window_mut(self.tab);
        let scene = tab.and_then(mpr::Window::scene_mut).ok_or("no volume")?;
        scene.apply(Move::MoveCrosshair { to: *at });
        if let Some([center, width]) = *window {
            scene.base.look.window = Window { center, width };
        }
        if let Some((thickness, mode)) = slab {
            let mode = match &**mode {
                "mean" => SlabMode::Mean,
                "max" => SlabMode::Max,
                "min" => SlabMode::Min,
                other => return Err(format!("unknown slab {other}")),
            };
            scene.set_slab(*thickness, mode);
        }
        Ok(())
    }

    /// Writes the values of the lower series in the views and on `more` planes, as the adapter
    /// computes them, into files of 32-bit numbers, row by row.
    fn planes(
        &self,
        stage: &Stage,
        gfx: &mpr::gpu::Gfx,
        scene: &mpr::Scene,
        more: &[Plane],
    ) -> Result<Vec<Value>, String> {
        let views = scene.shown_layers();
        let (_, any) = views.first().ok_or("no view has a picture")?;
        let (volume, outside) = (any.volume.clone(), any.outside);
        let mut jobs: Vec<_> = views
            .iter()
            .map(|(view, l)| (format!("{view:?}").to_lowercase(), l.plane, l.slab))
            .collect();
        jobs.extend(more.iter().map(|p| {
            let geometry = PlaneGeometry {
                origin: p.origin,
                row_dir: p.row,
                col_dir: p.column,
                row_spacing: p.spacing,
                col_spacing: p.spacing,
            };
            let size = p.size;
            (p.name.clone(), ReslicePlane { geometry, size }, Slab::THIN)
        }));
        let mut all = Vec::new();
        for (name, plane, slab) in jobs {
            let values = reslice(&gfx.device, &gfx.queue, &volume, &plane, &slab, outside)
                .map_err(|e| format!("{name}: {e}"))?;
            let file = format!("{}-{name}.f32", self.entry.name);
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(stage.dir.join(&file), bytes).map_err(|e| format!("{file}: {e}"))?;
            let g = plane.geometry;
            all.push(json!({
                "file": file, "size": plane.size, "outside": outside, "slab_mm": slab.thickness,
                "origin": g.origin, "row": g.row_dir, "column": g.col_dir,
                "spacing_along_row_column": [g.col_spacing, g.row_spacing],
            }));
        }
        Ok(all)
    }

    fn set_camera(&self, app: &mut App) -> Result<(), String> {
        let Do::Volume {
            mode,
            from,
            window,
            panel,
            ..
        } = &self.entry.action
        else {
            return Ok(());
        };
        let tab = app.features.volume3d.window_mut(self.tab);
        let scene = tab.and_then(|w| w.scene_mut()).ok_or("no volume")?;
        scene.mode = match &**mode {
            "mip" => Mode::Mip,
            "volume" => Mode::Volume,
            other => return Err(format!("unknown mode {other}")),
        };
        scene.look_from(match &**from {
            "front" => ViewFrom::Anterior,
            "left" => ViewFrom::Left,
            "feet" => ViewFrom::Feet,
            other => return Err(format!("unknown side {other}")),
        });
        if let Some([center, width]) = *window {
            let window = Window { center, width };
            match scene.mode {
                Mode::Volume => scene.curve.set_window(window),
                _ => scene.look.window = window,
            }
        }
        scene.panel = match panel.as_deref() {
            None => None,
            Some("presets") => Some(Panel::Presets),
            Some("editor") => Some(Panel::Editor),
            Some(other) => return Err(format!("unknown panel {other}")),
        };
        Ok(())
    }

    fn remove(&self, app: &mut App) -> Result<(), String> {
        let Do::Volume {
            remove: Some((at, low)),
            ..
        } = &self.entry.action
        else {
            return Ok(());
        };
        let gfx = app.features.volume3d.gfx.clone().ok_or("no shaders")?;
        let tab = app.features.volume3d.window_mut(self.tab);
        let scene = tab.and_then(|w| w.scene_mut()).ok_or("no volume")?;
        scene.tool = Tool3d::Connected;
        scene.cutting.low = *low;
        let view = scene.view();
        let pixel = view.camera.pixel_of(view.size, *at);
        let pixel = pixel.map_err(|e| e.to_string())?;
        scene.press(Some(pixel.ok_or("the point is behind the eye")?));
        scene.pick(&gfx);
        Ok(())
    }
}

/// Closes what is open.
pub fn leave(stage: &mut Stage, app: &mut App) {
    if let Some(tab) = stage.tab.take() {
        app.request(Request::Close(tab));
    }
    stage.view = None;
    for view in app.open_views() {
        app.close_view(view);
    }
}

pub fn find_study(app: &App, uid: &str) -> Result<StudyId, String> {
    let library = app.library().ok_or("no library")?;
    let found = library.studies_by_study_instance_uid(uid);
    let found = found.map_err(|e| e.to_string())?;
    found
        .first()
        .map(|s| s.id)
        .ok_or("no such study".to_owned())
}

/// The largest part, when the library has split it.
pub fn find_series(app: &App, uid: &str) -> Result<SeriesRow, String> {
    let library = app.library().ok_or("no library")?;
    let image = library.files_by_sop_instance_uid(uid);
    let part = image.ok().and_then(|files| files.first().map(|f| f.series));
    let studies = library.studies(&Default::default());
    let mut found: Vec<SeriesRow> = Vec::new();
    for study in studies.map_err(|e| e.to_string())?.rows {
        let series = library.series(study.id).map_err(|e| e.to_string())?;
        let has = |s: &SeriesRow| match part {
            Some(part) => s.id == part,
            None => s.series_instance_uids.iter().any(|u| u == uid),
        };
        found.extend(series.into_iter().filter(has));
    }
    let largest = found.into_iter().max_by_key(|s| s.frame_count);
    largest.ok_or("no such series".into())
}

fn other(stage: &Stage, app: &App) -> Result<ViewId, String> {
    let view = stage.view.ok_or("no open study")?;
    Ok(app.pair_of(view).ok_or("no pair")?.other(view))
}

fn content(view: Option<&StudyView>, tile: usize) -> Result<&Content, String> {
    let tile = view.ok_or("no open study")?.tiles().get(tile);
    tile.and_then(Tile::content)
        .ok_or("no series in the tile".into())
}

/// What all tiles of the study, and of the one beside it, show.
fn shown(stage: &Stage, app: &App) -> Value {
    let of = |view: Option<&StudyView>| -> Vec<Value> {
        let tiles = view.map(StudyView::tiles).unwrap_or_default();
        tiles.iter().filter_map(Tile::content).map(tile).collect()
    };
    let second = other(stage, app).ok().and_then(|v| app.view(v));
    json!({
        "tiles": of(stage.view(app)),
        "beside": of(second),
        "link": stage.view(app).and_then(StudyView::pair_status),
    })
}

fn tile(c: &Content) -> Value {
    let header = c.shown().map(|(_, f)| &f.header);
    let view = c.viewport.view();
    let letters = header.zip(view.as_ref());
    let letters = letters.map(|(h, v): (_, &ViewTransform)| {
        let EdgeLabels {
            left,
            right,
            top,
            bottom,
            ..
        } = header_edge_labels(h, v);
        [left, right, top, bottom]
    });
    let window = c.viewport.windowing();
    let lines = c.marks.lines.iter();
    json!({
        "images": c.viewport.frame_count(),
        "image_from_1": c.shown().map(|s| s.0 + 1),
        "instance": header.and_then(|h| h.file.instance_uid.clone()),
        "frame": header.map(|h| h.frame),
        "origin": header.and_then(|h| h.geometry.as_ref()).map(|g| g.origin),
        "window": window.map(|w| [w.window.center, w.window.width]),
        "zoom": view.map(|v| v.zoom),
        "letters": letters,
        "lines": lines.map(|(_, l, now)| json!({ "from": l.from, "to": l.to, "current": now }))
            .collect::<Vec<_>>(),
        "refused": c.marks.refused,
        "over": c.over().map(|o| o.name()),
        "state": format!("{:?}", c.state()),
    })
}

fn order(c: &Content) -> Value {
    let headers = (0..c.viewport.frame_count()).map(|i| c.header_of(i));
    let images = headers.map(|h| {
        h.map(|h| {
            json!({
                "instance": h.file.instance_uid,
                "frame": h.frame,
                "origin": h.geometry.as_ref().map(|g| g.origin),
                "spacing": h.pixel_spacing,
                "size": [h.width, h.height],
                "unit": h.unit.label(),
                "suv_factor": h.suv_factor,
            })
        })
    });
    json!({ "split": c.row.split_label, "images": images.collect::<Vec<_>>() })
}

fn measured(stage: &Stage, app: &App, tile: usize, points: &[[u32; 2]]) -> Result<Value, String> {
    let view = stage.view(app).ok_or("no open study")?;
    let content = content(Some(view), tile)?;
    let (_, loaded) = content.shown().ok_or("no image")?;
    let frame = &loaded.frame;
    let value = |[x, y]: &[u32; 2]| {
        let at = (*x < frame.width).then_some((y * frame.width + x) as usize)?;
        match &frame.pixels {
            Pixels::Gray(v) => v.get(at).map(|v| json!(v)),
            Pixels::Rgba8(v) => v.as_chunks::<4>().0.get(at).map(|v| json!(v)),
        }
    };
    let spacing = Spacing::of_frame(frame);
    let roi = |r: &Roi| {
        let stats = match r.shape {
            Shape::Length { .. } => None,
            _ => r.statistics(frame, Channel::default()).ok(),
        };
        json!({
            "shape": format!("{:?}", r.shape),
            "area": r.area(spacing),
            "length": r.length(spacing),
            "unit": format!("{:?}", spacing.unit()),
            "stats": stats.map(|s| json!({
                "count": s.count, "mean": s.mean, "sd": s.sd, "min": s.min, "max": s.max,
            })),
        })
    };
    let rois = view.rois();
    let labels = rois.labels().iter().filter(|l| l.tile == tile);
    Ok(json!({
        "instance": loaded.header.file.instance_uid,
        "unit": loaded.header.unit.label(),
        "suv_factor": loaded.header.suv_factor,
        "spacing": frame.pixel_spacing,
        "points": points.iter().map(|p| json!({ "at": p, "value": value(p) })).collect::<Vec<_>>(),
        "rois": rois.on_image(tile).iter().map(|r| roi(r)).collect::<Vec<_>>(),
        // As a user reads them.
        "texts": labels.map(|l| l.lines.clone()).collect::<Vec<_>>(),
    }))
}

fn sample(s: Option<viewer_mpr::Sample>) -> Value {
    s.map_or(
        Value::Null,
        |s| json!({ "value": s.value, "unit": s.unit.label(), "suv": s.suv }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<usize, String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("viewer-script-{}-{n}.json", std::process::id());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, text).unwrap();
        let steps = steps(Some(&file)).map(|s| s.len());
        std::fs::remove_file(&file).unwrap();
        steps
    }

    #[test]
    fn reads_all_kinds_of_steps() {
        let text = r#"{"steps": [
            {"name": "a", "do": "open", "study": "1", "series": ["1.1", "1.2"], "layout": [1, 2]},
            {"name": "b", "do": "image", "tile": 0, "instance": "1.1.5", "window": [40, 400]},
            {"name": "c", "do": "measure", "tile": 0, "points": [[1, 2]],
             "length": [[0, 0], [3, 4]], "rect": [[0.5, 0.5], [3.5, 3.5]], "oval": [[5, 5], [2.3, 1.3]]},
            {"name": "d", "do": "order", "tile": 0},
            {"name": "e", "do": "walk", "tile": 0},
            {"name": "f", "do": "beside", "study": "2", "series": "2.1"},
            {"name": "g", "do": "match"},
            {"name": "h", "do": "mpr", "series": "1.1", "over": "1.2", "at": [0, 0, 0],
             "points": [[1, 1, 1]], "window": null, "slab": [5, "max"]},
            {"name": "i", "do": "volume", "series": "1.1", "mode": "volume", "from": "front",
             "window": [250, 500], "remove": [[1, 2, 3], 250]},
            {"name": "k", "do": "hand", "tile": 0, "hold": ["ctrl"], "moves": [
             {"drag": [[1, 2], [3, 4.5]]}, {"wheel": [[1, 2], -3]}, {"key": "L"},
             {"double_click": [5, 5]}, {"right_click": [5, 5]}]},
            {"name": "j-2", "do": "close"}]}"#;
        assert_eq!(read(text), Ok(11));
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        assert!(steps(None).is_err());
        assert!(read(r#"{"steps": [{"name": "a", "do": "dance"}]}"#).is_err());
        let path = r#"{"steps": [{"name": "../a", "do": "close"}]}"#;
        assert!(read(path).unwrap_err().contains("cannot be called"));
    }
}
