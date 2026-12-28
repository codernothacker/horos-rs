//! 3D Endoscopy, flights, and two eyes. Expectations: the middle of the tubes in the data is
//! known from how they were made.

use super::volume3d::{Do, FULL_LIMIT, Pick, Pixels, Steps, no_draft, scene, series, steps_of};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureTab, Kind, Request};
use crate::movie::Format;
use crate::volume3d::{Goal, How, Mode, Panel, Route, Scene};
use eframe::egui::{self, ViewportCommand, ViewportId, vec2};
use std::time::Duration;
use viewer_flight::Fill;
use viewer_render::ViewFrom;
use viewer_types::Vec3;

const INSIDE: u32 = 1;
const OUTSIDE: u32 = 2;
/// As in `examples/make_test_data/fly.rs`.
const BEND: f64 = 34.0;
const LEGS: [f64; 2] = [22.0, 52.0];
const AIR_Y: f64 = -13.0;
const VESSEL_Y: f64 = 19.0;

/// From the middle of a tube in this plane.
fn from_middle([x, y, z]: Vec3, plane: f64) -> f64 {
    let across = if z > LEGS[1] {
        x.hypot(z - LEGS[1]) - BEND
    } else {
        (x.abs() - BEND).hypot((LEGS[0] - z).max(0.0))
    };
    across.hypot(y - plane)
}

fn end(side: f64, plane: f64) -> Vec3 {
    [side * BEND, plane, LEGS[0] + 3.0]
}

type Work = fn(&mut Scene);

pub fn steps() -> Steps {
    let look = |name: &str, tab, work: Work| -> Box<dyn Step> {
        let name = name.to_owned();
        Box::new(Do { name, tab, work })
    };
    let equal = |name, tab, right| -> Box<dyn Step> { Box::new(Pixels { name, tab, right }) };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    vec![
        size(1000.0),
        Box::new(Pick("EX-4100")),
        Box::new(Open("endoscopy", INSIDE, Command::OpenEndoscopy)),
        look("endoscopy-panel", INSIDE, |s| s.panel = Some(Panel::Fly)),
        equal("pixels-endoscopy", INSIDE, false),
        Box::new(Way("path-air", AIR_Y, 9.0)),
        Box::new(Keys("key-pictures", |_| {})),
        look("in-the-bend", INSIDE, |s| {
            s.go_to_frame(s.fly.flight.count() / 2);
        }),
        Box::new(Keys("key-pictures-in-the-bend", |_| {})),
        Box::new(Twice("coronal-enlarged-1000", true)),
        size(1600.0),
        Box::new(Pointer("value-in-the-coronal-plane")),
        size(2752.0),
        Box::new(Pointer("value-in-the-coronal-plane-2752")),
        Box::new(Twice("planes-alike-2752", false)),
        size(1600.0),
        Box::new(Pointer("value-in-a-small-plane")),
        size(1000.0),
        Box::new(Play(0)),
        Box::new(File),
        // The whole way would take minutes, twice.
        look("a-part-of-the-way", INSIDE, |s| {
            s.fly.flight.keys.truncate(3);
            s.go_to_frame(0);
        }),
        Box::new(Film("fly-thru-endoscopy.mp4", INSIDE)),
        Box::new(InStudy),
        look("camera-in-the-wall", INSIDE, |s| {
            let at = [0.0, 0.0, 40.0];
            s.move_camera(at);
        }),
        look("camera-outside", INSIDE, |s| {
            s.move_camera([90.0, 0.0, 60.0]);
        }),
        look("back-inside", INSIDE, |s| s.go_to_hollow()),
        look("vessel", INSIDE, |s| {
            s.fly.reset();
            s.go_inside(Fill::Contrast);
        }),
        Box::new(Way("path-vessel", VESSEL_Y, 4.0)),
        look("in-the-vessel", INSIDE, |s| {
            s.go_to_frame(s.fly.flight.count() / 3);
        }),
        look("endoscopy-side-by-side", INSIDE, |s| {
            s.set_stereo(How::SideBySide);
        }),
        equal("pixels-left-eye", INSIDE, false),
        equal("pixels-right-eye", INSIDE, true),
        look("endoscopy-red-cyan", INSIDE, |s| {
            s.set_stereo(How::RedCyan);
        }),
        Box::new(Open("rendering", OUTSIDE, Command::OpenRendering)),
        look("rendering-keys", OUTSIDE, |s| {
            s.panel = Some(Panel::Fly);
            s.look_from(ViewFrom::Anterior);
            s.add_key();
            s.turn([150.0, 20.0]);
            s.zoom_at(1.8, [200.0, 200.0]);
            s.add_key();
            s.turn([150.0, -60.0]);
            s.add_key();
            s.go_to_frame(30);
        }),
        Box::new(OutsideKeys),
        Box::new(Film("fly-thru-rendering.mp4", OUTSIDE)),
        look("rendering-side-by-side", OUTSIDE, |s| {
            s.set_stereo(How::SideBySide);
        }),
        look("mip-flight", OUTSIDE, |s| {
            s.set_stereo(How::Off);
            s.fly.reset();
            s.mode = Mode::Mip;
            s.add_key();
            s.turn([200.0, 0.0]);
            s.look.window.width *= 2.0;
            s.add_key();
            s.go_to_frame(25);
        }),
        equal("pixels-mip-flight", OUTSIDE, false),
        size(2752.0),
    ]
}

/// The width of the main window. A small screen may not have room for the widest one.
pub struct Size(pub f32);

impl Size {
    pub fn is_there(&self, app: &App) -> bool {
        let width = app.width_in_points();
        (width - self.0).abs() < 40.0 || (self.0 > 1000.0 && width > 1000.0)
    }
}

impl Step for Size {
    fn resizes(&self) -> bool {
        true
    }

    fn name(&self) -> String {
        format!("width-{:.0}", self.0)
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let height = if self.0 > 1500.0 { 960.0 } else { 700.0 };
        let size = ViewportCommand::InnerSize(vec2(self.0, height));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let width = app.width_in_points();
        stage.note = Some(format!("{width:.0} points wide"));
        Ok(self.is_there(app) && stage.settled(app))
    }
}

struct Open(&'static str, u32, fn(viewer_library::SeriesId) -> Command);

impl Step for Open {
    fn name(&self) -> String {
        self.0.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let command = self.2(series(app, "Hollow organs")?);
        stage.tab = Some(FeatureTab(Kind::Volume3d, self.1));
        app.request(Request::To(Kind::Volume3d, command));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let tab = FeatureTab(Kind::Volume3d, self.1);
        Ok(app.feature_window(tab) == Some(false) && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let scene = scene(app, self.1)?;
        stage.note = Some(steps_of(scene));
        if let Some(endo) = &scene.endo {
            let far = from_middle(endo.pose.at, AIR_Y);
            if far > 9.0 {
                return Err(format!("the camera begins {far:.1} mm from the middle"));
            }
        }
        no_draft(scene)
    }
}

/// The way from one end of a tube to the other.
struct Way(&'static str, f64, f64);

impl Step for Way {
    fn name(&self) -> String {
        self.0.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let scene = scene(app, INSIDE)?;
        scene.fly.ends = [-1.0, 1.0].map(|side| Some(end(side, self.1)));
        scene.find_way();
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let scene = scene(app, INSIDE)?;
        if let Some(Err(e)) = &scene.fly.said {
            return Err(e.clone());
        }
        let flight = &scene.fly.flight;
        let all = (0..flight.count()).filter_map(|n| flight.pose(n));
        let far: Vec<f64> = all.map(|p| from_middle(p.at, self.1)).collect();
        let most = far.iter().copied().fold(0.0, f64::max);
        stage.note = Some(format!(
            "{} keys, {} images, at most {most:.2} mm from the middle",
            flight.keys.len(),
            far.len()
        ));
        match far.len() {
            0..50 => Err("there is no flight".into()),
            _ if most > self.2 / 2.0 => Err(format!("it is {most:.1} mm from the middle")),
            _ => Ok(()),
        }
    }
}

/// Changes something, and waits for the small pictures that can be seen.
struct Keys(&'static str, Work);

fn has_key_pictures(app: &mut App, tab: u32) -> Result<bool, String> {
    Ok(scene(app, tab)?.fly.small.is_complete())
}

impl Step for Keys {
    fn name(&self) -> String {
        self.0.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.1)(scene(app, INSIDE)?);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(has_key_pictures(app, INSIDE)? && stage.settled(app))
    }
}

/// The same for the flight around the volume.
struct OutsideKeys;

impl Step for OutsideKeys {
    fn name(&self) -> String {
        "rendering-key-pictures".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<(), String> {
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(has_key_pictures(app, OUTSIDE)? && stage.settled(app))
    }
}

/// The middle of the coronal plane.
fn coronal(app: &mut App) -> Result<egui::Rect, String> {
    let place = scene(app, INSIDE)?.planes.places[1];
    Ok(place.ok_or("no coronal plane")?.0)
}

/// A double click in the coronal plane. Both clicks are in one frame, as on a slow computer.
struct Twice(&'static str, bool);

impl Step for Twice {
    fn name(&self) -> String {
        self.0.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let pos = coronal(app)?.center() + vec2(9.0, 7.0);
        let mut events = vec![egui::Event::PointerMoved(pos)];
        events.extend(
            [true, false, true, false].map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }),
        );
        super::send_events(ctx, events);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(scene(app, INSIDE)?.planes.is_enlarged() == self.1 && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let (size, scene) = (coronal(app)?.size(), scene(app, INSIDE)?);
        stage.note = Some(format!("the coronal plane has {size:?}"));
        let middle = scene.fly.flight.pose(scene.fly.frame);
        let stayed = scene.endo.map(|e| e.pose) == middle;
        stayed.then_some(()).ok_or("the camera has moved".into())
    }
}

/// The pointer stands still in the coronal plane, over the path.
struct Pointer(&'static str);

impl Step for Pointer {
    fn name(&self) -> String {
        self.0.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let at = coronal(app)?.center() + vec2(20.0, 20.0);
        super::send_events(ctx, vec![egui::Event::PointerMoved(at)]);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.elapsed() > Duration::from_millis(400) && stage.settled(app))
    }
}

/// A part of the flight as a user sees it.
struct Play(u32);

const PLAYED: u32 = 24;

impl Step for Play {
    fn name(&self) -> String {
        "fly".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let scene = scene(app, INSIDE)?;
        self.0 = scene.fly.flight.count().saturating_sub(PLAYED);
        scene.go_to_frame(self.0);
        scene.play();
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let scene = scene(app, INSIDE)?;
        if scene.fly.is_playing() {
            let seconds = stage.elapsed().as_secs_f64();
            let done = scene.fly.frame - self.0;
            stage.note = Some(format!(
                "{:.1} images in a second",
                f64::from(done) / seconds
            ));
        }
        Ok(!scene.fly.is_playing() && stage.settled(app))
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let fly = &scene(app, INSIDE)?.fly;
        let ended = fly.frame + 1 == fly.flight.count();
        ended.then_some(()).ok_or("it stopped on the way".into())
    }
}

/// Saves the path, removes it, and opens it again.
struct File;

impl Step for File {
    fn name(&self) -> String {
        "path-file".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let path = stage.dir.join("path.flight");
        let scene = scene(app, INSIDE)?;
        scene.flight_to(&path)?;
        let before = scene.fly.flight.clone();
        scene.fly.reset();
        scene.flight_from(&path)?;
        let same = scene.fly.flight == before;
        same.then_some(()).ok_or("the path has changed".into())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }
}

/// So few images, as each takes seconds without a graphics card.
const IMAGES: u32 = 4;

fn film(app: &mut App, tab: u32, goal: Goal) -> Result<(), String> {
    let done = app.with_features(|f, cx| {
        let gfx = f.volume3d.gfx.clone().ok_or("no graphics")?;
        let window = f.volume3d.window_mut(tab).ok_or("no window")?;
        let scene = window.scene_mut().ok_or("no volume")?;
        scene.fly.flight.frames = IMAGES;
        scene.film((goal, Route::Flight), 1.0, None, &gfx, &cx.services)
    });
    done.ok_or("the library is not open")?
}

/// Each key position is an image, however few are wanted.
fn images(app: &mut App, tab: u32) -> Result<u32, String> {
    Ok(IMAGES.max(scene(app, tab)?.fly.flight.keys.len() as u32))
}

struct Film(&'static str, u32);

impl Step for Film {
    fn name(&self) -> String {
        self.0.trim_end_matches(".mp4").into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        2 * FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let dir = std::path::absolute(&stage.dir).map_err(|e| e.kind().to_string())?;
        let goal = match crate::movie::encoder() {
            Ok(()) => Goal::File(dir.join(self.0), Format::Mp4),
            Err(_) => Goal::File(dir, Format::Png),
        };
        film(app, self.1, goal)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(!scene(app, self.1)?.turning.is_busy() && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let said = scene(app, self.1)?.turning.said.clone();
        said.ok_or("nothing was said")??;
        if let Err(e) = crate::movie::encoder() {
            stage.note = Some(format!("MP4 NOT TESTED: {e}"));
            return Ok(());
        }
        let count = images(app, self.1)?;
        let film = viewer_video::encode::written(&stage.dir.join(self.0));
        let film = film.map_err(|e| e.to_string())?;
        stage.note = Some(format!("{film:?}"));
        match film.pictures == count && film.is_even(10.0) {
            true => Ok(()),
            false => Err(format!("wrong times, or not {count} images: {film:?}")),
        }
    }
}

/// The flight as a new series.
struct InStudy;

impl Step for InStudy {
    fn name(&self) -> String {
        "fly-thru-in-the-study".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        2 * FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let ids = scene(app, INSIDE)?.ids.ok_or("the study is not known")?;
        film(app, INSIDE, Goal::Study(ids.0, ids.1))
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(!scene(app, INSIDE)?.turning.is_busy() && stage.settled(app))
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let said = scene(app, INSIDE)?.turning.said.clone();
        said.ok_or("nothing was said")??;
        let count = images(app, INSIDE)?;
        let ids = scene(app, INSIDE)?.ids.ok_or("the study is not known")?;
        let made = app.with_features(|_, cx| cx.services.library.series(ids.0));
        let made = made.ok_or("the library is not open")?;
        let made = made.map_err(|e| e.to_string())?;
        let ours = made.iter().find(|s| s.description == "Fly Thru");
        match ours.map(|s| s.image_count) {
            Some(n) if n == count => Ok(()),
            n => Err(format!("the series has {n:?} images")),
        }
    }
}
