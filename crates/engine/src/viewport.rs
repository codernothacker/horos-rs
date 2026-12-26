//! State of one viewport and the commands that change it.

use std::f64::consts::TAU;

use serde::{Deserialize, Serialize};
use viewer_types::{Pixels, VoiFunction, Window};

use crate::source::LoadedFrame;
use crate::view::ViewTransform;

/// Pointer travel that changes the width by a factor of e, and the level by one width.
/// Horos uses the same speed at the start of a drag.
const DRAG_POINTS: f64 = 80.0;
const ZOOM_RANGE: (f64, f64) = (1e-3, 1e3);
const MAX_UNDO: usize = 100;

/// A window together with the function it is meant for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Windowing {
    pub window: Window,
    pub function: VoiFunction,
}

impl Windowing {
    /// Shows `min` as black and `max` as white. Whole numbers get a LINEAR window, others a
    /// LINEAR_EXACT one, because LINEAR cannot be narrower than 1.
    pub fn from_range(min: f64, max: f64, fractional: bool) -> Self {
        let (center, width) = ((min + max) / 2.0, max - min);
        if fractional {
            Self {
                window: Window { center, width },
                function: VoiFunction::LinearExact,
            }
        } else {
            Self {
                window: Window {
                    center: center + 0.5,
                    width: width + 1.0,
                },
                function: VoiFunction::Linear,
            }
        }
    }

    /// The same mapping written as LINEAR_EXACT.
    pub fn to_exact(self) -> Self {
        match self.function {
            // SIGMOID and a VOI LUT cannot be written that way.
            VoiFunction::LinearExact | VoiFunction::Sigmoid | VoiFunction::Lut => self,
            VoiFunction::Linear => Self {
                window: Window {
                    center: self.window.center - 0.5,
                    width: self.window.width.max(1.0) - 1.0,
                },
                function: VoiFunction::LinearExact,
            },
        }
    }
}

/// A named window, in the unit of the pixel values. Apply it with
/// [`Command::SetWindowValues`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPreset {
    pub name: String,
    pub center: f64,
    pub width: f64,
}

impl WindowPreset {
    /// Usual windows for a modality: CT in HU, PET in SUV. Empty for others.
    pub fn for_modality(modality: &str) -> Vec<Self> {
        let list: &[(&str, f64, f64)] = match modality {
            "CT" => &[
                ("Abdomen", 40.0, 350.0),
                ("Bone", 300.0, 1500.0),
                ("Brain", 40.0, 80.0),
                ("Lung", -500.0, 1400.0),
                ("Mediastinum", 40.0, 400.0),
                ("Angio", 300.0, 600.0),
            ],
            "PT" => &[
                ("SUV 0-5", 2.5, 5.0),
                ("SUV 0-6", 3.0, 6.0),
                ("SUV 0-7", 3.5, 7.0),
                ("SUV 0-10", 5.0, 10.0),
            ],
            _ => &[],
        };
        list.iter()
            .map(|(name, center, width)| Self {
                name: (*name).to_owned(),
                center: *center,
                width: *width,
            })
            .collect()
    }

    pub fn window(&self) -> Window {
        Window {
            center: self.center,
            width: self.width,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum WindowChoice {
    /// The window of the first frame that was shown, from its file or else its usual
    /// range. It stays the same while scrolling.
    #[default]
    Default,
    /// The window each frame has in its file, or else its smallest to largest value.
    PerFrame,
    /// Smallest to largest value of each frame.
    AutoRange,
    Fixed(Windowing),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Interpolation {
    Nearest,
    #[default]
    Linear,
}

/// Colour lookup table by name. The tables themselves belong to the renderer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Clut {
    #[default]
    Gray,
    Named(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Zoom {
    /// The whole image, also after the viewport is resized or the image rotated.
    #[default]
    Fit,
    /// Screen pixels per image column.
    Scale(f64),
}

/// Everything the user can change about how a series is shown.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ViewState {
    /// Zero-based index in the series.
    pub frame: usize,
    pub window: WindowChoice,
    /// On top of what the file asks for with MONOCHROME1.
    pub invert: bool,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Clockwise on screen, radians, in `0.0..2π`.
    pub rotation: f64,
    pub zoom: Zoom,
    /// Image coordinate in the middle of the viewport, or of what is free of it, see
    /// [`Viewport::set_margins`]; `None` is the middle of the image.
    pub center: Option<[f64; 2]>,
    pub interpolation: Interpolation,
    pub clut: Clut,
}

impl ViewState {
    /// Keeps the same part of the image in view when its matrix changes.
    fn reshape(&mut self, old: [u32; 2], new: [u32; 2]) {
        let ratio: [f64; 2] = std::array::from_fn(|i| f64::from(new[i]) / f64::from(old[i]));
        if let Some(c) = &mut self.center {
            *c = std::array::from_fn(|i| (c[i] + 0.5) * ratio[i] - 0.5);
        }
        if let Zoom::Scale(z) = &mut self.zoom {
            *z /= ratio[0];
        }
    }
}

/// What [`Viewport`] needs to know about the frame on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageInfo {
    /// `[columns, rows]`, each at least 1.
    pub size: [u32; 2],
    /// Row spacing / column spacing.
    pub pixel_aspect: f64,
    /// From the file.
    pub window: Option<Window>,
    pub function: VoiFunction,
    /// First and last input value of the VOI LUT, when the frame has one.
    pub lut_range: Option<[f64; 2]>,
    /// Smallest and largest value; `None` for colour.
    pub range: Option<[f64; 2]>,
    /// What to show at first without a window in the file. `None` for all of `range`.
    pub usual: Option<[f64; 2]>,
    /// The values are not whole numbers.
    pub fractional: bool,
}

impl ImageInfo {
    pub fn of(loaded: &LoadedFrame) -> Self {
        let frame = &loaded.frame;
        Self {
            size: [frame.width, frame.height],
            pixel_aspect: loaded.header.pixel_aspect,
            window: match frame.pixels {
                Pixels::Gray(_) => frame.default_window,
                Pixels::Rgba8(_) => None,
            },
            function: frame.voi_function,
            lut_range: frame.voi_lut.as_ref().map(|lut| {
                let first = f64::from(lut.first());
                [first, first + (lut.entries().len() - 1) as f64]
            }),
            range: loaded.range.map(|r| r.map(f64::from)),
            usual: loaded.usual,
            fractional: loaded.fractional,
        }
    }

    fn file_window(&self) -> Option<Windowing> {
        self.range?;
        if self.function == VoiFunction::Lut {
            // The window has no effect until a drag replaces the LUT by it.
            let [first, last] = self.lut_range?;
            return Some(Windowing {
                function: VoiFunction::Lut,
                ..Windowing::from_range(first, last, false)
            });
        }
        Some(Windowing {
            window: self.window?,
            function: self.function,
        })
    }

    fn auto_window(&self) -> Option<Windowing> {
        let [min, max] = self.range?;
        Some(Windowing::from_range(min, max, self.fractional))
    }

    fn usual_window(&self) -> Option<Windowing> {
        let [min, max] = self.usual.filter(|_| self.range.is_some())?;
        Some(Windowing::from_range(min, max, self.fractional))
    }

    fn aspect(&self) -> f64 {
        if self.pixel_aspect.is_finite() && self.pixel_aspect > 0.0 {
            self.pixel_aspect
        } else {
            1.0
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Clamped to the series.
    GoTo(usize),
    /// Steps forward or, when negative, back. Stops at the ends.
    Scroll(i64),
    SetWindow(WindowChoice),
    /// A typed window or a [`WindowPreset`], read with the VOI function of the image.
    SetWindowValues(Window),
    /// Pointer movement in points: right widens, up (negative `dy`) raises the level. The
    /// speed follows the current width, so it is as easy to use at 5 SUV as at 2000 HU.
    DragWindow {
        dx: f64,
        dy: f64,
    },
    SetInvert(bool),
    ToggleInvert,
    /// Mirrors what is on screen left to right, also when the image is rotated.
    FlipHorizontal,
    /// Mirrors what is on screen top to bottom.
    FlipVertical,
    /// Clockwise, radians.
    Rotate(f64),
    SetRotation(f64),
    /// Moves the image, in screen pixels.
    Pan {
        dx: f64,
        dy: f64,
    },
    /// Zooms and keeps the image point under `anchor` (screen pixels) in place.
    ZoomAbout {
        factor: f64,
        anchor: [f64; 2],
    },
    /// [`Zoom::Scale`] keeps the middle of the view in place; [`Zoom::Fit`] also centres.
    SetZoom(Zoom),
    /// Puts this image coordinate in the middle of the view; `None` is the middle of the image.
    /// It needs no image, so that a view can be set up before the first one is loaded.
    SetCenter(Option<[f64; 2]>),
    SetInterpolation(Interpolation),
    SetClut(Clut),
    /// Back to the default view and window. The frame and the interpolation stay.
    Reset,
}

/// The state of one viewport with its undo history. Plain data: it may be cloned freely and
/// never waits.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Viewport {
    state: ViewState,
    frames: usize,
    size: [f64; 2],
    /// What controls cover at the left, top, right and bottom, in screen pixels.
    margins: [f64; 4],
    image: Option<ImageInfo>,
    /// What [`WindowChoice::Default`] stands for.
    base: Option<Windowing>,
    past: Vec<ViewState>,
    future: Vec<ViewState>,
    /// State before the gesture that is in progress.
    gesture: Option<ViewState>,
}

impl Viewport {
    /// `frames` is the length of the series, `size` the viewport in screen pixels.
    pub fn new(frames: usize, size: [f64; 2]) -> Self {
        Self {
            frames,
            size,
            ..Self::default()
        }
    }

    pub fn state(&self) -> &ViewState {
        &self.state
    }

    pub fn frame_count(&self) -> usize {
        self.frames
    }

    pub fn size(&self) -> [f64; 2] {
        self.size
    }

    pub fn image(&self) -> Option<&ImageInfo> {
        self.image.as_ref()
    }

    pub fn resize(&mut self, size: [f64; 2]) {
        self.size = size;
    }

    /// The image is drawn on all of the viewport, but fitted into what is free, and
    /// [`ViewState::center`] is in the middle of that. In screen pixels, at the left, top,
    /// right and bottom.
    pub fn set_margins(&mut self, margins: [f64; 4]) {
        let [left, top, right, bottom] = margins;
        let fits = left + right < self.size[0] && top + bottom < self.size[1];
        let usable = fits && margins.iter().all(|m| *m >= 0.0);
        self.margins = if usable { margins } else { [0.0; 4] };
    }

    /// The middle of what is free, in screen pixels.
    pub fn middle(&self) -> [f64; 2] {
        let free = self.free();
        [0, 1].map(|i| self.margins[i] + free[i] / 2.0)
    }

    fn free(&self) -> [f64; 2] {
        let [left, top, right, bottom] = self.margins;
        [self.size[0] - left - right, self.size[1] - top - bottom]
    }

    /// The same view, with its middle moved from the middle of what is free to that of the
    /// viewport.
    fn placed(&self, mut view: ViewTransform) -> ViewTransform {
        let [left, top, right, bottom] = self.margins;
        let by = [(right - left) / 2.0, (bottom - top) / 2.0];
        if by != [0.0; 2] {
            let by = view.screen_to_pixel(self.size).vector(by);
            view.center = std::array::from_fn(|i| view.center[i] + by[i]);
        }
        view
    }

    /// Call when images were added to the series, or taken away. `place` gives the new number of
    /// an image. Everything else stays, also what can be undone.
    pub fn renumber(&mut self, frames: usize, place: impl Fn(usize) -> usize) {
        self.frames = frames;
        let states = [Some(&mut self.state), self.gesture.as_mut()];
        let states = states.into_iter().flatten();
        for state in states.chain(&mut self.past).chain(&mut self.future) {
            state.frame = place(state.frame).min(frames.saturating_sub(1));
        }
    }

    /// Call when another decoded frame is shown. A change of matrix size keeps the same part
    /// of the image in view at the same size.
    pub fn set_image(&mut self, image: ImageInfo) {
        let image = ImageInfo {
            size: image.size.map(|n| n.max(1)),
            ..image
        };
        if let Some(old) = self.image.filter(|old| old.size != image.size) {
            let states = [Some(&mut self.state), self.gesture.as_mut()];
            for state in states
                .into_iter()
                .flatten()
                .chain(&mut self.past)
                .chain(&mut self.future)
            {
                state.reshape(old.size, image.size);
            }
        }
        if self.base.is_none() {
            // The range of a blank first slice would not suit the others.
            let varied = image.range.is_some_and(|[min, max]| max > min);
            self.base = image.file_window().or_else(|| {
                image
                    .usual_window()
                    .or(image.auto_window())
                    .filter(|_| varied)
            });
        }
        self.image = Some(image);
    }

    /// The values of the images are other ones from now on. `begins_with` is the window that a
    /// series of such values began with, if they were shown before; otherwise the next image
    /// that is set says it. Returns that of the values until now, for when they come back.
    pub fn change_values(&mut self, begins_with: Option<Windowing>) -> Option<Windowing> {
        self.image = None;
        std::mem::replace(&mut self.base, begins_with)
    }

    /// Applies a command. Returns whether anything changed. Values that are not finite, and
    /// commands that need an image before the first [`Self::set_image`], change nothing.
    ///
    /// Each change can be undone, apart from moving to another frame.
    pub fn apply(&mut self, command: Command) -> bool {
        let view_change = !matches!(command, Command::GoTo(_) | Command::Scroll(_));
        let before = self.state.clone();
        if !self.apply_unrecorded(command) {
            return false;
        }
        if view_change {
            self.future.clear();
            if self.gesture.is_none() {
                self.record(before);
            }
        }
        true
    }

    fn record(&mut self, before: ViewState) {
        if self.past.len() >= MAX_UNDO {
            self.past.remove(0);
        }
        self.past.push(before);
    }

    /// This viewport while it shows another frame, for one of several images side by side or
    /// for the frame before the wanted one. Without the undo history.
    pub fn showing(&self, frame: usize, image: ImageInfo) -> Self {
        let mut other = Self {
            state: self.state.clone(),
            frames: self.frames,
            size: self.size,
            margins: self.margins,
            image: self.image,
            base: self.base,
            ..Self::default()
        };
        other.state.frame = frame;
        other.set_image(image);
        other
    }

    /// As [`Self::apply`], without a step in the undo history: for settings that a series
    /// opens with, and for changes that follow another viewport.
    pub fn apply_unrecorded(&mut self, command: Command) -> bool {
        match self.next_state(command) {
            Some(next) if next != self.state => {
                self.state = next;
                true
            }
            _ => false,
        }
    }

    /// Zoom and centre for an image of `size`, which may not be the one shown yet.
    pub(crate) fn follow_view(&mut self, zoom: f64, center: [f64; 2], size: [u32; 2]) {
        let mut next = ViewState {
            zoom: Zoom::Scale(zoom.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1)),
            center: Some(center),
            ..self.state.clone()
        };
        if let Some(image) = &self.image {
            next.reshape(size, image.size);
        }
        if zoom.is_finite() && center.iter().all(|v| v.is_finite()) {
            self.state = next;
        }
    }

    fn next_state(&self, command: Command) -> Option<ViewState> {
        let mut s = self.state.clone();
        match command {
            Command::GoTo(frame) => s.frame = frame.min(self.frames.saturating_sub(1)),
            Command::Scroll(by) => {
                let step = usize::try_from(by.unsigned_abs()).unwrap_or(usize::MAX);
                s.frame = if by < 0 {
                    s.frame.saturating_sub(step)
                } else {
                    s.frame.saturating_add(step)
                }
                .min(self.frames.saturating_sub(1));
            }
            Command::SetWindow(choice) => {
                if let WindowChoice::Fixed(w) = choice {
                    usable(w.window)?;
                }
                s.window = choice;
            }
            Command::SetWindowValues(window) => {
                let window = usable(window)?;
                let function = match self.image?.function {
                    // LINEAR has no narrower windows.
                    VoiFunction::Linear if window.width >= 1.0 => VoiFunction::Linear,
                    _ => VoiFunction::LinearExact,
                };
                s.window = WindowChoice::Fixed(Windowing { window, function });
            }
            Command::DragWindow { dx, dy } => {
                s.window = WindowChoice::Fixed(self.dragged_window(dx, dy)?);
            }
            Command::SetInvert(on) => s.invert = on,
            Command::ToggleInvert => s.invert = !s.invert,
            // The flip comes before the rotation, so mirroring the screen also turns the
            // rotation around.
            Command::FlipHorizontal => {
                s.flip_h = !s.flip_h;
                s.rotation = turn(-s.rotation)?;
            }
            Command::FlipVertical => {
                s.flip_v = !s.flip_v;
                s.rotation = turn(-s.rotation)?;
            }
            Command::Rotate(by) => s.rotation = turn(s.rotation + by)?,
            Command::SetRotation(to) => s.rotation = turn(to)?,
            Command::Pan { dx, dy } => {
                let view = self.free_view()?;
                let d = finite(view.screen_to_pixel(self.size).vector([dx, dy]))?;
                if d != [0.0; 2] {
                    s.center = Some(std::array::from_fn(|i| view.center[i] - d[i]));
                }
            }
            Command::ZoomAbout { factor, anchor } => {
                let view = self.free_view()?;
                let mut next = view;
                next.zoom = scale(view.zoom * factor)?;
                let under = |view| self.placed(view).screen_to_pixel(self.size).apply(anchor);
                let (before, after) = (under(view), under(next));
                let center = std::array::from_fn(|i| view.center[i] + before[i] - after[i]);
                if next.zoom != view.zoom {
                    s.zoom = Zoom::Scale(next.zoom);
                    s.center = Some(finite(center)?);
                }
            }
            Command::SetZoom(Zoom::Fit) => {
                s.zoom = Zoom::Fit;
                s.center = None;
            }
            Command::SetZoom(Zoom::Scale(z)) => s.zoom = Zoom::Scale(scale(z)?),
            Command::SetCenter(None) => s.center = None,
            Command::SetCenter(Some(center)) => s.center = Some(finite(center)?),
            Command::SetInterpolation(i) => s.interpolation = i,
            Command::SetClut(clut) => s.clut = clut,
            Command::Reset => {
                s = ViewState {
                    frame: s.frame,
                    interpolation: s.interpolation,
                    ..ViewState::default()
                }
            }
        }
        Some(s)
    }

    fn dragged_window(&self, dx: f64, dy: f64) -> Option<Windowing> {
        let image = self.image?;
        let mut w = self.windowing()?;
        if w.function == VoiFunction::Lut {
            w.function = VoiFunction::Linear;
        }
        if image.fractional {
            w = w.to_exact();
        }
        let span = image.range.map_or(0.0, |[min, max]| max - min);
        let min_width = match w.function {
            VoiFunction::Linear => 1.0,
            VoiFunction::LinearExact | VoiFunction::Sigmoid | VoiFunction::Lut => {
                (span * 1e-5).max(1e-9)
            }
        };
        let width = w.window.width.max(min_width);
        // The lower limit keeps the level movable when the window is very narrow.
        let level_speed = (width / DRAG_POINTS).max(span / 20_000.0);
        let window = Window {
            center: w.window.center - dy * level_speed,
            // Exponential, so that equal movements there and back cancel out however they
            // are divided into events, and the width never reaches zero.
            width: (width * (dx / DRAG_POINTS).exp()).clamp(min_width, 1e9),
        };
        Some(Windowing {
            window: usable(window)?,
            ..w
        })
    }

    /// Makes all commands until [`Self::end_gesture`] one undo step. Call it when a drag
    /// starts.
    pub fn begin_gesture(&mut self) {
        self.end_gesture();
        self.gesture = Some(self.state.clone());
    }

    pub fn end_gesture(&mut self) {
        if let Some(mut before) = self.gesture.take() {
            before.frame = self.state.frame;
            if before != self.state {
                self.record(before);
            }
        }
    }

    /// Takes back the last change of the view. The frame stays. Returns whether there was one.
    pub fn undo(&mut self) -> bool {
        self.end_gesture();
        let Some(previous) = self.past.pop() else {
            return false;
        };
        let current = self.restore(previous);
        self.future.push(current);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.end_gesture();
        let Some(next) = self.future.pop() else {
            return false;
        };
        let current = self.restore(next);
        self.past.push(current);
        true
    }

    fn restore(&mut self, state: ViewState) -> ViewState {
        let frame = self.state.frame;
        std::mem::replace(&mut self.state, ViewState { frame, ..state })
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// The window to draw with. `None` for colour images and before the first image.
    pub fn windowing(&self) -> Option<Windowing> {
        let image = self.image.filter(|i| i.range.is_some())?;
        match self.state.window {
            WindowChoice::Default => self.base,
            WindowChoice::PerFrame => image.file_window(),
            WindowChoice::AutoRange => None,
            WindowChoice::Fixed(w) => Some(w),
        }
        // Another frame of the series may have no VOI LUT.
        .filter(|w| w.function != VoiFunction::Lut || image.lut_range.is_some())
        .or_else(|| {
            image
                .file_window()
                .filter(|_| self.state.window != WindowChoice::AutoRange)
        })
        .or_else(|| {
            image
                .usual_window()
                .filter(|_| self.state.window != WindowChoice::AutoRange)
        })
        .or_else(|| image.auto_window())
    }

    /// The function that the file asks for. `None` for colour images and before the first image.
    pub fn file_function(&self) -> Option<VoiFunction> {
        let image = self.image.filter(|i| i.range.is_some())?;
        Some(image.function)
    }

    /// The window of now with the function SIGMOID, or linear. For images whose file asks for
    /// SIGMOID.
    pub fn with_sigmoid(&self, on: bool) -> Option<Command> {
        let file = self.file_function() == Some(VoiFunction::Sigmoid);
        let window = self.windowing().filter(|_| file)?.window;
        let function = match on {
            true => VoiFunction::Sigmoid,
            false if window.width >= 1.0 => VoiFunction::Linear,
            false => VoiFunction::LinearExact,
        };
        let new = WindowChoice::Fixed(Windowing { window, function });
        Some(Command::SetWindow(new))
    }

    /// The transform to draw with. `None` before the first image.
    pub fn view(&self) -> Option<ViewTransform> {
        Some(self.placed(self.free_view()?))
    }

    /// With the image coordinate in the middle of what is free as its middle.
    pub fn free_view(&self) -> Option<ViewTransform> {
        let image = self.image?;
        let mut view = ViewTransform {
            center: self
                .state
                .center
                .unwrap_or(image.size.map(|n| (f64::from(n) - 1.0) / 2.0)),
            zoom: 1.0,
            rotation: self.state.rotation,
            flip_h: self.state.flip_h,
            flip_v: self.state.flip_v,
            pixel_aspect: image.aspect(),
        };
        view.zoom = match self.state.zoom {
            Zoom::Fit => view.fit_zoom(image.size, self.free()),
            Zoom::Scale(z) => z,
        };
        Some(view)
    }

    /// Image coordinate under a screen position.
    pub fn screen_to_pixel(&self, screen: [f64; 2]) -> Option<[f64; 2]> {
        Some(self.view()?.screen_to_pixel(self.size).apply(screen))
    }

    pub fn pixel_to_screen(&self, pixel: [f64; 2]) -> Option<[f64; 2]> {
        Some(self.view()?.pixel_to_screen(self.size).apply(pixel))
    }
}

fn usable(w: Window) -> Option<Window> {
    (w.center.is_finite() && w.width.is_finite() && w.width >= 0.0).then_some(w)
}

fn finite(v: [f64; 2]) -> Option<[f64; 2]> {
    v.iter().all(|v| v.is_finite()).then_some(v)
}

fn scale(z: f64) -> Option<f64> {
    (z.is_finite() && z > 0.0).then(|| z.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1))
}

/// An angle in `0.0..2π`.
fn turn(angle: f64) -> Option<f64> {
    let a = angle.rem_euclid(TAU);
    // Rounding can give exactly 2π.
    angle.is_finite().then_some(if a < TAU { a } else { 0.0 })
}
