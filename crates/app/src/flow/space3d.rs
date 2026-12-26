//! Measuring in the 3D window. Data: `examples/make_test_data/space.rs`. How far the two balls
//! are apart follows from the numbers there alone.

use super::fly::Size;
use super::volume3d::{Do, FULL_LIMIT, Pick, Save, Steps, Work, open, scene};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{FeatureTab, Kind};
use crate::mpr::measure::value;
use crate::volume3d::{Mode, Scene, Tool};
use eframe::egui;
use std::time::Duration;
use viewer_library::SpaceMeasure;
use viewer_render::ViewFrom;
use viewer_types::{Vec3, Window as Levels};

const TAB: u32 = 1;
const BALL_A: Vec3 = [-35.0, -20.0, 36.0];
const BALL_B: Vec3 = [32.0, 25.0, 96.0];
const RADIUS: f64 = 11.0;

pub fn steps() -> Steps {
    let look = |name: &str, work: Work| -> Box<dyn Step> {
        let name = name.to_owned();
        Box::new(Do {
            name,
            tab: TAB,
            work,
        })
    };
    let click = |name, tool, at, check| -> Box<dyn Step> {
        Box::new(Click {
            name,
            tool,
            at,
            check,
        })
    };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    vec![
        size(1000.0),
        Box::new(Pick("EX-4600")),
        open("bones", TAB, "Bones"),
        look("bone-is-seen", |s| bone(s, 400.0, 20.0)),
        click("first-end", Tool::Length, BALL_A, |s| {
            let begun = s.measures.begun.ok_or("no first end")?;
            near(begun.at[1], BALL_A[1] - RADIUS, "the first end")
        }),
        click("length", Tool::Length, BALL_B, |s| {
            let m = last(s)?;
            near(m.points[1][1], BALL_B[1] - RADIUS, "the second end")?;
            // 67, 45 and 60 mm. In the picture it looks like 90 mm.
            let mm = value(&m.points).unwrap_or_default();
            near(mm, 100.5, "the length")?;
            m.sight.is_none().then_some(()).ok_or("not certain".into())
        }),
        look("turned", |s| s.turn([90.0, 30.0])),
        look("seen-through", |s| {
            s.look_from(ViewFrom::Anterior);
            bone(s, 500.0, 1300.0);
        }),
        click("point-in-glass", Tool::Point, BALL_B, |s| {
            let m = last(s)?;
            let sight = m.sight.ok_or("glass is not certain")?;
            (!sight.projection)
                .then_some(())
                .ok_or("no rendering".into())
        }),
        look("mip", |s| s.mode = Mode::Mip),
        click("point-in-mip", Tool::Point, BALL_A, |s| {
            let sight = last(s)?.sight.ok_or("a projection is not certain")?;
            let [near_end, far_end] = sight.reach[0];
            near(
                far_end[1] - near_end[1],
                2.0 * RADIUS,
                "the depth of the ball",
            )
        }),
        size(1600.0),
        size(2752.0),
        size(1000.0),
        look("length-is-chosen", |s| {
            bone(s, 400.0, 20.0);
            let first = s.measured().first().map(|m| m.uid.clone());
            (s.measures.chosen, s.measures.end) = (first, 1);
        }),
        Box::new(Save(TAB)),
        Box::new(InMpr),
    ]
}

fn bone(s: &mut Scene, center: f64, width: f64) {
    s.mode = Mode::Volume;
    s.curve.set_window(Levels { center, width });
}

fn last(s: &Scene) -> Result<SpaceMeasure, String> {
    s.measured()
        .last()
        .cloned()
        .ok_or("nothing is measured".into())
}

/// Within the size of a voxel, which is 1.5, 1.5 and 2 mm.
fn near(found: f64, wanted: f64, what: &str) -> Result<(), String> {
    match (found - wanted).abs() <= 2.0 {
        true => Ok(()),
        false => Err(format!("{what} is {found:.2} mm in place of {wanted:.2}")),
    }
}

/// Clicks with a tool where a point of the patient is on the screen.
struct Click {
    name: &'static str,
    tool: Tool,
    at: Vec3,
    check: fn(&Scene) -> Result<(), String>,
}

impl Step for Click {
    fn name(&self) -> String {
        self.name.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let gfx = app.features.volume3d.gfx.clone().ok_or("no shaders")?;
        let scene = scene(app, TAB)?;
        if scene.tool != self.tool {
            scene.measure_with(self.tool);
        }
        let view = scene.view();
        let pixel = view.camera.pixel_of(view.size, self.at);
        let pixel = pixel.map_err(|e| e.to_string())?;
        scene.press(Some(pixel.ok_or("it is behind the eye")?));
        scene.pick(&gfx);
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
        let scene = scene(app, TAB)?;
        stage.note = scene.marked_text();
        (self.check)(scene)
    }
}

/// The planes of the same series have the same measurements.
struct InMpr;

impl Step for InMpr {
    fn name(&self) -> String {
        "in-mpr".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        use crate::feature::{Command, Request};
        let (_, series) = scene(app, TAB)?.ids.ok_or("the study is not known")?;
        stage.tab = Some(FeatureTab(Kind::Mpr, 1));
        app.request(Request::To(Kind::Mpr, Command::OpenSeries(series)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let there = app.feature_window(FeatureTab(Kind::Mpr, 1)) == Some(false);
        if !there || !stage.settled(app) {
            return Ok(false);
        }
        let window = app.features.mpr.window_mut(1);
        let planes = window.and_then(|w| w.scene_mut()).ok_or("no planes")?;
        // To the length, in a plane that goes through all of it.
        if planes.measures.chosen.is_none() {
            let first = planes.measured().into_iter().next();
            planes.show_measure(&first.ok_or("MPR has no measurements")?);
            return Ok(false);
        }
        Ok(true)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let window = app.features.mpr.window(1).and_then(|w| w.scene());
        match window.map(|s| s.measured().len()) {
            Some(3) => Ok(()),
            n => Err(format!("{n:?} measurements in place of 3")),
        }
    }
}
