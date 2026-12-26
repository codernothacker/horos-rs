//! Steps for the 3D window. Data: `examples/make_test_data/volume3d.rs`.

use super::base::{Dock, TearOff};
use super::{Picture, PixelCheck, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureTab, Kind, Request};
use crate::movie::Format;
use crate::timing::Action;
use crate::volume3d::{
    Action as Action3d, Cut as CutKind, Goal, Mode, Outline, Route, Scene, Side, Stage as Content,
    Tool, Window,
};
use eframe::egui::{self, ViewportId};
use std::time::Duration;
use viewer_library::SeriesId;
use viewer_render::ViewFrom;
use viewer_types::Window as Levels;

/// Difference between a captured pixel and the reference, of 255.
const PIXEL_TOLERANCE: u8 = 2;
/// Compared pixels in a thousand that may differ by more. A sample at the edge of an object
/// can fall on either side, because the adapter computes with fewer digits, and the opacity
/// curve makes a large difference of a small one.
const EDGES: usize = 5;
/// The reference takes every so many pixels in both directions.
const STEP: u32 = 5;

/// For full pictures on a software adapter. There are drafts long before.
pub const FULL_LIMIT: Duration = Duration::from_secs(300);

pub type Steps = Vec<Box<dyn Step>>;
pub type Work = fn(&mut Scene);

const SIDES: [(ViewFrom, &str, [&str; 4]); 3] = [
    (ViewFrom::Anterior, "front", ["R", "L", "H", "F"]),
    (ViewFrom::Left, "left", ["A", "P", "H", "F"]),
    (ViewFrom::Feet, "feet", ["R", "L", "A", "P"]),
];

pub fn steps() -> Steps {
    let look = |name: &str, tab, work| -> Box<dyn Step> {
        let name = name.to_owned();
        Box::new(Do { name, tab, work })
    };
    let equal = |name, tab| -> Box<dyn Step> {
        Box::new(Pixels {
            name,
            tab,
            right: false,
        })
    };
    let mut steps: Steps = vec![Box::new(Pick("EX-4000")), open("straight", 1, "Straight")];
    for mode in Mode::ALL {
        for (from, side, letters) in SIDES {
            steps.push(Box::new(Seen {
                mode,
                from,
                side,
                letters,
            }));
        }
        let name = match mode {
            Mode::Mip => "pixels-mip",
            Mode::MinIp => "pixels-minip",
            Mode::Mean => "pixels-mean",
            Mode::Volume => "pixels-volume",
        };
        steps.push(equal(name, 1));
    }
    let more: Steps = vec![
        look("volume-oblique", 1, |s| {
            s.crop = Default::default();
            s.look_from(ViewFrom::Anterior);
            s.turn([140.0, 70.0]);
        }),
        equal("pixels-volume-oblique", 1),
        Box::new(Drag {
            name: "volume-drag",
            left: 40,
            drafts: 0,
        }),
        equal("pixels-after-drag", 1),
        look("volume-perspective", 1, |s| {
            s.set_perspective(true);
            s.zoom_at(1.3, [200.0, 200.0]);
        }),
        equal("pixels-perspective", 1),
        look("volume-cropped", 1, |s| {
            s.set_perspective(false);
            s.fit();
            s.crop.on = true;
            let side = |axis, high| Side { axis, high };
            s.set_side(side(1, false), 0.45);
            s.set_side(side(2, true), 0.8);
        }),
        equal("pixels-cropped", 1),
        look("opacity-edited", 1, |s| {
            // The new point is not at the value of the body: a sharp dip between two of the 1024
            // entries on the graphics device is not as deep there as in the reference.
            s.curve.set_window(Levels {
                center: 440.0,
                width: 1200.0,
            });
            let new = s.curve.add_opacity(0.2).unwrap_or(0);
            s.curve.move_opacity(new, 0.2, 0.02);
            s.curve.use_table(1);
        }),
        equal("pixels-opacity-edited", 1),
        look("mip-inverted-hot", 1, |s| {
            s.crop.on = false;
            s.mode = Mode::Mip;
            s.look.invert = true;
            s.look.clut = 1;
        }),
        equal("pixels-mip-inverted-hot", 1),
        Box::new(Drag {
            name: "mip-drag",
            left: 40,
            drafts: 0,
        }),
        equal("pixels-after-mip-drag", 1),
        look("scissor-outline", 1, |s| {
            s.look.invert = false;
            s.look.clut = 0;
            s.mode = Mode::Volume;
            s.curve.set_window(Levels {
                center: 500.0,
                width: 500.0,
            });
            s.look_from(ViewFrom::Anterior);
            s.turn([60.0, 30.0]);
            s.tool = Tool::Scissor;
        }),
        Box::new(Cut(1)),
        equal("pixels-cut", 1),
        look("cut-undone", 1, |s| s.cut(Action3d::Undo)),
        equal("pixels-cut-undone", 1),
        Box::new(Bone(1)),
        equal("pixels-without-bone", 1),
        look("everything-again", 1, |s| s.cut(Action3d::ShowAll)),
        Box::new(Surface(1)),
        Box::new(Save(1)),
        Box::new(Turn(1)),
        open("tilted-gantry", 2, "Tilted"),
        equal("pixels-tilted", 2),
        look("tilted-volume", 2, |s| {
            s.mode = Mode::Volume;
            s.look_from(ViewFrom::Left);
        }),
        equal("pixels-tilted-volume", 2),
        Box::new(Refused(3)),
        Box::new(Pick("EX-4001")),
        Box::new(Parts(4)),
        look("mr-surface", 4, |s| {
            s.mode = Mode::Volume;
            s.turn([100.0, 60.0]);
        }),
        equal("pixels-mr-surface", 4),
    ];
    steps.extend(more);
    for round in 1..=3 {
        steps.push(Box::new(TearOff(round)));
        steps.push(Box::new(Dock(round)));
    }
    steps
}

fn window(app: &mut App, tab: u32) -> Result<&mut Window, String> {
    let window = app.features.volume3d.window_mut(tab);
    window.ok_or_else(|| "the 3D window is not there".into())
}

pub fn scene(app: &mut App, tab: u32) -> Result<&mut Scene, String> {
    let scene = window(app, tab)?.scene_mut();
    scene.ok_or_else(|| "the 3D window shows no volume".into())
}

/// When the drafts and the full picture came.
pub fn steps_of(scene: &Scene) -> String {
    let steps = scene.picture.steps.iter().map(|(pixels, ms)| match pixels {
        1 => format!("full after {ms} ms"),
        n => format!("1/{n} after {ms} ms"),
    });
    steps.collect::<Vec<_>>().join(", ")
}

pub fn no_draft(scene: &Scene) -> Result<(), String> {
    match scene.picture.shown() {
        Some(shown) if shown.is_full() => Ok(()),
        Some(_) => Err("a draft stayed on the screen".into()),
        None => Err("there is no picture".into()),
    }
}

/// The studies of a patient, and the first one selected.
pub struct Pick(pub &'static str);

impl Step for Pick {
    fn name(&self) -> String {
        format!("study-{}", self.0.to_lowercase())
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = None;
        app.show_studies();
        app.browser.search(self.0);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        if !app.browser.settled() || app.browser.total() != Some(1) {
            return Ok(false);
        }
        let study = app.browser.row(0).ok_or("the study is not there")?.id;
        app.browser.select(0, study);
        let preview = app.browser.preview().and_then(|p| p.first());
        Ok(preview.is_some_and(|s| s.study == study) && app.pictures_ready())
    }
}

pub fn series(app: &App, description: &str) -> Result<SeriesId, String> {
    let mut all = app.browser.preview().into_iter().flatten();
    let found = all.find(|s| s.description == description);
    found.map(|s| s.id).ok_or("no such series".into())
}

pub struct Open {
    name: &'static str,
    tab: u32,
    series: &'static str,
}

pub fn open(name: &'static str, tab: u32, series: &'static str) -> Box<dyn Step> {
    Box::new(Open { name, tab, series })
}

impl Step for Open {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    /// The first window waits for the shaders, which some drivers compile for seconds.
    fn slow_by_nature(&self) -> bool {
        self.tab == 1
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let command = Command::OpenSeries(series(app, self.series)?);
        stage.tab = Some(FeatureTab(Kind::Volume3d, self.tab));
        app.request(Request::To(Kind::Volume3d, command));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let tab = FeatureTab(Kind::Volume3d, self.tab);
        Ok(app.feature_window(tab) == Some(false) && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let scene = scene(app, self.tab)?;
        let (steps, notices) = (steps_of(scene), scene.notices().len());
        stage.note = Some(format!("{steps}, {notices} notices"));
        no_draft(scene)
    }
}

/// One kind of picture from one side, with the letters it must have.
struct Seen {
    mode: Mode,
    from: ViewFrom,
    side: &'static str,
    letters: [&'static str; 4],
}

impl Step for Seen {
    fn name(&self) -> String {
        format!("{}-{}", self.mode.name().to_lowercase(), self.side)
    }

    /// The full picture begins only when nothing has moved for a while.
    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let scene = scene(app, 1)?;
        scene.mode = self.mode;
        scene.look_from(self.from);
        // Air around the body would be the smallest value everywhere.
        scene.crop.on = self.mode == Mode::MinIp;
        for axis in 0..3 {
            for (high, to) in [(false, 0.36), (true, 0.64)] {
                scene.set_side(Side { axis, high }, to);
            }
        }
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
        let scene = scene(app, 1)?;
        let l = scene.letters();
        if [&*l.left, &*l.right, &*l.top, &*l.bottom] != self.letters {
            return Err(format!("wrong letters: {l:?}"));
        }
        stage.note = Some(steps_of(scene));
        no_draft(scene)
    }
}

/// A change that a user makes with the tools.
pub struct Do {
    pub name: String,
    pub tab: u32,
    pub work: Work,
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.work)(scene(app, self.tab)?);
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
        let scene = scene(app, self.tab)?;
        stage.note = Some(steps_of(scene));
        no_draft(scene)
    }
}

/// Draws with the scissor and hides what lies under the line.
struct Cut(u32);

impl Step for Cut {
    fn name(&self) -> String {
        "cut".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let scene = scene(app, self.0)?;
        let (seen, [w, h]) = (scene.view(), scene.size().map(f64::from));
        let line = [[0.52, 0.2], [0.8, 0.25], [0.75, 0.6], [0.6, 0.45]];
        let points = line.map(|p| [p[0] * w, p[1] * h]).to_vec();
        scene.outline = Some(Outline { seen, points });
        scene.cut_outline(CutKind::RemoveInside);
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
        hidden(scene(app, self.0)?, stage)
    }
}

/// Makes the surface of what is shown.
struct Surface(u32);

impl Step for Surface {
    fn name(&self) -> String {
        "surface".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        scene(app, self.0)?.make_surface();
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
        let made = scene(app, self.0)?.surface.made.as_ref();
        let made = made.ok_or("there is no surface")?;
        stage.note = Some(format!("{} triangles", made.stats.triangles));
        let closed = made.stats.closed && made.stats.triangles > 0;
        closed.then_some(()).ok_or("the surface is open".into())
    }
}

/// Adds the picture to the study.
pub struct Save(pub u32);

impl Step for Save {
    fn name(&self) -> String {
        "picture-in-the-study".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let tab = self.0;
        app.with_features(|f, cx| {
            let gfx = f
                .volume3d
                .gfx
                .clone()
                .ok_or("there is no graphics device")?;
            let scene = f.volume3d.window_mut(tab).and_then(Window::scene_mut);
            let scene = scene.ok_or("the 3D window shows no volume")?;
            let ids = scene.ids.ok_or("the study is not known")?;
            let drawing = scene.drawing(&gfx, 1.0, None);
            let drawing = drawing.ok_or("the picture is not finished")?;
            scene.save_in_study(drawing, &gfx, &cx.services, ids)
        })
        .ok_or("there is no library")?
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
        series(app, "3D pictures").map(|_| ())
    }
}

/// Something is hidden, and the picture says so.
fn hidden(scene: &Scene, stage: &mut Stage) -> Result<(), String> {
    no_draft(scene)?;
    stage.note = Some(format!("{:.1} ml hidden", scene.cuts.state.ml));
    if scene.cuts.state.voxels == 0 {
        return Err("nothing is hidden".into());
    }
    let said = scene.marks().iter().any(|m| m.contains("hidden"));
    said.then_some(())
        .ok_or("it does not say that parts are hidden".into())
}

/// Clicks on the cube, which is as dense as bone.
struct Bone(u32);

impl Step for Bone {
    fn name(&self) -> String {
        "bone-removed".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let gfx = app.features.volume3d.gfx.clone().ok_or("no shaders")?;
        let scene = scene(app, self.0)?;
        scene.tool = Tool::Connected;
        scene.cutting.low = 600.0;
        // The middle of the cube in `examples/make_test_data/volume3d.rs`.
        let view = scene.view();
        let pixel = view.camera.pixel_of(view.size, [-20.0, 6.0, 45.0]);
        let pixel = pixel.map_err(|e| e.to_string())?;
        let pixel = pixel.ok_or("the cube is behind the eye")?;
        scene.press(Some(pixel));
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
        hidden(scene(app, self.0)?, stage)
    }
}

/// Turns the volume in every frame, as a drag does. Drafts may be shown until it stops.
pub struct Drag {
    pub name: &'static str,
    pub left: u32,
    pub drafts: u32,
}

impl Step for Drag {
    fn name(&self) -> String {
        self.name.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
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
        let s = scene(app, 1)?;
        let shown = s.picture.shown().ok_or("the picture went away")?;
        self.drafts += u32::from(!shown.is_full());
        stage.note = Some(format!("{} frames showed drafts", self.drafts));
        s.turn([6.0, 1.5]);
        Ok(false)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        no_draft(scene(app, 1)?)
    }
}

/// Compares the picture with the reference on the CPU, without text.
pub struct Pixels {
    pub name: &'static str,
    pub tab: u32,
    /// Of the right eye, beside the other one.
    pub right: bool,
}

impl Step for Pixels {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        scene(app, self.tab)?.bare = true;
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

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        pictures: &[Picture],
    ) -> Result<(), String> {
        let root = pictures.iter().find(|p| p.0 == ViewportId::ROOT);
        let picture = &root.ok_or("no picture of the main window")?.1;
        let scene = scene(app, self.tab)?;
        scene.bare = false;
        let wanted = if self.right {
            scene.swap_eyes();
            let wanted = scene.reference(STEP);
            scene.swap_eyes();
            let mut wanted = wanted?;
            wanted.place[0] = scene.right.left;
            wanted
        } else {
            scene.reference(STEP)?
        };
        let [left, top, width, height] = wanted.place;
        let (mut within, mut edges, mut coloured) = (0, 0, 0);
        for point in &wanted.points {
            let [x, y] = [left + point.pixel[0], top + point.pixel[1]].map(|v| v as usize);
            let shown = picture.pixels()[y * picture.width() + x];
            let differences = shown.to_array().into_iter().zip(point.color);
            let differences = differences.map(|(s, w)| s.abs_diff((w * 255.0).round() as u8));
            let d = differences.max().unwrap_or(0);
            coloured += usize::from(shown.r() > 40);
            if d > PIXEL_TOLERANCE {
                edges += 1;
            } else {
                within = within.max(d);
            }
        }
        let compared = wanted.points.len();
        stage.note = Some(format!("{edges} of {compared} differ"));
        stage.pixels.push(PixelCheck {
            tile: 1,
            image: 1,
            size: [width, height],
            compared: compared - edges,
            largest_difference: within,
        });
        if coloured * 100 < compared {
            return Err("the picture is black".into());
        }
        if edges > compared * EDGES / 1000 {
            return Err(format!(
                "the screen differs from the reference at {edges} of {compared} pixels"
            ));
        }
        Ok(())
    }
}

/// A series that is no volume.
struct Refused(u32);

impl Step for Refused {
    fn name(&self) -> String {
        "one-slice-refused".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        // Its error is what is wanted, so the flow must not stop at it.
        stage.tab = None;
        let single = series(app, "One slice")?;
        app.request(Request::To(Kind::Volume3d, Command::OpenSeries(single)));
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        let window = app.features.volume3d.window(self.0);
        match window.map(|w| &w.stage) {
            Some(Content::Failed(..)) => Ok(true),
            Some(Content::Ready(_)) => Err("one slice was taken for a volume".into()),
            _ => Ok(false),
        }
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        app.request(Request::Close(FeatureTab(Kind::Volume3d, self.0)));
        Ok(())
    }
}

/// Once around as a film, and as images where Windows has no encoder.
struct Turn(u32);

impl Step for Turn {
    fn name(&self) -> String {
        "turning-film".into()
    }

    /// As every step here with new pictures of the volume, and these are twelve.
    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let dir = std::path::absolute(&stage.dir).map_err(|e| e.kind().to_string())?;
        let tab = self.0;
        let done = app.with_features(|f, cx| {
            let gfx = f.volume3d.gfx.clone().ok_or("no graphics")?;
            let window = f.volume3d.window_mut(tab).ok_or("no window")?;
            let scene = window.scene_mut().ok_or("no volume")?;
            // A full picture of the other mode takes ten seconds without a graphics card.
            scene.mode = Mode::Mip;
            (scene.turning.count, scene.turning.seconds) = (12, 2.0);
            let (to, format) = match crate::movie::encoder() {
                Ok(()) => (dir.join("turning.mp4"), Format::Mp4),
                Err(_) => (dir, Format::Png),
            };
            scene.film(
                (Goal::File(to, format), Route::Turn),
                1.0,
                None,
                &gfx,
                &cx.services,
            )
        });
        done.ok_or("the library is not open")?
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(!scene(app, self.0)?.turning.is_busy() && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let said = scene(app, self.0)?.turning.said.clone();
        said.ok_or("nothing was said")??;
        if let Err(e) = crate::movie::encoder() {
            stage.note = Some(format!("MP4 NOT TESTED: {e}"));
            return Ok(());
        }
        let film = viewer_video::encode::written(&stage.dir.join("turning.mp4"));
        let film = film.map_err(|e| e.to_string())?;
        stage.note = Some(format!("{film:?}"));
        match film.pictures {
            12 if film.is_even(6.0) => Ok(()),
            _ => Err("the times or the number of the images are wrong".into()),
        }
    }
}

/// Two b-values are two volumes, and the user picks the second.
struct Parts(u32);

impl Step for Parts {
    fn name(&self) -> String {
        "one-of-two-volumes".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let series = series(app, "Diffusion")?;
        stage.tab = Some(FeatureTab(Kind::Volume3d, self.0));
        app.request(Request::To(Kind::Volume3d, Command::OpenSeries(series)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let asked = matches!(
            app.features.volume3d.window(self.0).map(|w| &w.stage),
            Some(Content::Parts(_))
        );
        if asked {
            let tab = self.0;
            app.with_features(|f, cx| f.volume3d.pick(tab, 1, cx));
            return Ok(false);
        }
        let ready = window(app, self.0).is_ok_and(|w| w.scene().is_some());
        Ok(ready && stage.settled(app))
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let notices = scene(app, self.0)?.notices();
        let said = notices.iter().any(|n| n.contains("800"));
        said.then_some(())
            .ok_or("it does not say that this is a part".into())
    }
}
