//! Steps for MPR and fusion. Data: `examples/make_test_data/mpr.rs`.

use super::base::{Dock, TearOff};
use super::{Picture, PixelCheck, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureTab, Kind, Request};
use crate::mpr::{Adding, PhaseState, Scene, Show, Stage as Content, Window, measure};
use crate::timing::Action;
use eframe::egui::{self, ViewportId};
use viewer_library::SeriesId;
use viewer_mpr::{Command as Move, SlabMode, View};

/// Difference between a captured pixel and the reference, of 255.
pub const PIXEL_TOLERANCE: u8 = 1;
/// Pixels in a million that may differ by more. At the edge of an object the nearest sample
/// can fall on either side, because the adapter computes with fewer digits.
const EDGES: usize = 200;
const MOVES: u32 = 30;

type Steps = Vec<Box<dyn Step>>;
type Work = fn(&mut Scene) -> Result<(), String>;

pub fn steps() -> Steps {
    let look = |name, tab, work| -> Box<dyn Step> { Box::new(Do { name, tab, work }) };
    let equal = pixels;
    let mut steps: Steps = vec![
        Box::new(Pick("EX-3000")),
        open("straight", 1, "Straight", None),
        equal("pixels-straight", 1),
        look("oblique", 1, |s| {
            turn(s, View::Axial, 0.5, None);
            turn(s, View::Coronal, -0.35, None);
            let to = [5.0, 0.0, 60.0];
            s.apply(Move::MoveCrosshair { to });
            Ok(())
        }),
        equal("pixels-oblique", 1),
        look("measured-on-an-oblique-plane", 1, |s| {
            let plane = s.planes.output(View::Sagittal).plane;
            let [c, r] = s.planes.output(View::Sagittal).crosshair;
            let at = |x: f64, y: f64| plane.pixel_to_patient(c + x, r + y);
            s.keep_measure(View::Sagittal, vec![at(-90.0, -70.0), at(60.0, -110.0)]);
            let angle = vec![at(80.0, 60.0), at(150.0, 90.0), at(120.0, 20.0)];
            s.keep_measure(View::Sagittal, angle);
            s.keep_measure(View::Sagittal, vec![at(-60.0, 70.0)]);
            measured(s, View::Sagittal, 3)
        }),
        look("measures-on-the-next-plane", 1, |s| {
            s.apply(Move::Scroll {
                view: View::Sagittal,
                steps: 1.0,
            });
            measured(s, View::Sagittal, 0)?;
            for _ in 0..4 {
                s.undo();
            }
            match s.measured().len() {
                0 => Ok(()),
                n => Err(format!("{n} measurements after undo")),
            }?;
            for _ in 0..4 {
                s.redo();
            }
            Ok(())
        }),
        look("measured-in-a-slab", 1, |s| {
            s.remove_measures(|_| true);
            s.set_slab(20.0, SlabMode::Max);
            let plane = s.planes.output(View::Sagittal).plane;
            let [c, r] = s.planes.output(View::Sagittal).crosshair;
            let at = |x: f64, y: f64| plane.pixel_to_patient(c + x, r + y);
            s.keep_measure(View::Sagittal, vec![at(-90.0, -70.0), at(60.0, -110.0)]);
            s.measures.set_tool(Some(measure::Kind::Length));
            measured(s, View::Sagittal, 1)
        }),
        Box::new(AddPlanes { asked: false }),
        look("measures-removed", 1, |s| {
            s.saving.said = None;
            s.measures.set_tool(None);
            s.remove_measures(|_| true);
            s.set_slab(0.0, SlabMode::Mean);
            Ok(())
        }),
        Box::new(Moves {
            name: "thin-crosshair-moves",
            slab: None,
            left: MOVES,
        }),
        Box::new(Moves {
            name: "slab-crosshair-moves",
            slab: Some(20.0),
            left: 10,
        }),
        equal("pixels-mip-slab", 1),
        Box::new(Drag { left: 40 }),
        equal("pixels-after-drag", 1),
        look("mean-slab-one-view", 1, |s| {
            s.active = View::Coronal;
            s.slab_one = true;
            s.set_slab(9.0, SlabMode::Mean);
            s.base.look.invert = true;
            Ok(())
        }),
        equal("pixels-mean-inverted", 1),
        look("one-plane-turned", 1, |s| {
            s.base.look.invert = false;
            s.apply(Move::Reset);
            turn(s, View::Axial, 0.4, Some(View::Sagittal));
            Ok(())
        }),
        look("enlarged", 1, |s| {
            s.enlarged = Some(View::Coronal);
            Ok(())
        }),
        equal("pixels-enlarged", 1),
        open("tilted-gantry", 2, "Tilted", None),
        equal("pixels-tilted", 2),
        open("slices-missing", 3, "Two slices missing", None),
        Box::new(Refused(4)),
        Box::new(Pick("EX-3001")),
        open("pet-over-ct", 5, "CT", Some("PET")),
        look("fused-at-the-hot-spot", 5, |s| {
            let to = [30.0, -10.0, 60.0];
            s.apply(Move::MoveCrosshair { to });
            turn(s, View::Axial, 0.3, None);
            suv(s, to)
        }),
        equal("pixels-fused", 5),
        look("top-only", 5, |s| {
            s.show = Show::Over;
            Ok(())
        }),
        equal("pixels-top-only", 5),
        look("both-again", 5, |s| {
            s.show = Show::Both;
            Ok(())
        }),
    ];
    for round in 1..=3 {
        steps.push(Box::new(TearOff(round)));
        steps.push(Box::new(Dock(round)));
    }
    let more: Steps = vec![
        open("pet-without-suv", 6, "PET no weight", None),
        open("other-frame-of-reference", 7, "CT", Some("PET moved")),
        Box::new(FuseAnyway(7)),
        Box::new(Pick("EX-3002")),
        open("heart", 8, "Cine", None),
        // In some window sizes the edge of the volume is exactly in the middle of a row of
        // pixels, and then both sides are right.
        look("edge-between-pixels", 8, |s| {
            let by = [0.3, 0.3];
            for view in [View::Axial, View::Coronal, View::Sagittal] {
                s.apply(Move::Pan { view, by });
            }
            Ok(())
        }),
        equal("pixels-phase-1", 8),
        look("phase-3", 8, |s| {
            s.time.as_mut().ok_or("no series in time")?.go(2);
            Ok(())
        }),
        equal("pixels-phase-3", 8),
        Box::new(Film { seen: Vec::new() }),
        Box::new(Pick("EX-3003")),
        Box::new(Stacks(9)),
        Box::new(Pick("EX-3000")),
        Box::new(ShowAdded::default()),
    ];
    steps.extend(more);
    steps
}

fn turn(scene: &mut Scene, view: View, radians: f64, only: Option<View>) {
    scene.apply(Move::RotateLines {
        view,
        radians,
        only,
    });
}

/// So many measurements lie in the plane of a view.
fn measured(scene: &Scene, view: View, wanted: usize) -> Result<(), String> {
    let all = scene.measured();
    let on = |m: &&_| scene.lies(view, m) == Some(measure::Lies::On);
    match all.iter().filter(on).count() {
        n if n == wanted => Ok(()),
        n => Err(format!(
            "{n} measurements in the plane in place of {wanted}"
        )),
    }
}

fn suv(scene: &Scene, at: [f64; 3]) -> Result<(), String> {
    let over = scene.over.as_ref().ok_or("nothing over the CT")?;
    let suv = over.fusion.read(at).overlay.and_then(|s| s.suv);
    match suv {
        Some(suv) if (suv - 8.0).abs() < 0.01 => Ok(()),
        other => Err(format!("SUV {other:?} in place of 8")),
    }
}

fn window(app: &mut App, tab: u32) -> Result<&mut Window, String> {
    let window = app.features.mpr.window_mut(tab);
    window.ok_or_else(|| "the MPR window is not there".into())
}

fn scene(app: &mut App, tab: u32) -> Result<&mut Scene, String> {
    let scene = window(app, tab)?.scene_mut();
    scene.ok_or_else(|| "the MPR window shows no volume".into())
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

struct Open {
    name: &'static str,
    tab: u32,
    base: &'static str,
    over: Option<&'static str>,
}

fn open(
    name: &'static str,
    tab: u32,
    base: &'static str,
    over: Option<&'static str>,
) -> Box<dyn Step> {
    Box::new(Open {
        name,
        tab,
        base,
        over,
    })
}

impl Step for Open {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let base = series(app, self.base)?;
        let command = match self.over {
            Some(over) => Command::Fuse(base, series(app, over)?),
            None => Command::OpenSeries(base),
        };
        stage.tab = Some(FeatureTab(Kind::Mpr, self.tab));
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
        Ok(app.feature_window(tab) == Some(false) && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let scene = scene(app, self.tab)?;
        stage.note = Some(format!("{} notices", scene.notices().len()));
        no_draft(scene)
    }
}

fn no_draft(scene: &Scene) -> Result<(), String> {
    if scene.pictures.iter().any(|p| p.draft().is_some()) {
        return Err("a draft stayed on the screen".into());
    }
    Ok(())
}

/// A change that a user makes with the tools.
struct Do {
    name: &'static str,
    tab: u32,
    work: Work,
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.work)(scene(app, self.tab)?)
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
        no_draft(scene(app, self.tab)?)
    }
}

/// Adds the slab planes of a view to the study, as the menu does.
struct AddPlanes {
    asked: bool,
}

impl Step for AddPlanes {
    fn name(&self) -> String {
        "planes-added-to-the-study".into()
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
        if !self.asked {
            self.asked = true;
            let order = {
                let s = scene(app, 1)?;
                let range = s.range(View::Coronal);
                s.several_planes(View::Coronal, &range)?
            };
            app.with_features(|features, cx| {
                let window = features.mpr.window_mut(1);
                if let Some(s) = window.and_then(Window::scene_mut) {
                    s.saving.start(order, cx.services);
                }
            });
            return Ok(false);
        }
        let s = scene(app, 1)?;
        match &s.saving.said {
            _ if s.saving.is_busy() => Ok(false),
            Some(Ok(_)) => Ok(stage.settled(app)),
            Some(Err(e)) => Err(e.clone()),
            None => Err("nothing was added".into()),
        }
    }
}

/// The images that were added in the viewer, beside those they were computed from.
#[derive(Default)]
struct ShowAdded {
    /// The series on the left and on the right.
    wanted: Option<[SeriesId; 2]>,
    chosen: bool,
    turned: bool,
}

impl Step for ShowAdded {
    fn name(&self) -> String {
        "an-added-plane-in-the-viewer".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let from = series(app, "Straight")?;
        let mut all = app.browser.preview().into_iter().flatten();
        let added = all.find(|s| s.description.starts_with("MPR "));
        let added = added.ok_or("the added series is not there")?.id;
        let study = app.browser.row(0).ok_or("the study is not there")?.id;
        let view = app.open(study, None).ok_or("the study did not open")?;
        stage.view = Some(view);
        app.set_layout(view, 1, 2);
        self.wanted = Some([from, added]);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) || !app.pictures_ready() {
            return Ok(false);
        }
        let wanted = self.wanted.ok_or("no series")?;
        if !self.chosen {
            // Only now, because the study has its own choice when it opens.
            self.chosen = true;
            let id = stage.view.ok_or("no open study")?;
            app.with_view(id, |v, s| {
                for (tile, series) in wanted.into_iter().enumerate() {
                    v.show_series(tile, series, s);
                }
            });
            return Ok(false);
        }
        let view = stage.view(app).ok_or("no open study")?;
        if [0, 1].map(|tile| view.tile_series(tile)) != wanted.map(Some) {
            return Err("the added series is not on the screen".into());
        }
        if self.turned {
            return Ok(true);
        }
        self.turned = true;
        // The middle of both, where the bodies are.
        for tile in [0, 1] {
            let view = stage.view_mut(app)?;
            view.activate(tile);
            let content = view.active().ok_or("no open series")?;
            let geometry = content.geometry();
            let slices = &geometry.slices;
            if tile == 1 && !slices.iter().all(Option::is_some) {
                return Err("an added image has no place in the patient".into());
            }
            let middle = slices.len() / 2;
            view.apply(viewer_engine::Command::GoTo(middle));
        }
        Ok(false)
    }
}

/// Moves the crosshair and waits for the full picture each time.
struct Moves {
    name: &'static str,
    slab: Option<f64>,
    left: u32,
}

impl Step for Moves {
    fn name(&self) -> String {
        self.name.into()
    }

    /// The full picture of a slab begins only when nothing has moved for a while, so its time
    /// is printed and not judged.
    fn action(&self) -> Option<Action> {
        self.slab.is_none().then_some(Action::Image)
    }

    fn counts_inputs(&self) -> bool {
        true
    }

    fn slow_by_nature(&self) -> bool {
        self.slab.is_some()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        if let Some(thickness) = self.slab {
            scene(app, 1)?.set_slab(thickness, SlabMode::Max);
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) {
            return Ok(false);
        }
        let s = scene(app, 1)?;
        let full = s.pictures.iter().filter_map(|p| p.full_ms).max();
        if self.left == 0 {
            stage.note = full.map(|ms| format!("full pictures in the background: {ms} ms"));
            return Ok(true);
        }
        self.left -= 1;
        stage.input();
        // To and fro, so that every view changes and none leaves the volume.
        let by = if self.left.is_multiple_of(2) {
            7.0
        } else {
            -7.0
        };
        let to = s.planes.get().crosshair().map(|v| v + by);
        s.apply(Move::MoveCrosshair { to });
        stage.restart_clock();
        Ok(false)
    }
}

/// Moves the slab in every frame, as a drag does. A draft may be shown until it stops.
struct Drag {
    left: u32,
}

impl Step for Drag {
    fn name(&self) -> String {
        "slab-drag".into()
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
        let s = scene(app, 1)?;
        let drafts = s.pictures.iter().filter(|p| p.draft().is_some()).count();
        stage.note = Some(format!("{drafts} views were drafts at the end"));
        s.apply(Move::Scroll {
            view: View::Axial,
            steps: 0.5,
        });
        turn(s, View::Axial, 0.01, None);
        Ok(false)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        no_draft(scene(app, 1)?)
    }
}

pub fn pixels(name: &'static str, tab: u32) -> Box<dyn Step> {
    Box::new(Pixels { name, tab })
}

/// Compares every view with the reference on the CPU, without lines and text.
struct Pixels {
    name: &'static str,
    tab: u32,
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
        let phase = scene.time.as_ref().map_or(0, |t| t.store.current());
        let mut wrong = Vec::new();
        for area in scene.expected()? {
            let [left, top, width, height] = area.place.map(|v| v as usize);
            let (mut within, mut edges) = (0, 0);
            let mut coloured = false;
            for y in 0..height {
                for x in 0..width {
                    let shown = picture.pixels()[(top + y) * picture.width() + left + x];
                    let wanted = area.pixels[y * width + x];
                    let differences = shown.to_array().into_iter().zip(wanted);
                    let differences =
                        differences.map(|(s, w)| s.abs_diff((w * 255.0).round() as u8));
                    let d = differences.max().unwrap_or(0);
                    coloured |= shown.r() > 40;
                    if d > PIXEL_TOLERANCE {
                        edges += 1;
                    } else {
                        within = within.max(d);
                    }
                }
            }
            let compared = width * height;
            if !coloured {
                wrong.push(format!("{:?} is black", area.view));
            }
            if edges > compared * EDGES / 1_000_000 {
                wrong.push(format!("{edges} of {compared} pixels in {:?}", area.view));
            }
            stage.note = Some(format!(
                "{}, {:?}: {edges} differ",
                stage.note.take().unwrap_or_default(),
                area.view
            ));
            stage.pixels.push(PixelCheck {
                tile: area.view as usize + 1,
                image: phase + 1,
                size: [width as u32, height as u32],
                compared: compared - edges,
                largest_difference: within,
            });
        }
        if wrong.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "the screen differs from the reference: {}",
                wrong.join(", ")
            ))
        }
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
        app.request(Request::To(Kind::Mpr, Command::OpenSeries(single)));
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        let window = app.features.mpr.window(self.0);
        match window.map(|w| &w.stage) {
            Some(Content::Failed(..)) => Ok(true),
            Some(Content::Ready(_)) => Err("one slice was taken for a volume".into()),
            _ => Ok(false),
        }
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        app.request(Request::Close(FeatureTab(Kind::Mpr, self.0)));
        Ok(())
    }
}

struct FuseAnyway(u32);

impl Step for FuseAnyway {
    fn name(&self) -> String {
        "fused-by-choice".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let window = window(app, self.0)?;
        if !matches!(window.adding, Adding::Refused(..)) {
            return Err("another frame of reference was not refused".into());
        }
        window.fuse_anyway();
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
        let over = scene(app, self.0)?.over.as_ref();
        let notice = over.and_then(|o| o.fusion.notice());
        notice.map(|_| ()).ok_or("the choice is not marked".into())
    }
}

/// Plays all phases twice.
struct Film {
    seen: Vec<usize>,
}

impl Step for Film {
    fn name(&self) -> String {
        "film".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let time = scene(app, 8)?.time.as_mut().ok_or("no series in time")?;
        time.playing = true;
        time.per_second = 10.0;
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let time = scene(app, 8)?.time.as_mut().ok_or("no series in time")?;
        let phase = time.store.current();
        if time.state(true) == PhaseState::Shown && self.seen.last() != Some(&phase) {
            self.seen.push(phase);
        }
        if self.seen.len() < 9 {
            return Ok(false);
        }
        time.playing = false;
        stage.note = Some(format!("phases {:?}", self.seen));
        let in_order = self
            .seen
            .windows(2)
            .all(|p| p[1] == (p[0] + 1) % time.len());
        if in_order {
            Ok(true)
        } else {
            Err("the phases came in another order".into())
        }
    }
}

/// Two b-values are not two times.
struct Stacks(u32);

impl Step for Stacks {
    fn name(&self) -> String {
        "b-values".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let series = series(app, "Diffusion")?;
        stage.tab = Some(FeatureTab(Kind::Mpr, self.0));
        app.request(Request::To(Kind::Mpr, Command::OpenSeries(series)));
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        let window = app.features.mpr.window(self.0);
        match window.map(|w| &w.stage) {
            Some(Content::Stacks(..)) => Ok(true),
            Some(Content::Ready(_)) => Err("b-values were taken for one volume".into()),
            _ => Ok(false),
        }
    }
}
