//! What a 3D window shows once its series is there: the volume, from where it is seen, and
//! how it is drawn. No widgets.

use super::appearance::Appearance;
use super::bodies::Bodies;
use super::crop::{Crop, Side};
use super::curve::{Curve, presets};
use super::cuts::{Action, Connected, Cut, Cuts, Kept, Seen, Target};
use super::endo::{Endo, Spot, first_wall, looks_to, lumen};
use super::eye::{Body, Eye, letters, pixel_mm, seen_from, zoom};
use super::fly::{Fly, SavedFly};
use super::fusion::{Over, SavedOver};
use super::gpu::{Detail, Gfx, OnGpu, Picking, Picture, Shown, Wanted};
use super::kept::Kind as KeptAs;
use super::measure::{Aim, Measuring};
use super::phases::Phases;
use super::planes::Planes;
use super::presets::Pictures;
use super::save::Saving;
use super::stereo::{How as StereoHow, Right, Stereo};
use super::surface::{How, Parts, Surface};
use super::turning::Turning;
use crate::mpr::look::{Look, SavedLook, Unit, no_suv, reading, unit_of, usual_range};
use crate::mpr::position;
use crate::tasks::Tasks;
use eframe::egui::{self, Rect};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use viewer_engine::{EdgeLabels, PixelUnit};
use viewer_flight::Fill;
use viewer_library::{SeriesId, StudyId};
use viewer_mpr::{SeriesVolume, Warning};
use viewer_render::{
    Camera, CropBox, GpuVolume, RayMode, RenderError, SlabMode, ViewFrom, VolumeShape,
};
use viewer_types::{Vec3, VoiFunction, dot};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Mip,
    MinIp,
    Mean,
    Volume,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Mip, Self::MinIp, Self::Mean, Self::Volume];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mip => "MIP",
            Self::MinIp => "MinIP",
            Self::Mean => "Mean",
            Self::Volume => "VR",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Mip => "Maximum intensity projection",
            Self::MinIp => "Minimum intensity projection",
            Self::Mean => "Mean of the values along each ray",
            Self::Volume => "Volume rendering",
        }
    }

    /// Of a picture that was made.
    pub fn of(mode: &RayMode) -> Self {
        match mode {
            RayMode::Volume(_) => Self::Volume,
            RayMode::Projection { mode, .. } => match mode {
                SlabMode::Max => Self::Mip,
                SlabMode::Min => Self::MinIp,
                SlabMode::Mean => Self::Mean,
            },
        }
    }
}

/// What the main button of the mouse does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Turn,
    Window,
    Pan,
    Zoom,
    /// Turns the picture.
    Roll,
    /// Draws an outline.
    Scissor,
    /// A click hides what is connected, such as bone.
    Connected,
    /// A click finds an end.
    Length,
    /// A click finds a place, which gets a name.
    Point,
}

/// What is open at the side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Editor,
    Presets,
    Surface,
    Fly,
    Measure,
    Bodies,
    Phases,
    Appearance,
    // Only icons.
    Crop,
    Shading,
}

impl Panel {
    /// At its top.
    pub fn name(self) -> &'static str {
        match self {
            Self::Editor => "CLUT Editor",
            Self::Presets => "3D Presets",
            Self::Surface => "Surface",
            Self::Fly => "Fly Thru",
            Self::Measure => "Measure",
            Self::Bodies => "ROI Volumes",
            Self::Phases => "4D Player",
            Self::Appearance => "Appearance",
            Self::Crop => "Crop",
            Self::Shading => "Shading",
        }
    }
}

/// What the mouse holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    Turn,
    Roll,
    Window,
    Pan,
    /// Where it began, in pixels.
    Zoom([f64; 2]),
    Outline,
    /// A side of the crop box: where the side and the pointer were, and the way of the side on
    /// the screen, both in points. See [`super::crop::along`].
    Side {
        side: Side,
        from: f64,
        pointer: [f64; 2],
        way: [f64; 2],
    },
}

/// The point of one of the curves that is being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chosen {
    Opacity(usize),
    Color(usize),
}

/// Drawn with the scissor. It belongs to one view: when that changes it is gone.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub seen: Seen,
    /// In pixels of that view.
    pub points: Vec<[f64; 2]>,
}

impl Outline {
    /// Enough for any line that a hand draws.
    const MOST: usize = 20_000;

    /// Points nearer than two pixels change nothing that one could see.
    pub fn add(&mut self, point: [f64; 2]) {
        let far = |p: &[f64; 2]| (p[0] - point[0]).hypot(p[1] - point[1]) >= 2.0;
        if self.points.last().is_none_or(far) && self.points.len() < Self::MOST {
            self.points.push(point);
        }
    }
}

/// What was seen at a click that is to hide what is connected.
#[derive(Clone, Copy)]
struct Bone {
    ray: Vec3,
    crop: Option<CropBox>,
    how: Cutting,
}

/// What a click was for.
#[derive(Clone, Copy)]
enum Why {
    Mark,
    Bone(Bone),
    Measure(Aim),
}

/// How the cuts are made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cutting {
    /// The scissor leaves what is behind the clicked point.
    pub not_behind: bool,
    /// The smallest value of what a click hides.
    pub low: f64,
    pub keep_only: bool,
    pub spare_others: bool,
}

/// Of [`Scene::marks`], for every picture but the full one.
pub const DRAFT: &str = "Draft: small structures can be missing";

/// What was clicked.
#[derive(Clone, Debug, PartialEq)]
pub enum Marked {
    /// Where it is in the patient, and the value there as a text.
    Point(Vec3, String),
    /// Why there is no position.
    Nothing(String),
}

pub struct Scene {
    /// Modality and description, without the patient.
    pub name: String,
    /// Modality and number: nothing that somebody has typed.
    pub short: String,
    pub volume: Arc<SeriesVolume>,
    /// Another series on top.
    pub over: Option<Box<Over>>,
    pub on_gpu: Option<OnGpu>,
    /// The same volume, sent by another window. Only until it is used.
    offered: Option<GpuVolume>,
    pub detail: Detail,
    pub body: Body,
    pub whole: CropBox,
    pub eye: Eye,
    pub mode: Mode,
    /// Of projections.
    pub look: Look,
    pub curve: Curve,
    /// The window of the images it was opened from.
    pub of_images: Option<viewer_types::Window>,
    /// Since when each good message is there, see the bar.
    pub said_since: [Option<(String, f64)>; 3],
    pub crop: Crop,
    pub appearance: Appearance,
    pub picture: Picture,
    /// Left, top, width and height in screen pixels, when it was last drawn.
    pub place: [u32; 4],
    /// The picture in the last frame, which is the one that the user aims at.
    pub(super) drawn_at: Option<super::draw::Place>,
    pub tool: Tool,
    pub grab: Option<Grab>,
    pub chosen: Option<Chosen>,
    pub panel: Option<Panel>,
    pub marked: Option<Marked>,
    /// The picture that the button of the mouse went down on.
    pressed: Option<(Option<Wanted>, [f64; 2])>,
    picking: Option<(Picking, Why)>,
    pub measures: Measuring,
    /// ROIs over several images.
    pub bodies: Bodies,
    pub cuts: Cuts,
    pub cutting: Cutting,
    pub outline: Option<Outline>,
    /// To be done with it after the cut that is being made.
    next_cut: Option<Cut>,
    /// The keys were for a button or a field in the frame before.
    pub(super) typed: bool,
    pub surface: Surface,
    /// For the next surface.
    pub how: How,
    pub saving: Saving,
    pub turning: Turning,
    /// The answer to [`Self::ask_file`].
    file_dialog: Option<Receiver<Option<Action>>>,
    /// Asks for a frame from another thread.
    pub wake: Arc<dyn Fn() + Send + Sync>,
    /// The name of a new preset while it is being typed.
    pub naming: Option<String>,
    pub small: Pictures,
    /// Where the orientation cube was last drawn, for the mouse.
    pub cube_at: Cell<Option<Rect>>,
    /// Picture without anything on it, for a comparison with the reference.
    pub bare: bool,
    /// As it began, to know whether something was changed.
    fresh: Option<Box<SavedScene>>,
    /// It is as the user left the series the last time. Until the user goes on with it.
    pub as_left: bool,
    /// How the series was opened.
    pub note: Option<String>,
    /// Where a picture that is added to the study belongs.
    pub ids: Option<(StudyId, SeriesId)>,
    /// A click has noticed that the graphics device is lost.
    lost: bool,
    /// The eye is inside: 3D Endoscopy.
    pub endo: Option<Endo>,
    /// A place inside that is being looked for, and where the eye was then.
    going_inside: Option<(Endo, Receiver<Option<Endo>>)>,
    pub planes: Planes,
    pub fly: Fly,
    pub stereo: Stereo,
    pub right: Right,
    /// Of a series in time.
    pub phases: Option<Phases>,
}

/// HU. Blood without contrast medium and muscles are below it.
const ABOVE_TISSUES: f64 = 100.0;

impl Scene {
    pub fn new(
        name: String,
        volume: Arc<SeriesVolume>,
        offered: Option<GpuVolume>,
    ) -> Result<Self, RenderError> {
        let whole = CropBox::whole(&VolumeShape::from(volume.volume()));
        let body = Body::of(&whole);
        let look = Look::of(&volume);
        Ok(Self {
            name,
            short: String::new(),
            over: None,
            appearance: Appearance::of(&volume, &look),
            curve: first_curve(&volume, &look)?,
            of_images: None,
            said_since: Default::default(),
            look: look.clone(),
            on_gpu: None,
            offered,
            detail: Detail::Full,
            eye: Eye::new(&body),
            body,
            whole,
            mode: Mode::Mip,
            crop: Crop::default(),
            picture: Picture::default(),
            place: [0, 0, 1, 1],
            tool: Tool::Turn,
            grab: None,
            chosen: None,
            panel: None,
            marked: None,
            drawn_at: None,
            pressed: None,
            picking: None,
            measures: Measuring::default(),
            bodies: Bodies::default(),
            cuts: Cuts::default(),
            cutting: Cutting {
                not_behind: false,
                // For CT with contrast: most of bone, and hardly soft tissue.
                low: match volume.unit() {
                    PixelUnit::Hounsfield => 200.0,
                    _ => look.window.center,
                },
                keep_only: false,
                spare_others: true,
            },
            outline: None,
            next_cut: None,
            typed: false,
            surface: Surface::default(),
            how: How {
                value: match volume.unit() {
                    PixelUnit::Hounsfield => 300.0,
                    _ => look.window.center,
                },
                parts: Parts::Largest,
                smooth: false,
                reduce: None,
            },
            saving: Saving::default(),
            turning: Turning::default(),
            file_dialog: None,
            wake: Arc::new(|| {}),
            naming: None,
            small: Pictures::default(),
            cube_at: Cell::default(),
            bare: false,
            fresh: None,
            as_left: false,
            note: None,
            ids: None,
            lost: false,
            endo: None,
            going_inside: None,
            planes: Planes::default(),
            fly: Fly::default(),
            stereo: Stereo::default(),
            right: Right::default(),
            phases: None,
            volume,
        })
    }

    /// The window and the colours of the images it is opened from. A rendering takes only a
    /// window that the user has set, and for CT only one that begins above the soft tissues:
    /// they would hide vessels and bone.
    pub fn begin_with(&mut self, images: &crate::feature::Planes) {
        if self.endo.is_some() {
            return;
        }
        let window = images.window.filter(|w| w.function != VoiFunction::Lut);
        if let Some(w) = window {
            (self.look.window, self.look.voi) = (w.window, w.function);
            // With the numbers that the images say.
            self.of_images = Some(w.window);
            let low = w.window.center - w.window.width / 2.0;
            if images.set && (!self.is_hounsfield() || low >= ABOVE_TISSUES) {
                self.curve.set_window(w.window);
            }
        }
        if let Some(colours) = &images.colours {
            self.look.take_colours(colours);
            if colours.0.is_some() && self.look.clut != 0 {
                self.curve.use_table(self.look.clut);
            }
        }
    }

    pub fn unit(&self) -> Unit {
        unit_of(&self.volume)
    }

    pub fn is_hounsfield(&self) -> bool {
        *self.volume.unit() == PixelUnit::Hounsfield
    }

    pub fn dims(&self) -> [u32; 3] {
        self.volume.grid().dims()
    }

    pub fn size(&self) -> [u32; 2] {
        [self.place[2], self.place[3]]
    }

    // Commands

    pub fn look_from(&mut self, from: ViewFrom) {
        self.fly.stop();
        if let Some(endo) = &mut self.endo {
            [endo.pose.direction, endo.pose.up] = from.axes();
            return;
        }
        self.eye.look_from(from, &self.body);
    }

    pub fn turn(&mut self, by: [f64; 2]) {
        self.fly.stop();
        let size = self.size();
        match &mut self.endo {
            Some(endo) => endo.look(by, size),
            None => self.eye.turn(by, &self.body, size),
        }
    }

    /// Around the vertical line of the picture.
    pub fn turn_level(&mut self, degrees: f64) {
        self.fly.stop();
        self.eye.turn_by(degrees.to_radians(), false, &self.body);
    }

    pub fn roll(&mut self, radians: f64) {
        self.fly.stop();
        let size = self.size();
        match &mut self.endo {
            // What is seen turns with the pointer, so the eye turns against it.
            Some(endo) => endo.pose = endo.pose.rolled(-radians),
            None => self.eye.roll(radians, &self.body, size),
        }
    }

    pub fn pan(&mut self, by: [f64; 2]) {
        self.fly.stop();
        let size = self.size();
        match &mut self.endo {
            Some(endo) => endo.shift(by, size, &self.body),
            None => self.eye.pan(by, &self.body, size),
        }
    }

    pub fn zoom_at(&mut self, factor: f64, pixel: [f64; 2]) {
        self.fly.stop();
        if self.endo.is_none() {
            self.eye.zoom_at(factor, pixel, &self.body, self.size());
        }
    }

    /// The whole volume, or the longest free way before an eye that is inside.
    pub fn fit(&mut self) {
        self.fly.stop();
        match &mut self.endo {
            Some(endo) => {
                if let Some(lumen) = lumen(&self.volume, &self.curve, endo.fill) {
                    endo.look_along(&lumen);
                }
            }
            None => self.eye.fit(&self.body),
        }
    }

    /// From the front, whole, and parallel as at the start. An eye that is inside goes to where
    /// it began.
    pub fn reset(&mut self) {
        self.fly.stop();
        if let Some(endo) = &self.endo {
            self.look_inside(Endo::new(endo.fill, &self.body));
            return;
        }
        self.eye = Eye::new(&self.body);
        self.eye.perspective = self.stereo.is_on();
    }

    /// With the values that the images are shown with.
    pub fn look_at(&mut self, preset: viewer_render::Preset) -> Result<(), String> {
        let window = Look::of(&self.volume).window;
        self.curve = Curve::of(preset, window).map_err(|e| e.to_string())?;
        self.chosen = None;
        Ok(())
    }

    pub fn set_perspective(&mut self, on: bool) {
        if !on {
            self.set_stereo(StereoHow::Off);
        }
        self.eye.perspective = on;
    }

    // Inside

    /// Begins with 3D Endoscopy, with a wall for what fills the organ.
    pub fn go_inside(&mut self, fill: Fill) {
        let images = Look::of(&self.volume).window;
        let wall = first_wall(fill, self.is_hounsfield(), images);
        self.curve = Curve::of_wall(wall, fill == Fill::Air);
        (self.chosen, self.mode) = (None, Mode::Volume);
        let start = Endo::new(fill, &self.body);
        // Where it is stays, when it is inside already.
        let start = self.endo.map_or(start, |e| Endo { pose: e.pose, fill });
        // The way through another organ leads nowhere in this one.
        if self.endo.is_some_and(|e| e.fill != fill) {
            (self.fly.ends, self.fly.placing) = ([None; 2], None);
        }
        self.endo = Some(start);
        self.look_inside(start);
    }

    /// To the hollow part that is nearest to the present place.
    pub fn go_to_hollow(&mut self) {
        if let Some(endo) = self.endo {
            self.look_inside(endo);
        }
    }

    /// Looks for a hollow part near `from`, on a thread.
    fn look_inside(&mut self, from: Endo) {
        self.endo = Some(from);
        let (sender, answer) = channel();
        let (volume, wake) = (Arc::clone(&self.volume), Arc::clone(&self.wake));
        let curve = self.curve.clone();
        let started = std::thread::Builder::new()
            .name("3d-hollow".into())
            .spawn(move || {
                let _ = sender.send(from.inside(&volume, &curve));
                wake();
            });
        // Without a thread the eye stays where it is, and the picture says where that is.
        self.going_inside = started.is_ok().then_some((from, answer));
    }

    fn came_inside(&mut self) {
        let Some((from, answer)) = &self.going_inside else {
            return;
        };
        let found = match answer.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            found => found.ok().flatten(),
        };
        // Not when the user has moved meanwhile.
        let stayed = self.endo == Some(*from);
        self.going_inside = None;
        match found {
            Some(found) if stayed => self.endo = Some(found),
            None => {
                let why = "No hollow part was found. Choose what fills the organ, or move the \
                           camera in the planes.";
                self.fly.said = Some(Err(why.into()));
            }
            _ => {}
        }
    }

    /// Ahead by so many steps, or back.
    pub fn fly_by(&mut self, steps: f64) {
        self.fly.stop();
        if let Some(endo) = &mut self.endo {
            endo.fly(steps, &self.volume, &self.curve, &self.body);
        }
    }

    /// To a place in the patient, looking the same way.
    pub fn move_camera(&mut self, to: Vec3) {
        self.fly.stop();
        if let Some(endo) = &mut self.endo {
            endo.move_to(to, &self.body);
        }
    }

    /// Of the eye, when it is inside.
    pub fn spot(&self) -> Option<Spot> {
        let curve = (self.mode == Mode::Volume).then_some(&self.curve);
        Some(self.endo.as_ref()?.spot(&self.volume, curve))
    }

    pub fn set_side(&mut self, side: Side, to: f64) {
        self.crop.set(side, to, self.dims());
    }

    /// The window of a projection, or the range of the curves.
    pub fn drag_window(&mut self, dx: f64, dy: f64) {
        if let Some(over) = self.over.as_mut().filter(|o| o.own_window) {
            over.look.drag(dx, dy);
            return;
        }
        match self.mode {
            Mode::Volume => self.curve.drag(dx, dy),
            _ => self.look.drag(dx, dy),
        }
    }

    /// The button of the mouse went down on a pixel of the picture that is on the screen, or
    /// beside it.
    pub fn press(&mut self, pixel: Option<[f64; 2]>) {
        let shown = self.picture.shown().map(|s| s.wanted.clone());
        self.pressed = pixel.map(|pixel| (shown, pixel));
    }

    /// Looks for the point under the pixel that the button went down on: with the camera, mode,
    /// curve, crop box and cuts of the picture on the screen, whatever is wanted by now, and with
    /// all samples, also when it is a draft. Nothing is said when it is not the picture that the
    /// button went down on.
    pub fn pick(&mut self, gfx: &Arc<Gfx>) {
        let Some((pressed, pixel)) = self.pressed.take() else {
            return;
        };
        let Some(shown) = self.picture.shown() else {
            return;
        };
        if pressed.as_ref() != Some(&shown.wanted) {
            self.picking = None;
            let text = "The picture changed during the click. Click again.";
            self.marked = Some(Marked::Nothing(text.into()));
            return;
        }
        let connected = self.tool == Tool::Connected;
        if connected && self.cuts.is_busy() {
            return;
        }
        self.picking = None;
        if Mode::of(&shown.wanted.mode) == Mode::Mean {
            let text = "A mean belongs to no single position.";
            self.marked = Some(Marked::Nothing(text.into()));
            return;
        }
        let mut wanted = shown.wanted.clone();
        let ray = wanted.camera.ray(wanted.size, pixel);
        if connected {
            // What is hidden is of the volume, not of a body.
            wanted.within = None;
        }
        let why = match ray {
            Ok(ray) if connected => Why::Bone(Bone {
                ray: ray.direction,
                crop: wanted.crop,
                how: self.cutting,
            }),
            _ if self.tool.measures() => match self.aim(&wanted, pixel) {
                Ok(aim) => {
                    // The images that say where it is are those of the volume.
                    wanted.top = None;
                    Why::Measure(aim)
                }
                Err(text) => {
                    self.marked = Some(Marked::Nothing(text));
                    return;
                }
            },
            _ => Why::Mark,
        };
        self.picking = Some((Picking::start(gfx, wanted, pixel), why));
    }

    /// The position in the patient, once, when a click has found one.
    pub fn picked(&mut self) -> Option<Vec3> {
        let (picking, why) = self.picking.as_ref()?;
        let (result, why) = (picking.result()?.clone(), *why);
        self.picking = None;
        if let (Ok(Some(pick)), Why::Measure(aim)) = (&result, why) {
            self.found_end(aim, pick.position);
            return Some(pick.position);
        }
        if let (Ok(Some(pick)), Why::Bone(Bone { ray, crop, how })) = (&result, why) {
            self.cut(Action::Connected(Connected {
                at: pick.position,
                ray,
                low: how.low,
                keep_only: how.keep_only,
                spare_others: how.spare_others,
                crop,
            }));
            self.marked = None;
            return None;
        }
        let (marked, position) = match result {
            Ok(Some(pick)) => {
                // From all voxels, also when the picture has only some of them.
                let value = match self.volume.sample(pick.position) {
                    Some(sample) => reading(&sample),
                    None => String::new(),
                };
                let marked = Marked::Point(pick.position, value);
                (marked, Some(pick.position))
            }
            Ok(None) => (Marked::Nothing("Nothing is shown there.".into()), None),
            Err(e) => {
                self.lost |= e == RenderError::DeviceLost;
                (Marked::Nothing(format!("{e}.")), None)
            }
        };
        self.marked = Some(marked);
        position
    }

    /// Value and position of what was clicked.
    pub fn marked_text(&self) -> Option<String> {
        match self.marked.as_ref()? {
            Marked::Point(at, value) => Some(format!("{value}   {}", position(*at))),
            Marked::Nothing(why) => Some(why.clone()),
        }
    }

    /// The picture that was clicked is of another volume.
    pub(super) fn stop_picking(&mut self) {
        (self.picking, self.pressed) = (None, None);
    }

    // Hiding

    /// Begins to change what is hidden.
    pub fn cut(&mut self, action: Action) {
        let target = self.target();
        let wake = Arc::clone(&self.wake);
        self.cuts.start(action, &self.volume, target, wake);
    }

    /// Where the mask for the present volume on the GPU goes.
    fn target(&self) -> Option<Target> {
        let on_gpu = self.on_gpu.as_ref()?;
        Some(Target {
            gfx: Arc::clone(on_gpu.gfx()),
            volume: on_gpu.sent()?.volume.clone(),
            number: on_gpu.number,
            top: self.top_on_gpu(),
        })
    }

    fn top_on_gpu(&self) -> Option<GpuVolume> {
        let over = self.over.as_ref()?.on_gpu.as_ref()?;
        Some(over.sent()?.volume.clone())
    }

    /// What the user sees, for an outline or a click.
    pub fn view(&self) -> Seen {
        let crop = match self.picture.shown() {
            Some(shown) => shown.wanted.crop,
            None => self.crop_box(),
        };
        Seen {
            camera: self.seen(),
            size: self.seen_size(),
            crop,
        }
    }

    /// Uses the outline and takes it away.
    pub fn cut_outline(&mut self, cut: Cut) {
        if self.cuts.is_busy() {
            // A key is quicker than the cut before.
            self.next_cut = self.outline.is_some().then_some(cut);
            return;
        }
        let Some(outline) = self.outline.take() else {
            return;
        };
        let deepest = match &self.marked {
            Some(Marked::Point(at, _)) if self.cutting.not_behind => Some(*at),
            _ => None,
        };
        self.cut(Action::Cut {
            seen: outline.seen,
            outline: outline.points,
            cut,
            deepest,
        });
    }

    /// Asks where cuts are to be saved, or which are to be opened.
    pub fn ask_file(&mut self, save: bool, tasks: &Tasks) -> Result<(), String> {
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new().add_filter("Cuts of a volume", &["cuts"]);
        let picked: Pin<Box<dyn Future<Output = _> + Send>> = if save {
            let dialog = dialog.set_title("Save the cuts");
            Box::pin(dialog.set_file_name("volume.cuts").save_file())
        } else {
            Box::pin(dialog.set_title("Open cuts").pick_file())
        };
        let (sender, answer) = channel();
        let wake = Arc::clone(&self.wake);
        tasks.detached("3d-cuts-dialog", move |_| {
            let picked = pollster::block_on(picked).map(|f| f.path().to_owned());
            let _ = sender.send(picked.map(|p| {
                if save {
                    Action::Save(p)
                } else {
                    Action::Load(p)
                }
            }));
            wake();
        })?;
        self.file_dialog = Some(answer);
        Ok(())
    }

    // Drawing

    /// Before each frame.
    pub fn logic(&mut self, gfx: Option<&Arc<Gfx>>) {
        self.phases_logic(gfx);
        if self
            .on_gpu
            .as_ref()
            .is_some_and(|g| g.detail != self.sent_as())
        {
            self.on_gpu = None;
        }
        if let (None, Some(gfx)) = (&self.on_gpu, gfx) {
            let detail = self.sent_as();
            let there = self.offered.take().filter(|_| detail == Detail::Full);
            self.on_gpu = Some(OnGpu::start(gfx, &self.volume, detail, there));
        }
        self.learn_measures();
        self.surface.logic();
        self.saving.logic();
        self.came_inside();
        self.fly_logic();
        self.key_pictures_logic();
        if let Some(gfx) = gfx {
            self.film_logic(gfx);
        }
        self.check_surface();
        let dialog = self.file_dialog.as_ref().filter(|_| !self.cuts.is_busy());
        if let Some(picked) = dialog.and_then(|d| d.try_recv().ok()) {
            self.file_dialog = None;
            if let Some(action) = picked {
                self.cut(action);
            }
        }
        let (target, wake) = (self.target(), Arc::clone(&self.wake));
        self.cuts.logic(&self.volume, target, wake);
        if !self.cuts.is_busy()
            && let Some(cut) = self.next_cut.take()
        {
            self.cut_outline(cut);
        }
        if let Some(at) = self.cuts.found.take() {
            let value = self.volume.sample(at).map(|s| reading(&s));
            self.marked = Some(Marked::Point(at, value.unwrap_or_default()));
        }
    }

    /// Less grain is for volume rendering only: the largest value of a ray has to be one that is
    /// there. Half the resolution is smooth already.
    pub(super) fn sent_as(&self) -> Detail {
        match self.detail {
            Detail::Full if self.appearance.smooth && self.mode == Mode::Volume => Detail::Smooth,
            detail => detail,
        }
    }

    /// Why the volume is not on the GPU.
    pub fn gpu_error(&self) -> Option<&RenderError> {
        self.on_gpu.as_ref()?.error()
    }

    /// Tries the upload again, perhaps with less detail.
    pub fn send_again(&mut self, detail: Detail) {
        self.detail = detail;
        self.on_gpu = None;
        if let Some(over) = &mut self.over {
            over.on_gpu = None;
        }
        self.picture.clear();
        self.right.picture.clear();
    }

    pub fn ray_mode(&self, outside: f32) -> Result<RayMode, RenderError> {
        let mode = match self.mode {
            Mode::Volume => {
                let mut look = self.curve.look()?;
                look.background = self.appearance.background;
                return Ok(RayMode::Volume(look));
            }
            Mode::Mip => SlabMode::Max,
            Mode::MinIp => SlabMode::Min,
            Mode::Mean => SlabMode::Mean,
        };
        Ok(RayMode::Projection { mode, outside })
    }

    /// Of the only eye, or of the middle between both.
    pub fn camera(&self) -> Camera {
        match &self.endo {
            Some(endo) => endo.camera(self.size()),
            None => self.eye.camera(&self.body, self.size()),
        }
    }

    pub fn crop_box(&self) -> Option<CropBox> {
        let crop = || self.crop.hides().then(|| self.crop.of(&self.whole));
        self.slab_box().or_else(crop)
    }

    /// The picture that belongs to the present state. `None` while something is on its way.
    /// With stereo that of the left eye.
    pub fn wanted(&self, gfx: &Arc<Gfx>) -> Option<Wanted> {
        self.wanted_by(gfx, -1.0)
    }

    pub(super) fn wanted_middle(&self, gfx: &Arc<Gfx>) -> Option<Wanted> {
        let on_gpu = self.on_gpu.as_ref()?;
        let outside = gfx.outside(&self.volume, self.look.invert);
        let mode = self.ray_mode(outside).ok()?;
        let top = self.over.as_ref().and_then(|o| o.wanted(&mode));
        let mut wanted = Wanted {
            volume: on_gpu.sent()?.volume.clone(),
            number: on_gpu.number,
            camera: self.camera(),
            mode,
            top,
            within: self.within(),
            crop: self.crop_box(),
            mask: self.cuts.mask(on_gpu.number).ok()?,
            size: self.size(),
            efforts: Default::default(),
        };
        // Until its shader is there, the volume alone can be turned. The picture says so.
        if !gfx.is_ready_with_top(&wanted) {
            wanted.top = None;
        }
        if !gfx.is_ready_with_solids(&wanted) {
            wanted.within = None;
        }
        Some(wanted)
    }

    /// The shaders for the present kind of picture are there. Until then nothing may be drawn,
    /// because it would wait for them.
    pub fn is_ready(&self, gfx: &Arc<Gfx>) -> bool {
        self.wanted(gfx).is_some_and(|w| gfx.is_ready(&w))
    }

    /// Brings the picture closer to the present state. Its size is known by now.
    pub fn draw(&mut self, gfx: &Arc<Gfx>, ctx: &egui::Context) {
        if !self.is_ready(gfx) {
            return;
        }
        let frames = self.fly.frames();
        (self.picture.frames, self.right.picture.frames) = (frames, frames);
        if self.stereo.is_on() {
            self.draw_pair(gfx, ctx);
        } else if let Some(wanted) = self.wanted(gfx) {
            self.picture.update(gfx, wanted, ctx);
        }
    }

    /// What everything drawn over the picture has to follow: the camera of the picture on the
    /// screen, which can be some frames behind on a slow adapter, or else the present one.
    pub fn seen(&self) -> Camera {
        match self.picture.shown() {
            Some(shown) => shown.wanted.camera,
            None => self.camera(),
        }
    }

    /// The number of pixels of that picture. It differs from [`Self::size`] until there is a
    /// new one for a window that has changed.
    pub fn seen_size(&self) -> [u32; 2] {
        let shown = self.picture.shown();
        shown.map_or(self.size(), |s| s.wanted.size)
    }

    pub fn zoom(&self) -> f64 {
        zoom(&self.seen(), &self.eye, &self.body)
    }

    pub fn letters(&self) -> EdgeLabels {
        let letters = letters(&self.seen()).unwrap_or_default();
        letters.doubted(self.volume.sides_unknown())
    }

    /// The kind of the picture on the screen.
    pub fn seen_mode(&self) -> Mode {
        let shown = self.picture.shown();
        shown.map_or(self.mode, |s| Mode::of(&s.wanted.mode))
    }

    /// The kind of picture and the side it is seen from.
    pub fn title(&self) -> String {
        let name = match self.seen_mode() {
            _ if self.endo.is_some() => "3D Endoscopy",
            Mode::Volume => "Volume rendering",
            mode => mode.name(),
        };
        let stereo = if self.stereo.is_on() { ". Stereo" } else { "" };
        let phase = self.phase_text().map(|p| format!(". {p}"));
        format!(
            "{name}. {}{stereo}{}",
            self.side(),
            phase.unwrap_or_default()
        )
    }

    pub fn side(&self) -> String {
        let side = match self.endo {
            Some(_) => looks_to(&self.seen()),
            None => seen_from(&self.seen()),
        };
        match self.volume.sides_unknown() {
            true => format!("{side}?"),
            false => side,
        }
    }

    /// Millimetres of a pixel of the picture, only where that is the same for the whole picture.
    pub fn pixel_mm(&self) -> Option<f64> {
        pixel_mm(&self.seen(), self.seen_size())
    }

    /// The picture on the screen is one of the present state, at any quality. While shaders are
    /// being made nothing new is asked for, and the one before stays: that is none.
    pub(super) fn is_present(&self) -> bool {
        let wanted = self.on_gpu.as_ref().and_then(|g| self.wanted(g.gfx()));
        match (wanted, self.picture.shown()) {
            (Some(wanted), Some(shown)) => shown.wanted == wanted && self.right_is_present(),
            // An error has its own text in place of the picture.
            _ => self.cuts.mask_error().is_some(),
        }
    }

    /// The picture hides what is hidden now.
    pub(super) fn cuts_are_shown(&self) -> bool {
        let number = self.on_gpu.as_ref().map_or(0, |g| g.number);
        let Ok(mask) = self.cuts.mask(number) else {
            return self.cuts.mask_error().is_some();
        };
        let shown = self.picture.shown();
        shown.is_some_and(|s| s.wanted.cuts() == mask.map(|m| m.1))
    }

    /// Everything is there and what is on the screen is no draft.
    pub fn settled(&self, needs_gpu: bool) -> bool {
        !self.cuts.is_busy()
            && !self.surface.is_busy()
            && !self.saving.is_busy()
            && !self.fly.is_busy()
            && self.bodies.is_settled()
            && self.phases.as_ref().is_none_or(Phases::is_settled)
            && self.going_inside.is_none()
            && (!needs_gpu
                || self.gpu_error().is_some()
                || self.picture_error().is_some()
                || self.picking.is_none()
                    && self.picture.is_settled()
                    && self.right_is_settled()
                    && self.glasses_are_there()
                    && self.is_present()
                    && !self.over_is_missing()
                    && !self.solids_are_missing()
                    && self.cuts_are_shown())
    }

    /// A click is on its way through the volume.
    pub fn is_picking(&self) -> bool {
        self.picking.is_some()
    }

    /// What was asked for last is on the screen, perhaps as a draft that is marked as one.
    pub fn answered(&self, needs_gpu: bool) -> bool {
        self.settled(needs_gpu)
            || !self.cuts.is_busy()
                && self.is_present()
                && !self.over_is_missing()
                && !self.solids_are_missing()
                && self.cuts_are_shown()
    }

    /// For the output of `--flow`.
    pub fn state(&self) -> String {
        let on_gpu = self.on_gpu.as_ref().map(OnGpu::state);
        let over = self.over.as_ref().map(|o| match &o.on_gpu {
            Some(on_gpu) => format!(", on top {}", on_gpu.state()),
            None => ", on top not sent".into(),
        });
        format!(
            "{:?}, picking {}, cuts at work {}, place {:?}, {}{}, {}",
            self.mode,
            self.picking.is_some(),
            self.cuts.is_busy(),
            self.place,
            on_gpu.unwrap_or_else(|| "nothing sent".into()),
            over.unwrap_or_default(),
            self.picture.state()
        )
    }

    /// Of either eye.
    pub fn picture_error(&self) -> Option<RenderError> {
        let glasses = || {
            let gfx = self.needed_glasses()?;
            gfx.glasses()?.as_ref().err().cloned()
        };
        let error = self.picture.error().or_else(|| self.right_error());
        error.or_else(glasses)
    }

    fn needed_glasses(&self) -> Option<&Arc<Gfx>> {
        let on_gpu = self.on_gpu.as_ref()?;
        (self.stereo.how == StereoHow::RedCyan).then(|| on_gpu.gfx())
    }

    /// The colours for both eyes can be drawn, or are not needed.
    pub fn glasses_are_there(&self) -> bool {
        self.needed_glasses().is_none_or(|g| g.glasses().is_some())
    }

    pub fn error(&self) -> Option<String> {
        let gpu = self.gpu_error().cloned();
        let gpu = gpu.or(self.cuts.mask_error().cloned());
        gpu.or(self.picture_error()).map(|e| e.to_string())
    }

    pub fn lost_device(&self) -> bool {
        let picture = self.picture_error();
        let over = self.over.as_ref().and_then(|o| o.on_gpu.as_ref());
        self.lost
            || over.and_then(OnGpu::error) == Some(&RenderError::DeviceLost)
            || self.gpu_error() == Some(&RenderError::DeviceLost)
            || picture == Some(RenderError::DeviceLost)
            || self.cuts.mask_error() == Some(&RenderError::DeviceLost)
    }

    /// What the reader has to know, in full sentences.
    pub fn notices(&self) -> Vec<String> {
        let volume = &self.volume;
        let warnings = volume.warnings().iter().map(Warning::to_string);
        let more = [no_suv(volume), tilt(volume), self.note.clone()];
        let mut all: Vec<String> = warnings.chain(more.into_iter().flatten()).collect();
        all.extend(self.notices_of_over());
        all.extend(self.bodies.error.clone());
        if let Some(phases) = &self.phases
            && let Some(why) = phases.error()
        {
            let phase = phases.label(phases.store.current());
            all.push(format!("{phase} cannot be shown: {why}"));
        }
        for said in [
            &self.cuts.said,
            &self.surface.said,
            &self.saving.said,
            &self.turning.said,
            &self.fly.said,
        ] {
            if let Some(Err(e)) = said {
                all.push(e.clone());
            }
        }
        if let Kept::Lost(why) = &self.cuts.kept {
            all.push(format!(
                "What is hidden would be shown again if the program had to start again: {why}"
            ));
        }
        if self.detail == Detail::Coarser {
            all.push(
                "The volume is drawn with half the resolution, because graphics memory is \
                 short. Small structures can be missing."
                    .into(),
            );
        }
        all
    }

    /// The same in a few words, on the picture.
    pub fn marks(&self) -> Vec<String> {
        let mut marks = Vec::new();
        let shown = self.picture.shown();
        match self.spot() {
            Some(Spot::Wall) => marks.push("The camera is in a wall"),
            Some(Spot::Outside) => marks.push("The camera is outside the volume"),
            Some(Spot::Free) | None => {}
        }
        let cropped = self.crop.hides() || shown.is_some_and(|s| s.wanted.crop.is_some());
        if self.slab().is_none() && cropped {
            marks.push("Cropped: parts are hidden");
        }
        if self.cuts.hides() || shown.is_some_and(|s| s.wanted.mask.is_some()) {
            // The scissor is for the volume, as in Horos.
            marks.push(match self.over {
                Some(_) => "Cut away: parts are hidden, but not of the series on top",
                None => "Cut away: parts are hidden",
            });
        }
        for warning in self.volume.warnings() {
            match warning {
                Warning::Resampled { .. } => marks.push("Uneven slices, partly interpolated"),
                Warning::GapsBetweenSlices { .. } => marks.push("Gaps between slices"),
                Warning::UnknownThickness { .. } => marks.push("Slice thickness unknown"),
                Warning::Replaced(_) => marks.push("Missing values replaced"),
                Warning::ChangedValues { .. } => marks.push("Pixel values changed by hand"),
                Warning::UnknownSides => marks.push("Sides of the patient unknown"),
                _ => {}
            }
        }
        if self.solids_are_missing() {
            marks.push(match self.bodies.seen.is_empty() {
                true => "Surfaces are not in the picture yet",
                false => "ROI volumes are not in the picture yet",
            });
        }
        marks.extend(self.no_bodies());
        marks.extend(self.no_surfaces());
        if let Some(within) = self.within().filter(|w| w.alone)
            && !self.solids_are_missing()
        {
            let surfaces = within.surfaces.iter().any(Option::is_some);
            marks.push(match (within.sent.is_some(), surfaces) {
                (true, false) => "Only the ROI volumes are shown",
                (true, true) => "Only surfaces and ROI volumes are shown",
                _ => "Only surfaces are shown",
            });
        }
        if self.detail == Detail::Coarser {
            marks.push("Half resolution");
        }
        if self.sent_as() == Detail::Smooth {
            marks.push("Smoothed: small structures can be missing");
        }
        // One of another size is stretched or shrunk.
        let draft = |s: &Shown| !s.is_full() || s.wanted.size != self.size();
        if self.picture.shown().is_some_and(draft) {
            marks.push(DRAFT);
        }
        // Whether they belong together matters more than all of that.
        let own = marks.into_iter().map(str::to_owned);
        let slab = self.slab().map(|s| {
            let thickness = s.thickness;
            format!("Slab of {thickness:.1} mm: all before and behind it is hidden")
        });
        let all = self.marks_of_over().into_iter().chain(slab);
        all.chain(own).collect()
    }

    // Saving

    pub fn save(&self) -> SavedScene {
        SavedScene {
            eye: self.eye.bare(),
            mode: self.mode,
            look: self.look.save(),
            curve: self.curve.clone(),
            crop: self.crop,
            appearance: Some(self.appearance.save(self.bodies.alone)),
            detail: self.detail,
            endo: self.endo,
            over: self.save_over(),
            fly: Some(self.save_fly()),
            stereo: self.stereo,
            cuts: match self.cuts.kept {
                Kept::Nothing => SavedCuts::Nothing,
                Kept::File => SavedCuts::File,
                Kept::Lost(_) => SavedCuts::Lost,
            },
        }
    }

    /// For the next window with the series. What lies on top, stereo and the resolution are for
    /// this window only.
    pub fn save_kept(&self) -> SavedScene {
        SavedScene {
            over: None,
            stereo: Stereo::default(),
            detail: Detail::Full,
            appearance: Some(self.appearance.save(false)),
            ..self.save()
        }
    }

    pub fn kept_as(&self) -> KeptAs {
        match (&self.endo, self.mode) {
            (Some(_), _) => KeptAs::Inside,
            (None, Mode::Volume) => KeptAs::Rendering,
            _ => KeptAs::Projection,
        }
    }

    /// Without a graphics card the usual look of CT takes some ten times as long as bone: nearly
    /// all samples have something, and each of them its light.
    pub fn begin_cheaply(&mut self) {
        if *self.volume.unit() == PixelUnit::Hounsfield
            && let Ok(bone) = Curve::of(viewer_render::Preset::CtBone, self.look.window)
        {
            self.curve = bone;
        }
    }

    /// Now it is as a new window begins.
    pub fn is_fresh(&mut self) {
        self.fresh = Some(Box::new(self.save_kept()));
    }

    /// Something is not as in a new window.
    pub fn is_changed(&self) -> bool {
        let now = self.save_kept();
        self.fresh.as_deref().is_some_and(|fresh| *fresh != now)
    }

    /// As the series was left. The cuts are in a file.
    pub fn go_on(&mut self, saved: &SavedScene, cuts: std::path::PathBuf) {
        self.cuts.from = Some(cuts);
        self.restore(saved);
        self.as_left = true;
    }

    /// As if the series were opened for the first time. Hidden parts can be hidden again with
    /// undo.
    pub fn begin_afresh(&mut self) {
        let Some(fresh) = self.fresh.clone() else {
            return;
        };
        self.fly.stop();
        self.fly.reset();
        self.restore(&fresh);
        if let Some(endo) = &self.endo {
            let first = Endo::new(endo.fill, &self.body);
            self.look_inside(first);
        }
        if self.cuts.hides() {
            self.cut(Action::ShowAll);
        }
        (self.outline, self.marked, self.chosen) = (None, None, None);
        self.as_left = false;
    }

    /// What is not usable stays as at the start.
    pub fn restore(&mut self, saved: &SavedScene) {
        if saved.eye.is_usable(&self.body) {
            self.eye = saved.eye;
        }
        if saved.curve.is_usable() {
            self.curve = saved.curve.clone();
        }
        if saved.crop.is_usable() {
            self.crop = saved.crop;
        }
        if let Some(appearance) = saved.appearance.filter(Appearance::is_usable) {
            self.appearance = appearance;
            self.bodies.alone = appearance.is_alone();
        }
        self.mode = saved.mode;
        self.look.restore(&saved.look);
        if let Some(endo) = saved.endo.filter(|e| e.is_usable(&self.body)) {
            (self.endo, self.mode) = (Some(endo), Mode::Volume);
            self.going_inside = None;
        }
        if let Some(fly) = &saved.fly {
            self.restore_fly(fly);
        }
        if saved.stereo.is_usable() {
            self.stereo.degrees = saved.stereo.degrees;
            self.set_stereo(saved.stereo.how);
        }
        self.detail = saved.detail;
        match saved.cuts {
            SavedCuts::Nothing => {}
            SavedCuts::File => {
                let wake = Arc::clone(&self.wake);
                self.cuts.restore(&self.volume, wake);
            }
            SavedCuts::Lost => {
                let text = "What was hidden before the program started again could not be kept. \
                            Everything is shown.";
                self.cuts.said = Some(Err(text.into()));
            }
        }
    }
}

/// The curves for the start.
pub fn first_curve(volume: &SeriesVolume, look: &Look) -> Result<Curve, RenderError> {
    let hounsfield = *volume.unit() == PixelUnit::Hounsfield;
    // Not the window of the files, when that has no use for the values.
    let window = if look.window.width > 0.0 {
        look.window
    } else {
        usual_range(volume)
    };
    Curve::of(presets(hounsfield)[0], window)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedScene {
    eye: Eye,
    mode: Mode,
    look: SavedLook,
    curve: Curve,
    crop: Crop,
    detail: Detail,
    #[serde(default)]
    appearance: Option<Appearance>,
    #[serde(default)]
    endo: Option<Endo>,
    /// Loaded again by the window.
    #[serde(default)]
    pub over: Option<SavedOver>,
    #[serde(default)]
    fly: Option<SavedFly>,
    #[serde(default)]
    stereo: Stereo,
    #[serde(default)]
    cuts: SavedCuts,
}

impl SavedScene {
    pub fn has_cuts(&self) -> bool {
        self.cuts == SavedCuts::File
    }
}

/// The cuts themselves are in a file, which is written when they change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
enum SavedCuts {
    #[default]
    Nothing,
    File,
    Lost,
}

/// Slices that are not perpendicular to the direction in which they are stacked.
fn tilt(volume: &SeriesVolume) -> Option<String> {
    let (first, step) = (volume.grid().first_slice(), volume.grid().slice_step());
    let along = dot(step, first.normal()).abs() / dot(step, step).sqrt();
    let degrees = along.min(1.0).acos().to_degrees();
    (degrees > 0.5).then(|| {
        format!(
            "Tilted acquisition: the slices lean by {degrees:.1}°. The picture is corrected for it."
        )
    })
}
