//! Measuring in the 3D window, and the volumes of ROIs there. Data: `examples/make_test_data/space.rs`. How far the two balls
//! are apart follows from the numbers there alone.

use super::base::OpenStudy;
use super::fly::Size;
use super::handout::HandOn;
use super::volume3d::{Do, FULL_LIMIT, Pick, Save, Steps, Work, open, scene};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{FeatureTab, Kind};
use crate::made::To;
use crate::mpr::measure::value;
use crate::toolbar::floating;
use crate::volume3d::{Chosen, Mode, Panel, Scene, Tool};
use eframe::egui::{self, Event, Modifiers, PointerButton};
use std::time::Duration;
use viewer_library::SpaceMeasure;
use viewer_render::ViewFrom;
use viewer_types::{Vec3, Window as Levels};

const TAB: u32 = 1;
const BALL_A: Vec3 = [-35.0, -20.0, 36.0];
const BALL_B: Vec3 = [32.0, 25.0, 96.0];
const RADIUS: f64 = 11.0;

fn look(name: &str, work: Work) -> Box<dyn Step> {
    let name = name.to_owned();
    Box::new(Do {
        name,
        tab: TAB,
        work,
    })
}

type Check = fn(&Scene) -> Result<(), String>;

fn click(name: &'static str, tool: Tool, at: Vec3, check: Check) -> Box<dyn Step> {
    Box::new(Click {
        name,
        tool,
        at,
        check,
    })
}

fn size(wide: f32) -> Box<dyn Step> {
    Box::new(Size(wide))
}

pub fn steps() -> Steps {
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
        Box::new(Shapes),
        size(1600.0),
        size(2752.0),
        size(1000.0),
        Box::new(HandOn(Kind::Mpr, To::Paper)),
        size(1600.0),
    ]
}

/// Outlines around both balls, as volumes in the 3D window.
pub fn bodies() -> Steps {
    vec![
        size(1000.0),
        Box::new(Pick("EX-4600")),
        open("bones", TAB, "Bones"),
        look("bone-is-seen", |s| bone(s, 400.0, 20.0)),
        click("first-end", Tool::Length, BALL_A, |_| Ok(())),
        click("length", Tool::Length, BALL_B, |s| last(s).map(|_| ())),
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "images".into(),
        }),
        outlines(
            "first-outlines",
            "Ball in front",
            [0.95, 0.75, 0.2],
            BALL_A,
            18,
        ),
        outlines(
            "second-outlines",
            "Ball behind",
            [0.25, 0.7, 0.95],
            BALL_B,
            0,
        ),
        Box::new(Body("first-body", "Ball in front", 866.0)),
        Box::new(Body("second-body", "Ball behind", 870.0)),
        look("body-in-the-bone", |s| {
            s.bodies.seen.iter_mut().for_each(|b| b.opacity = 0.5);
            bone(s, 500.0, 1300.0);
        }),
        look("bodies-alone", |s| {
            s.bodies.seen.iter_mut().for_each(|b| b.opacity = 1.0);
            s.bodies.alone = true;
            s.turn([40.0, 20.0]);
        }),
        size(1600.0),
        size(2752.0),
        size(1000.0),
        look("bodies-in-mip", |s| s.mode = Mode::Mip),
        look("bodies-in-glass", |s| {
            s.bodies.alone = false;
            // The tissue around them is just seen.
            bone(s, 390.0, 740.0);
        }),
        Box::new(HandOn(Kind::Volume3d, To::Paper)),
        size(1600.0),
    ]
}

/// A slab, two surfaces, light, another background and the cube.
pub fn appearance() -> Steps {
    vec![
        size(1000.0),
        Box::new(Pick("EX-4600")),
        open("bones", TAB, "Bones"),
        look("two-surfaces", |s| {
            s.panel = Some(Panel::Appearance);
            s.mode = Mode::Volume;
            s.bodies.alone = true;
            s.appearance.cube = true;
            let [bone, skin] = &mut s.appearance.surfaces;
            (bone.on, skin.on) = (true, true);
            s.turn([70.0, 40.0]);
        }),
        look("on-white", |s| s.appearance.background = [1.0; 3]),
        size(1600.0),
        size(2752.0),
        size(1000.0),
        look("slab-behind", |s| {
            s.appearance.surfaces.iter_mut().for_each(|l| l.on = false);
            s.appearance.background = [0.12, 0.2, 0.35];
            bone(s, 400.0, 20.0);
            s.look_from(ViewFrom::Anterior);
            // The ball that is behind is there, and the one in front is not.
            s.set_slab(true);
            s.appearance.slab.depth = BALL_B[1];
            s.appearance.slab.thickness = 30.0;
        }),
        look("glossy", |s| {
            s.set_slab(false);
            s.curve.light = crate::volume3d::Light::PRESETS[2].1;
            s.turn([40.0, 20.0]);
        }),
        look("slab-of-a-projection", |s| {
            s.mode = Mode::Mip;
            s.set_slab(true);
        }),
        // The panels with the presets and the curve, and the names of the tools.
        size(1600.0),
        look("presets", |s| {
            s.set_slab(false);
            s.mode = Mode::Volume;
            s.look_from(ViewFrom::Anterior);
            s.panel = Some(Panel::Presets);
        }),
        Box::new(Tiles),
        look("curve", |s| {
            s.panel = Some(Panel::Editor);
            s.chosen = Some(Chosen::Opacity(1));
        }),
        size(2752.0),
        size(1000.0),
        look("presets-narrow", |s| s.panel = Some(Panel::Presets)),
        size(2752.0),
        look("tools-only", |s| s.panel = None),
        size(1600.0),
        size(1000.0),
        Box::new(More(0)),
        Box::new(Close),
        look("skin-on-paper", |s| {
            s.set_slab(false);
            s.mode = Mode::Volume;
            s.appearance.surfaces.iter_mut().for_each(|l| l.on = true);
        }),
        Box::new(HandOn(Kind::Volume3d, To::Paper)),
        size(1600.0),
    ]
}

/// Closes the menu of [`More`].
struct Close;

impl Step for Close {
    fn name(&self) -> String {
        "menu-closed".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        if egui::Popup::is_any_open(ctx) {
            egui::Popup::close_all(ctx);
            return Ok(false);
        }
        Ok(stage.settled(app))
    }
}

/// The menu of the dock, opened with the mouse.
struct More(u32);

impl Step for More {
    fn name(&self) -> String {
        "more-tools".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let id = floating::id(crate::volume3d::DOCK, TAB).with("dock");
        let dock = ctx.memory(|m| m.area_rect(id)).ok_or("there is no dock")?;
        let at = dock.right_center() - egui::vec2(30.0, 0.0);
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let events = match self.0 {
            0 => vec![Event::PointerMoved(at)],
            1 => vec![button(true)],
            2 => vec![button(false)],
            _ => Vec::new(),
        };
        self.0 += 1;
        super::send_events(ctx, events);
        let open = egui::Popup::is_any_open(ctx);
        if self.0 > 12 && !open {
            return Err("the menu did not open".into());
        }
        Ok(self.0 > 12 && stage.settled(app))
    }
}

/// The small pictures of the presets are there, and the volume is beside them.
struct Tiles;

impl Step for Tiles {
    fn name(&self) -> String {
        "presets-with-pictures".into()
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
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
        let small = &scene(app, TAB)?.small;
        let all = !small.is_busy() && !small.shown().is_empty();
        Ok(all && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let s = scene(app, TAB)?;
        let shown = s.small.shown();
        let there = shown.iter().flatten().count();
        stage.note = Some(format!("{there} of {} pictures", shown.len()));
        if there < 30 || there != shown.len() {
            return Err("pictures of presets are missing".into());
        }
        (s.place[0] >= 300)
            .then_some(())
            .ok_or("the panel lies over the volume".into())
    }
}

/// Circles around a ball on each image that has a part of it, but for `without`.
fn outlines(
    step: &'static str,
    name: &'static str,
    color: [f32; 3],
    ball: Vec3,
    without: u32,
) -> Box<dyn Step> {
    // The first image is at 2 mm, and the others follow every 2 mm.
    let image = |z: f64| (z / 2.0) as u32 - 1;
    let all = image(ball[2] - 10.0)..=image(ball[2] + 10.0);
    Box::new(Outlines {
        step,
        name,
        color,
        ball,
        left: all.filter(|i| *i != without).rev().collect(),
        now: None,
    })
}

struct Outlines {
    step: &'static str,
    name: &'static str,
    color: [f32; 3],
    ball: Vec3,
    left: Vec<u32>,
    now: Option<u32>,
}

impl Step for Outlines {
    fn name(&self) -> String {
        self.step.into()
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
        use viewer_engine::Command;
        use viewer_roi::{Point, Roi, Shape};
        if !stage.settled(app) {
            return Ok(false);
        }
        let view = stage.view_mut(app)?;
        if let Some(image) = self.now.take() {
            const CORNER: f64 = -127.0 / 2.0 * 1.5;
            let [x, y, z] = self.ball;
            let off = f64::from(image + 1) * 2.0 - z;
            let radius = (RADIUS * RADIUS - off * off).sqrt() / 1.5;
            let mut roi = Roi::new(Shape::Oval {
                center: Point::new((x - CORNER) / 1.5, (y - CORNER) / 1.5),
                rx: radius,
                ry: radius,
            });
            roi.name = self.name.into();
            roi.color = self.color;
            view.rois_mut().put(0, [roi])?;
        }
        let Some(next) = self.left.pop() else {
            return Ok(true);
        };
        view.apply(Command::GoTo(next as usize));
        self.now = Some(next);
        Ok(false)
    }
}

/// As "Show in 3D" in the window with the volume does.
struct Body(&'static str, &'static str, f64);

impl Step for Body {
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
        use crate::feature::{Command, Request};
        let (_, series) = scene(app, TAB)?.ids.ok_or("the study is not known")?;
        // The study is behind it now, where nothing of it is drawn any more.
        stage.view = None;
        stage.tab = Some(FeatureTab(Kind::Volume3d, TAB));
        let show = Command::ShowBody(series, self.1.into());
        app.request(Request::To(Kind::Volume3d, show));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let bodies = &scene(app, TAB)?.bodies;
        if let Some(why) = &bodies.error {
            return Err(why.clone());
        }
        let there = bodies.seen.iter().any(|b| b.name == self.1);
        Ok(there && stage.settled(app))
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let scene = scene(app, TAB)?;
        let body = scene.bodies.list().iter().find(|b| b.name == self.1);
        let volume = body.ok_or("no body")?.volume.clone();
        let volume = volume.map_err(|e| format!("{e:?}"))?;
        // Of circles with r2 = 121 - z2, one every 2 mm from -10 to 10. Their sum is 891, and of
        // both ends only the half of 21 counts. The one that is missing is taken from its
        // neighbours, which are smaller by 4.
        let mm3 = std::f64::consts::PI * self.2 * 2.0;
        match (volume.mm3 - mm3).abs() < 5.0 {
            true => Ok(()),
            false => Err(format!("{} mm3 in place of {mm3}", volume.mm3)),
        }
    }
}

/// One of each kind in a plane, made with their tools.
struct Shapes;

impl Step for Shapes {
    fn name(&self) -> String {
        "shapes-in-mpr".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        use viewer_library::SpaceShape as S;
        use viewer_mpr::View;
        let window = app.features.mpr.window_mut(1);
        let s = window.and_then(|w| w.scene_mut()).ok_or("no planes")?;
        s.reset();
        s.apply(viewer_mpr::Command::MoveCrosshair { to: BALL_B });
        let z = BALL_B[2];
        let corners = |[x, y]: [f64; 2], [w, h]: [f64; 2]| {
            vec![[x, y, z], [x + w, y, z], [x + w, y + h, z], [x, y + h, z]]
        };
        let made: [(S, Vec<Vec3>, &str); 6] = [
            (S::Oval, corners([21.0, 14.0], [22.0, 22.0]), ""),
            (S::Rectangle, corners([-60.0, 0.0], [30.0, 20.0]), "Soft"),
            (
                S::ClosedPolygon,
                vec![[-20.0, -45.0, z], [10.0, -40.0, z], [-5.0, -20.0, z]],
                "",
            ),
            (
                S::OpenPolygon,
                vec![[-20.0, 30.0, z], [-5.0, 45.0, z], [15.0, 40.0, z]],
                "",
            ),
            (S::Arrow, vec![[43.0, 14.0, z], [60.0, -10.0, z]], "Dense"),
            (S::Text, vec![[30.0, -30.0, z]], "Written here"),
        ];
        for (shape, points, name) in made {
            s.keep_shape(View::Axial, points, Some(shape));
            let last = s.measured().last().cloned().ok_or("it was not kept")?;
            s.measures.naming = Some((last, name.into()));
            s.end_naming();
        }
        // The one that is printed.
        s.active = View::Axial;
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

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let window = app.features.mpr.window(1).and_then(|w| w.scene());
        let s = window.ok_or("no planes")?;
        let all = s.measured();
        let oval = all
            .iter()
            .find(|m| m.shape == Some(viewer_library::SpaceShape::Oval));
        let (title, about) = s.about(oval.ok_or("no oval")?);
        // A circle of 11 mm around a ball of the same radius.
        match title.contains("Area 3.801 cm") && about.contains("Mean 8") {
            true => Ok(()),
            false => Err(format!("{title} {about}")),
        }
    }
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
    check: Check,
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
