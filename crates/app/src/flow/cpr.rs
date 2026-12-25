//! Steps for curved reformation. Data: `examples/make_test_data/cpr.rs`.

use super::base::{Dock, TearOff};
use super::mpr::{PIXEL_TOLERANCE, Pick, series};
use super::{Picture, PixelCheck, Stage, Step};
use crate::app::App;
use crate::cpr::{Kind as Curved, Layout, Said, Tool, Window, between_edges};
use crate::feature::{Command, FeatureTab, Kind, Request};
use crate::mpr::Scene;
use crate::timing::Action;
use eframe::egui::{self, ColorImage, ViewportId};
use std::f64::consts::PI;
use viewer_cpr::Edit;
use viewer_mpr::{Command as Move, SlabMode};
use viewer_types::Vec3;

/// The tube, as in the test data.
const RADIUS: f64 = 40.0;
const LUMEN: f64 = 12.0;
const BEYOND: f64 = 8.0;
/// Between the values in the tube and around it.
const HALF: f64 = 170.0;
/// Pixels in a million that may differ: along edges and at the border of the volume the
/// adapter computes with fewer digits.
const EDGES: usize = 200;

type Steps = Vec<Box<dyn Step>>;
type Work = fn(&mut Window) -> Result<(), String>;
type Check = fn(&mut Window, &ColorImage, &mut Stage) -> Result<(), String>;

pub fn steps() -> Steps {
    let look = |name, tab, work, check| -> Box<dyn Step> {
        Box::new(Do {
            name,
            tab,
            bare: false,
            work,
            check,
        })
    };
    let bare = |name, check| -> Box<dyn Step> {
        Box::new(Do {
            name,
            tab: 1,
            bare: true,
            work: |_| Ok(()),
            check,
        })
    };
    let mut steps: Steps = vec![
        Box::new(Pick("EX-5000")),
        Box::new(Open("curved-tube", Kind::Cpr, 1, "Curved tube")),
        look("path-through-the-tube", 1, set_path, |w, _, stage| {
            let length = w.curve.length_mm();
            stage.note = Some(format!("{length:.2} mm along the centreline"));
            near("the length of the path", length, PI * RADIUS + 2.0 * BEYOND)
        }),
        bare("pixels-straightened", pixels),
        bare("tube-length-and-diameter", tube),
        look("measured", 1, measure, |w, _, stage| {
            let texts: Vec<String> = w.curve.measures.iter().filter_map(|m| text(w, m)).collect();
            stage.note = Some(texts.join("; "));
            if texts.len() == 3 {
                Ok(())
            } else {
                Err(format!("{} of 3 lengths", texts.len()))
            }
        }),
        look("turned", 1, |w| turn(w, 0.9), fine),
        bare("pixels-turned", pixels),
        look("folded-and-outside", 1, wide, |w, _, stage| {
            let made = w.curve.curved.made.as_ref().ok_or("no picture")?;
            let outside = made.share_outside;
            stage.note = Some(format!(
                "{} folded rows, {outside:.3} outside",
                made.folded.len()
            ));
            if made.folded.is_empty() || outside <= 0.0 {
                return Err("neither the fold nor the edge of the volume is marked".into());
            }
            Ok(())
        }),
        look("stretched", 1, stretched, fine),
        bare("pixels-stretched", pixels),
        look("curved-view-alone", 1, alone, fine),
        bare("pixels-alone", pixels),
        look("all-views-again", 1, together, fine),
        Box::new(Drag {
            name: "slab-turned-each-frame",
            left: 40,
            work: |w, i| {
                w.curve.shape.slab.mode = SlabMode::Max;
                w.curve.shape.slab.thickness = 10.0;
                turn(w, 0.02 * f64::from(i))
            },
        }),
        bare("pixels-slab", pixels),
        Box::new(Drag {
            name: "point-dragged-each-frame",
            left: 40,
            work: |w, i| {
                let mut to = w.curve.points()[7];
                to[0] += 0.4 * if i > 20 { 1.0 } else { -1.0 };
                move_point(w, 7, to)
            },
        }),
        bare("pixels-after-drag", pixels),
        look("path-saved", 1, save_path, |w, _, stage| {
            said(w, stage, |s| matches!(s, Said::Fine(_)))
        }),
        look("path-opened", 1, open_path, |w, _, stage| {
            said(w, stage, |s| matches!(s, Said::Fine(_)))?;
            let length = w.curve.length_mm();
            stage.note = Some(format!("{length:.2} mm along the centreline"));
            // One point was dragged by 0.4 mm before.
            near("the length of the path", length, PI * RADIUS + 2.0 * BEYOND)
        }),
        bare("pixels-of-the-opened-path", pixels),
        look("path-of-other-images", 1, open_other_path, |w, _, stage| {
            said(w, stage, |s| matches!(s, Said::Failed(_)))
        }),
        look("automatic-path", 1, automatic, |w, _, stage| {
            if let Some(e) = &w.curve.search_error {
                return Err(e.clone());
            }
            let length = w.curve.length_mm();
            let points = w.curve.points().len();
            stage.note = Some(format!("{length:.2} mm with {points} points"));
            if !w.curve.is_proposed() {
                return Err("the path is not marked as automatic".into());
            }
            let wanted = PI * RADIUS - 20.0;
            if (length / wanted - 1.0).abs() > 0.03 {
                return Err(format!("{length:.2} mm in place of {wanted:.2}"));
            }
            Ok(())
        }),
    ];
    for round in 1..=3 {
        steps.push(Box::new(TearOff(round)));
        steps.push(Box::new(Dock(round)));
    }
    let second = "Interrupted tube";
    steps.push(Box::new(Open(
        "mpr-of-the-same-series",
        Kind::Mpr,
        1,
        second,
    )));
    steps.push(Box::new(Open(
        "volume-of-the-mpr-window",
        Kind::Cpr,
        2,
        second,
    )));
    steps.push(Box::new(Shared));
    steps.push(look("no-automatic-path", 2, automatic, |w, _, stage| {
        let refused = w.curve.search_error.clone();
        stage.note.clone_from(&refused);
        if refused.is_none() || !w.curve.points().is_empty() {
            return Err("a path was found through a gap".into());
        }
        Ok(())
    }));
    steps
}

fn near(what: &str, value: f64, wanted: f64) -> Result<(), String> {
    if (value / wanted - 1.0).abs() < 0.01 {
        return Ok(());
    }
    Err(format!("{what}: {value:.2} mm in place of {wanted:.2}"))
}

fn fine(_: &mut Window, _: &ColorImage, _: &mut Stage) -> Result<(), String> {
    Ok(())
}

/// The middle of the tube at a distance from its start.
fn middle(along: f64) -> Vec3 {
    const CENTER: Vec3 = [0.0, 10.0, 45.0];
    const U: Vec3 = [0.8, 0.36, 0.48];
    const V: Vec3 = [0.0, -0.8, 0.6];
    let part = along.clamp(0.0, PI * RADIUS);
    let (sin, cos) = (part / RADIUS).sin_cos();
    let rest = along - part;
    std::array::from_fn(|i| {
        CENTER[i] + U[i] * (RADIUS * cos - rest * sin) + V[i] * (RADIUS * sin + rest * cos)
    })
}

fn scene(w: &mut Window) -> Result<&mut Scene, String> {
    let scene = w.planes.scene_mut();
    scene.ok_or_else(|| "the window shows no volume".into())
}

fn set_path(w: &mut Window) -> Result<(), String> {
    let length = PI * RADIUS;
    let inside = (0..=12).map(|i| length * f64::from(i) / 12.0);
    let before = [-BEYOND, -BEYOND / 2.0];
    let after = [length + BEYOND / 2.0, length + BEYOND];
    let all = before.into_iter().chain(inside).chain(after);
    let points: Vec<Vec3> = all.map(middle).collect();
    if !w.curve.replace(&points) {
        return Err("the path was refused".into());
    }
    // So that half of the tube is half of the grey.
    let look = &mut scene(w)?.base.look;
    (look.window.center, look.window.width) = (HALF, 420.0);
    go(w, 60.0)
}

fn go(w: &mut Window, arc: f64) -> Result<(), String> {
    let scene = w.planes.scene_mut().ok_or("the window shows no volume")?;
    w.curve.go(scene, arc, None);
    Ok(())
}

fn turn(w: &mut Window, radians: f64) -> Result<(), String> {
    w.curve.shape.turn = radians;
    Ok(())
}

fn wide(w: &mut Window) -> Result<(), String> {
    // The normal then points to the centre of the circle or away from it.
    w.curve.shape.turn = inwards(w)?;
    w.curve.shape.width_mm = 110.0;
    Ok(())
}

/// The turn that brings the plane of the circle into the picture.
fn inwards(w: &Window) -> Result<f64, String> {
    let path = w.curve.path.as_ref().ok_or("no path")?;
    let frame = path.at(path.length().mm() / 2.0);
    let center = [0.0, 10.0, 45.0];
    let to: Vec3 = std::array::from_fn(|i| center[i] - frame.point[i]);
    let side = viewer_types::cross(frame.tangent, frame.normal);
    Ok(viewer_types::dot(to, side).atan2(viewer_types::dot(to, frame.normal)))
}

fn stretched(w: &mut Window) -> Result<(), String> {
    w.curve.shape.kind = Curved::Stretched;
    w.curve.shape.turn = 0.4;
    w.curve.shape.width_mm = 50.0;
    go(w, 90.0)
}

fn alone(w: &mut Window) -> Result<(), String> {
    w.curve.layout = Layout::Curved;
    w.curve.shape.kind = Curved::Straightened;
    Ok(())
}

fn together(w: &mut Window) -> Result<(), String> {
    w.curve.layout = Layout::All;
    w.curve.shape.width_mm = 60.0;
    Ok(())
}

fn move_point(w: &mut Window, index: usize, to: Vec3) -> Result<(), String> {
    if w.curve.edit(Edit::Move(index, to)) {
        return Ok(());
    }
    Err("the point was refused".into())
}

fn path_file(stage: &str) -> std::path::PathBuf {
    let name = format!("flow-{}-{stage}.cprpath", std::process::id());
    std::env::temp_dir().join(name)
}

fn save_path(w: &mut Window) -> Result<(), String> {
    w.files.save_to(path_file("path"), &w.curve, &w.planes)
}

fn open_path(w: &mut Window) -> Result<(), String> {
    w.curve.clear();
    w.files.open_from(&path_file("path"), &w.planes);
    Ok(())
}

/// The same path, as if it had been made on images elsewhere.
fn open_other_path(w: &mut Window) -> Result<(), String> {
    let (from, to) = (path_file("path"), path_file("other"));
    let failed = |e: std::io::Error| e.kind().to_string();
    let text = std::fs::read_to_string(&from).map_err(failed)?;
    std::fs::write(&to, text.replace("2.25.", "1.2.")).map_err(failed)?;
    w.files.open_from(&to, &w.planes);
    let _ = (std::fs::remove_file(from), std::fs::remove_file(to));
    Ok(())
}

fn said(w: &Window, stage: &mut Stage, right: fn(&Said) -> bool) -> Result<(), String> {
    let said = w
        .curve
        .said
        .as_ref()
        .ok_or("nothing is said about the file")?;
    let (Said::Fine(text) | Said::Other(text) | Said::Failed(text)) = said;
    stage.note = Some(text.clone());
    right(said).then_some(()).ok_or_else(|| text.clone())
}

fn automatic(w: &mut Window) -> Result<(), String> {
    let volume = scene(w)?.base.volume.clone().ok_or("no volume")?;
    let ends = [10.0, PI * RADIUS - 10.0].map(middle);
    w.curve.tool = Tool::Automatic;
    // The flow asks for frames all the time, so nobody has to be woken.
    w.curve
        .start_search(&volume, ends, &egui::Context::default());
    Ok(())
}

fn measure(w: &mut Window) -> Result<(), String> {
    let curve = &mut w.curve;
    curve.tool = Tool::Measure;
    let end = BEYOND + PI * RADIUS;
    for (section, from, to) in [
        (None, [0.0, BEYOND], [0.0, end]),
        (None, [-6.0, 40.0], [6.0, 40.0]),
        (Some(1), [-6.0, 0.0], [6.0, 0.0]),
    ] {
        curve.begin_measure(section, from);
        if let Some(m) = &mut curve.measuring {
            m.to = to;
        }
        curve.end_measure();
    }
    Ok(())
}

fn text(w: &Window, m: &crate::cpr::Measure) -> Option<String> {
    w.curve.length_of(m).map(|l| l.text().to_owned())
}

/// Length and diameter of the tube from the pixels on the screen.
fn tube(w: &mut Window, screen: &ColorImage, stage: &mut Stage) -> Result<(), String> {
    let map = w.curve.map().ok_or("no curved view")?;
    let [left, top, width, height] = w.curve.place.ok_or("no curved view")?.map(|n| n as usize);
    let grey = |x: usize, y: usize| f64::from(screen.pixels()[y * screen.width() + x].r());
    let center = map.point([0.0, 0.0]);
    let at = map.point([0.0, BEYOND + 70.0]);
    let level = |y: f32| -> Vec<f64> {
        let y = y.floor() as usize;
        (left..left + width).map(|x| grey(x, y)).collect()
    };
    let upright = |x: f32| -> Vec<f64> {
        let x = x.floor() as usize;
        (top..top + height).map(|y| grey(x, y)).collect()
    };
    // The path runs from left to right, or down.
    let (column, row) = if map.lies {
        (level(center.y), upright(at.x))
    } else {
        (upright(center.x), level(at.y))
    };
    let length = between_edges(&column, 127.5).ok_or("the tube has no ends")? * map.mm();
    let lumen = between_edges(&row, 127.5).ok_or("the tube has no sides")? * map.mm();
    stage.note = Some(format!(
        "length {length:.3} of {:.3} mm, diameter {lumen:.3} of {LUMEN} mm, pixel {:.3} mm",
        PI * RADIUS,
        map.mm()
    ));
    near("the length of the tube", length, PI * RADIUS)?;
    near("the diameter of the tube", lumen, LUMEN)
}

/// Compares the curved view and the cross sections with the reference on the CPU.
fn pixels(w: &mut Window, screen: &ColorImage, stage: &mut Stage) -> Result<(), String> {
    let scene = w.planes.scene().ok_or("no volume")?;
    let mut wrong = Vec::new();
    let mut notes = Vec::new();
    for (tile, area) in w.curve.expected(scene)?.into_iter().enumerate() {
        let [left, top, width, height] = area.place.map(|v| v as usize);
        let (mut within, mut edges, mut bright) = (0, 0, false);
        for y in 0..height {
            for x in 0..width {
                let shown = screen.pixels()[(top + y) * screen.width() + left + x];
                let wanted = area.pixels[y * width + x];
                let pairs = shown.to_array().into_iter().zip(wanted);
                let d = pairs.map(|(s, w)| s.abs_diff((w * 255.0).round() as u8));
                let d = d.max().unwrap_or(0);
                bright |= shown.r() > 40;
                if d > PIXEL_TOLERANCE {
                    edges += 1;
                } else {
                    within = within.max(d);
                }
            }
        }
        let compared = width * height;
        if !bright {
            wrong.push(format!("{} is black", area.name));
        }
        if edges > compared * EDGES / 1_000_000 {
            wrong.push(format!("{edges} of {compared} pixels in {}", area.name));
        }
        notes.push(format!("{}: {edges} differ", area.name));
        stage.pixels.push(PixelCheck {
            tile: tile + 1,
            image: 1,
            size: [width as u32, height as u32],
            compared: compared - edges,
            largest_difference: within,
        });
    }
    stage.note = Some(notes.join(", "));
    if wrong.is_empty() {
        return Ok(());
    }
    let wrong = wrong.join(", ");
    Err(format!("the screen differs from the reference: {wrong}"))
}

fn window(app: &mut App, tab: u32) -> Result<&mut Window, String> {
    let window = app.features.cpr.window_mut(tab);
    window.ok_or_else(|| "the window is not there".into())
}

fn finished(w: &Window) -> Result<(), String> {
    if w.curve.path.is_some() && w.curve.curved.is_behind() {
        return Err("a draft stayed on the screen".into());
    }
    Ok(())
}

/// Name, kind and number of the tab, and description of the series.
struct Open(&'static str, Kind, u32, &'static str);

impl Step for Open {
    fn name(&self) -> String {
        self.0.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let series = series(app, self.3)?;
        stage.tab = Some(FeatureTab(self.1, self.2));
        app.request(Request::To(self.1, Command::OpenSeries(series)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let tab = FeatureTab(self.1, self.2);
        Ok(app.feature_window(tab) == Some(false) && stage.settled(app))
    }
}

/// The second window holds the voxels and the texture of the MPR window, and shows them.
struct Shared;

impl Step for Shared {
    fn name(&self) -> String {
        "nothing-loaded-twice".into()
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let loaded = app.features.mpr.loaded();
        let own = window(app, 2)?;
        if own.bytes(&loaded) != 0 {
            return Err("the volume was loaded twice".into());
        }
        if !own.shares_texture() {
            return Err("the volume was sent to the GPU twice".into());
        }
        Ok(())
    }
}

/// A change that a user makes, and what has to be on the screen then.
struct Do {
    name: &'static str,
    tab: u32,
    /// Without lines and text, for comparisons.
    bare: bool,
    work: Work,
    check: Check,
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let window = window(app, self.tab)?;
        scene(window)?.bare = self.bare;
        (self.work)(window)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        pictures: &[Picture],
    ) -> Result<(), String> {
        let root = pictures.iter().find(|p| p.0 == ViewportId::ROOT);
        let screen = &root.ok_or("no picture of the main window")?.1;
        let window = window(app, self.tab)?;
        scene(window)?.bare = false;
        finished(window)?;
        (self.check)(window, screen, stage)
    }
}

/// Changes something in every frame, as a drag does. A draft may be shown until it stops.
struct Drag {
    name: &'static str,
    left: u32,
    work: fn(&mut Window, u32) -> Result<(), String>,
}

impl Step for Drag {
    fn name(&self) -> String {
        self.name.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if self.left == 0 {
            return Ok(stage.settled(app));
        }
        self.left -= 1;
        let window = window(app, 1)?;
        if self.left == 39 {
            window.curve.begin_drag();
        }
        (self.work)(window, self.left)?;
        if self.left == 0 {
            window.curve.end_drag();
        }
        let to = scene(window)?.planes.get().crosshair();
        scene(window)?.apply(Move::MoveCrosshair { to });
        Ok(false)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        finished(window(app, 1)?)
    }
}
