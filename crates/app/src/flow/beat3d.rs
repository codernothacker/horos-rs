//! A series in time in the 3D window and in MPR: played, and saved as movies. Data: the study
//! "Beat" of `examples/make_test_data/space.rs`, with a ball that is at another place in each
//! phase.

use super::fly::Size;
use super::volume3d::{Do, FULL_LIMIT, Pick, Steps, scene, series};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureTab, Kind, Request};
use crate::movie::Format;
use crate::mpr::film::Route as InMpr;
use crate::volume3d::{Goal, Mode, Panel, Route, Stage as Content};
use eframe::egui;
use std::path::PathBuf;
use std::time::Duration;
use viewer_mpr::View;
use viewer_types::Vec3;

const THREE: u32 = 1;
const PLANES: u32 = 1;
const PHASES: usize = 5;

/// Where the ball is, from the numbers of the data.
fn ball(phase: usize) -> Vec3 {
    [-40.0 + 20.0 * phase as f64, 0.0, 40.0]
}

pub fn steps() -> Steps {
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    let mut all: Steps = vec![
        size(1000.0),
        Box::new(Pick("EX-4601")),
        Box::new(Ask),
        Box::new(AllPhases),
        Box::new(Do {
            name: "phase-of-the-beat".into(),
            tab: THREE,
            work: |s| {
                s.mode = Mode::Volume;
                s.curve.set_window(viewer_types::Window {
                    center: 300.0,
                    width: 500.0,
                });
                s.panel = Some(Panel::Phases);
            },
        }),
        Box::new(Played { seen: Vec::new() }),
        Box::new(PhasesMovie),
        size(1600.0),
        size(2752.0),
        size(1000.0),
    ];
    for (name, route) in [
        ("mpr-rotation", InMpr::Turn),
        ("mpr-planes", InMpr::Planes),
        ("mpr-phases", InMpr::Phases),
    ] {
        all.push(Box::new(MprMovie { name, route }));
    }
    all.extend([
        size(1600.0),
        Box::new(MovieMenu),
        size(2752.0),
        size(1000.0),
    ]);
    all
}

/// A film where there is an encoder, or else a folder of images, which is told.
fn goal(stage: &Stage, name: &str) -> Result<(PathBuf, Format), String> {
    let dir = std::path::absolute(&stage.dir).map_err(|e| e.kind().to_string())?;
    let dir = dir.join(name);
    Ok(match crate::movie::encoder() {
        Ok(()) => (dir.with_extension("mp4"), Format::Mp4),
        Err(_) => {
            std::fs::create_dir_all(&dir).map_err(|e| e.kind().to_string())?;
            (dir, Format::Png)
        }
    })
}

fn has_pictures(stage: &mut Stage, name: &str, wanted: usize) -> Result<(), String> {
    let (to, format) = goal(stage, name)?;
    let found = match format {
        Format::Mp4 => {
            let film = viewer_video::encode::written(&to).map_err(|e| e.to_string())?;
            stage.note = Some(format!("{film:?}"));
            film.pictures as usize
        }
        _ => {
            stage.note = Some("MP4 NOT TESTED: there is no encoder".into());
            let files = std::fs::read_dir(to.join("Movie"));
            files.map_err(|e| e.kind().to_string())?.count()
        }
    };
    match found == wanted {
        true => Ok(()),
        false => Err(format!("{found} images in place of {wanted}")),
    }
}

/// The window asks which phase, or all of them.
struct Ask;

impl Step for Ask {
    fn name(&self) -> String {
        "which-phase".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let series = series(app, "Beat")?;
        stage.tab = Some(FeatureTab(Kind::Volume3d, THREE));
        app.request(Request::To(Kind::Volume3d, Command::OpenSeries(series)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let window = app.features.volume3d.window(THREE);
        Ok(matches!(window.map(|w| &w.stage), Some(Content::Parts(_))) && stage.settled(app))
    }
}

struct AllPhases;

impl Step for AllPhases {
    fn name(&self) -> String {
        "all-phases".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.with_features(|f, cx| f.volume3d.all_phases(THREE, cx));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(scene(app, THREE).is_ok_and(|s| s.phases.is_some()) && stage.settled(app))
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        match scene(app, THREE)?.phases.as_ref().map(|p| p.len()) {
            Some(PHASES) => Ok(()),
            n => Err(format!("{n:?} phases")),
        }
    }
}

/// Every phase once and the first again, each with its own volume.
struct Played {
    seen: Vec<usize>,
}

impl Step for Played {
    fn name(&self) -> String {
        "phases-played".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        scene(app, THREE)?.play_phases(true);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let s = scene(app, THREE)?;
        if self.seen.len() > PHASES {
            return Ok(stage.settled(app));
        }
        let Some(phase) = s.seen_phase() else {
            return Err("a picture without a phase".into());
        };
        if self.seen.last() != Some(&phase) {
            self.seen.push(phase);
        }
        if self.seen.len() > PHASES {
            s.play_phases(false);
        }
        Ok(false)
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        stage.note = Some(format!("phases {:?}", self.seen));
        let next = |p: &[usize]| p[1] == (p[0] + 1) % PHASES;
        if !self.seen.windows(2).all(next) {
            return Err("the phases came in another order".into());
        }
        let s = scene(app, THREE)?;
        let phase = s.seen_phase().ok_or("no phase")?;
        let value = s.volume.sample(ball(phase)).map_or(0.0, |v| v.value);
        // From 400, and 100 more in each.
        let wanted = 400.0 + 100.0 * phase as f64;
        ((value - wanted).abs() < 1.0)
            .then_some(())
            .ok_or(format!("{value} in the ball of phase {phase}"))
    }
}

struct PhasesMovie;

impl Step for PhasesMovie {
    fn name(&self) -> String {
        "phases-movie".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let (to, format) = goal(stage, "beat-3d")?;
        let done = app.with_features(|f, cx| {
            let gfx = f.volume3d.gfx.clone().ok_or("no graphics")?;
            let window = f.volume3d.window_mut(THREE).ok_or("no window")?;
            let scene = window.scene_mut().ok_or("no volume")?;
            let what = (Goal::File(to, format), Route::Phases);
            scene.film(what, 1.0, None, &gfx, &cx.services)
        });
        done.ok_or("the library is not open")?
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(!scene(app, THREE)?.turning.is_busy() && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let said = scene(app, THREE)?.turning.said.clone();
        said.ok_or("nothing was said")??;
        has_pictures(stage, "beat-3d", PHASES)
    }
}

/// "Movie Export" of MPR, opened with the mouse in a window of 1600 points.
struct MovieMenu;

impl Step for MovieMenu {
    fn name(&self) -> String {
        "movie-export-menu".into()
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        // The bar is in the middle of the lower edge, and no wider than all its tools.
        let pos = ctx.content_rect().center_bottom() + egui::vec2(443.0, -52.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let moved = egui::Event::PointerMoved(pos);
        super::send_events(ctx, vec![moved, button(true), button(false)]);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        Ok(egui::Popup::is_any_open(ctx) && stage.settled(app))
    }
}

/// Movie Export of MPR.
struct MprMovie {
    name: &'static str,
    route: InMpr,
}

impl MprMovie {
    /// Of the first plane that is open, once all is there.
    fn start(
        &self,
        stage: &Stage,
        app: &mut App,
        fonts: egui::FontDefinitions,
    ) -> Result<(), String> {
        let (to, format) = goal(stage, self.name)?;
        let done = app.with_features(|f, cx| {
            let window = f.mpr.window_mut(PLANES).ok_or("no window")?;
            let scene = window.scene_mut().ok_or("no planes")?;
            scene.active = View::Coronal;
            (scene.filming.route, scene.filming.count) = (self.route, 12);
            if self.route == InMpr::Planes {
                let mut range = scene.range(View::Coronal);
                (range.from, range.to, range.every) = (-20.0, 20.0, 5.0);
                scene.saving.range = Some(range);
            }
            let order = scene.sequence(1 << 30)?;
            let movie = scene.movie_to(to, format, fonts, 1.0);
            scene.saving.start_movie(order, movie, cx.services);
            Ok::<_, String>(())
        });
        done.ok_or("the library is not open")?
    }
}

impl Step for MprMovie {
    fn name(&self) -> String {
        self.name.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let (_, series) = scene(app, THREE)?.ids.ok_or("the study is not known")?;
        stage.tab = Some(FeatureTab(Kind::Mpr, PLANES));
        if app.features.mpr.window(PLANES).is_none() {
            app.request(Request::To(Kind::Mpr, Command::OpenSeries(series)));
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let there = app.feature_window(FeatureTab(Kind::Mpr, PLANES)) == Some(false);
        if !there || !stage.settled(app) {
            return Ok(false);
        }
        let window = app.features.mpr.window(PLANES);
        let scene = window.and_then(|w| w.scene()).ok_or("no planes")?;
        if scene.saving.is_busy() {
            return Ok(false);
        }
        // Once for each movie: the file of this one is not there yet.
        let (to, format) = goal(stage, self.name)?;
        let made = match format {
            Format::Mp4 => to.exists(),
            _ => to.join("Movie").exists(),
        };
        if made {
            return Ok(true);
        }
        if let Some(Err(why)) = &scene.saving.said {
            return Err(why.clone());
        }
        let fonts = ctx.fonts(|f| f.definitions().clone());
        self.start(stage, app, fonts)?;
        Ok(false)
    }

    fn check(&mut self, stage: &mut Stage, _: &mut App, _: &[Picture]) -> Result<(), String> {
        let wanted = match self.route {
            InMpr::Turn => 12,
            InMpr::Planes => 9,
            InMpr::Phases => PHASES,
        };
        has_pictures(stage, self.name, wanted)
    }
}
