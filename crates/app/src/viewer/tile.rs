//! One tile: a series, how it is shown, and what the mouse does to it.

use super::Settings;
use super::gpu::{Gfx, TileGpu, TilePaint, Upload};
use super::text::image_text;
use crate::tasks::lock;
use crate::theme;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, PointerButton, Rect, Response, Role, Sense, Stroke,
    StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use eframe::egui_wgpu;
use std::sync::{Arc, Mutex};
use viewer_engine::{
    AnnotationInput, AnnotationLayout, Command, Focus, FrameLoader, FrameStatus, Identity,
    ImageInfo, LoadedFrame, Series, Viewport, Zoom, annotate, edge_labels, probe, scale_bar,
};
use viewer_library::{SeriesId, SeriesRow};
use viewer_render::GpuImage;
use viewer_types::FrameRef;

/// Scroll distance on a trackpad, in points, that counts as one step of a wheel.
const POINTS_PER_SLICE: f32 = 12.0;

/// The image on screen. Text on the tile always describes this one, which can be older than
/// the one asked for while that is being loaded.
struct OnScreen {
    index: usize,
    frame: Arc<LoadedFrame>,
    /// `None` without a GPU, in tests.
    image: Option<GpuImage>,
    id: u64,
}

/// A series in a tile.
pub struct Content {
    pub row: SeriesRow,
    series: Series,
    pub viewport: Viewport,
    on_screen: Option<OnScreen>,
    upload: Option<Upload>,
    /// What the loader was last told: frame, direction, and whether the tile is visible.
    focus: Option<(usize, i32)>,
    wheel: f32,
    gpu: Arc<Mutex<TileGpu>>,
    images: u64,
}

/// What the image asked for is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Shown,
    Loading,
    Stalled,
    Failed(String),
}

#[derive(Default)]
pub enum Tile {
    #[default]
    Empty,
    /// The list of images is being read. The number identifies the request.
    Waiting(u64, SeriesRow),
    Failed(SeriesRow, String),
    Open(Box<Content>),
}

pub struct TileInput<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    pub settings: &'a Settings,
    pub active: bool,
    /// Only with several tiles does the active one need a mark.
    pub mark_active: bool,
}

impl Tile {
    pub fn series(&self) -> Option<SeriesId> {
        match self {
            Self::Empty => None,
            Self::Waiting(_, row) | Self::Failed(row, _) => Some(row.id),
            Self::Open(content) => Some(content.row.id),
        }
    }

    pub fn content(&self) -> Option<&Content> {
        match self {
            Self::Open(content) => Some(content),
            _ => None,
        }
    }

    pub fn content_mut(&mut self) -> Option<&mut Content> {
        match self {
            Self::Open(content) => Some(content),
            _ => None,
        }
    }

    /// Nothing more will change without the user.
    pub fn settled(&self) -> bool {
        match self {
            Self::Empty | Self::Failed(..) => true,
            Self::Waiting(..) => false,
            Self::Open(c) => matches!(c.state(), State::Shown | State::Failed(_)),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, input: &TileInput) -> Response {
        let response = ui.interact(rect, ui.scope_id(), Sense::click_and_drag());
        if !matches!(self, Self::Open(_)) {
            ui.painter().rect_filled(rect, 0.0, theme::IMAGE);
        }
        match self {
            Self::Empty => {
                let text = "Drag a series here";
                theme::notice(ui, rect, text, "", theme::DIM);
            }
            Self::Waiting(..) => theme::notice(ui, rect, "Loading", "", theme::DIM),
            Self::Failed(_, reason) => {
                theme::notice(
                    ui,
                    rect,
                    "This series cannot be opened",
                    reason,
                    theme::ERROR,
                );
            }
            Self::Open(content) => content.ui(ui, rect, &response, input),
        }
        if input.active && input.mark_active {
            let line = Stroke::new(1.0, theme::ACCENT);
            ui.painter()
                .rect_stroke(rect, 0.0, line, StrokeKind::Inside);
        }
        response
    }
}

impl Content {
    pub fn new(row: SeriesRow, frames: Vec<FrameRef>, loader: &FrameLoader) -> Self {
        Self {
            viewport: Viewport::new(frames.len(), [1.0; 2]),
            series: loader.open(frames),
            row,
            on_screen: None,
            upload: None,
            focus: None,
            wheel: 0.0,
            gpu: Arc::default(),
            images: 0,
        }
    }

    /// Shows the images in the same way as before they were read again. `last` is the image
    /// that was on screen.
    pub fn restore(&mut self, before: &Viewport, last: Option<&FrameRef>) {
        let at = |i: &usize| self.series.frame_ref(*i);
        let place = (0..self.series.len()).find(|i| last.is_some() && at(i) == last);
        let old = before.state();
        if before.frame_count() == self.viewport.frame_count() {
            self.viewport = before.clone();
        } else {
            if old.flip_h {
                self.viewport.apply(Command::FlipHorizontal);
            }
            if old.flip_v {
                self.viewport.apply(Command::FlipVertical);
            }
            for command in [
                Command::SetWindow(old.window),
                Command::SetInvert(old.invert),
                Command::SetRotation(old.rotation),
                Command::SetInterpolation(old.interpolation),
                Command::SetClut(old.clut.clone()),
                Command::SetZoom(old.zoom),
            ] {
                self.viewport.apply(command);
            }
        }
        self.apply(Command::GoTo(place.unwrap_or(old.frame)));
    }

    /// The file and frame asked for.
    pub fn source(&self) -> Option<&FrameRef> {
        self.series.frame_ref(self.viewport.state().frame)
    }

    pub fn apply(&mut self, command: Command) {
        let before = self.viewport.state().frame;
        self.viewport.apply(command);
        let after = self.viewport.state().frame;
        if before != after {
            self.focus_on(after, if after > before { 1 } else { -1 });
        }
    }

    fn focus_on(&mut self, frame: usize, direction: i32) {
        self.focus = Some((frame, direction));
        self.series.set_focus(Focus {
            direction,
            ..Focus::frame(frame)
        });
    }

    /// The tile is not visible any more: it needs no memory for images it does not show.
    pub fn hide(&mut self) {
        if self.focus.take().is_some() {
            self.series.set_focus(Focus::default());
        }
    }

    pub fn retry(&mut self) {
        self.series.retry(self.viewport.state().frame);
    }

    pub fn state(&self) -> State {
        let frame = self.viewport.state().frame;
        if let Some(e) = lock(&self.gpu).error() {
            return State::Failed(e.to_string());
        }
        match self.series.get(frame) {
            FrameStatus::Ready(_) => match (&self.on_screen, &self.upload) {
                (Some(o), _) if o.index == frame => State::Shown,
                (_, Some(u)) => match u.result() {
                    Some(Err(e)) => State::Failed(e.to_string()),
                    _ => State::Loading,
                },
                _ => State::Loading,
            },
            FrameStatus::Failed(e) => State::Failed(e.to_string()),
            FrameStatus::OutOfRange => State::Failed("the series has no images".into()),
            FrameStatus::Stalled => State::Stalled,
            FrameStatus::Loading | FrameStatus::NotScheduled => State::Loading,
        }
    }

    /// The image on screen and its index.
    pub fn shown(&self) -> Option<(usize, &Arc<LoadedFrame>)> {
        self.on_screen.as_ref().map(|o| (o.index, &o.frame))
    }

    /// Puts the wanted image on screen once it is decoded and on the GPU.
    fn update(&mut self, gfx: Option<&Arc<Gfx>>) {
        let index = self.viewport.state().frame;
        if self.focus.map(|f| f.0) != Some(index) {
            self.focus_on(index, 0);
        }
        let status = self.series.get(index);
        let Some(frame) = status.ready() else {
            if matches!(status, FrameStatus::Failed(_)) {
                self.on_screen = None;
            }
            return;
        };
        if let Some(o) = &self.on_screen
            && Arc::ptr_eq(&o.frame, frame)
        {
            // Can be at two places in a series.
            if o.index != index {
                let id = o.id;
                self.on_screen = self.on_screen.take().map(|o| OnScreen { index, id, ..o });
            }
            return;
        }
        let image = match gfx {
            None => None,
            Some(gfx) => {
                if self.upload.as_ref().is_none_or(|u| !u.is_of(frame)) {
                    self.upload = Some(gfx.upload(frame));
                }
                match self.upload.as_ref().and_then(Upload::result) {
                    None => return,
                    Some(Err(_)) => {
                        self.on_screen = None;
                        return;
                    }
                    Some(Ok(image)) => Some(image),
                }
            }
        };
        self.upload = None;
        self.images += 1;
        self.viewport.set_image(ImageInfo::of(frame));
        self.on_screen = Some(OnScreen {
            index,
            frame: Arc::clone(frame),
            image,
            id: self.images,
        });
    }

    fn ui(&mut self, ui: &mut Ui, rect: Rect, response: &Response, input: &TileInput) {
        let scale = f64::from(ui.pixels_per_point());
        let size = [rect.width(), rect.height()].map(|v| (f64::from(v) * scale).round().max(1.0));
        self.viewport.resize(size);
        self.mouse(ui, rect, response, scale);
        self.update(input.gfx);
        response.widget_info(|| {
            let text = format!(
                "Image {} of {}",
                self.viewport.state().frame + 1,
                self.viewport.frame_count()
            );
            WidgetInfo::labeled(Role::Image, true, text)
        });

        let works = lock(&self.gpu).error().is_none();
        let image = self.on_screen.as_ref().zip(input.gfx);
        let image = image.and_then(|(o, gfx)| Some((o, gfx, o.image.as_ref()?)));
        // An image also draws the black around it.
        if image.is_none() || !works {
            ui.painter().rect_filled(rect, 0.0, theme::IMAGE);
        }
        if let Some((o, gfx, image)) = image {
            ui.painter()
                .with_clip_rect(rect)
                .add(egui_wgpu::Callback::new_paint_callback(
                    rect,
                    TilePaint {
                        gfx: Arc::clone(gfx),
                        gpu: Arc::clone(&self.gpu),
                        rect,
                        image: image.clone(),
                        image_id: o.id,
                        viewport: self.viewport.clone(),
                    },
                ));
        }
        if input.settings.annotations {
            self.annotations(ui, rect, response, scale, input.settings);
        }
        self.position_mark(ui, rect);
        self.status(ui, rect, response);
    }

    fn mouse(&mut self, ui: &Ui, rect: Rect, response: &Response, scale: f64) {
        if response.drag_started() {
            self.viewport.begin_gesture();
        }
        let drag = response.drag_delta();
        if drag != egui::Vec2::ZERO {
            if response.dragged_by(PointerButton::Primary) {
                self.apply(Command::DragWindow {
                    dx: drag.x.into(),
                    dy: drag.y.into(),
                });
            } else if response.dragged_by(PointerButton::Secondary) {
                self.apply(Command::Pan {
                    dx: f64::from(drag.x) * scale,
                    dy: f64::from(drag.y) * scale,
                });
            }
        }
        if response.drag_stopped() {
            self.viewport.end_gesture();
        }
        if response.double_clicked() {
            self.apply(Command::SetZoom(Zoom::Fit));
        }
        if response.dragged_by(PointerButton::Secondary) {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        let Some(pointer) = response.hover_pos() else {
            return;
        };
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            let anchor = (pointer - rect.min) * scale as f32;
            self.apply(Command::ZoomAbout {
                factor: zoom.into(),
                anchor: [anchor.x, anchor.y].map(f64::from),
            });
        }
        // Raw events, because egui smooths scrolling over several frames and one notch of a
        // mouse wheel must move exactly one slice.
        ui.input(|i| {
            for event in &i.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                    && !modifiers.command
                    && !modifiers.ctrl
                {
                    self.wheel -= match unit {
                        egui::MouseWheelUnit::Point => delta.y / POINTS_PER_SLICE,
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Page => delta.y * 10.0,
                    };
                }
            }
        });
        let whole = self.wheel.trunc();
        if whole != 0.0 {
            self.wheel -= whole;
            self.apply(Command::Scroll(whole as i64));
        }
    }

    fn annotations(
        &self,
        ui: &Ui,
        rect: Rect,
        response: &Response,
        scale: f64,
        settings: &Settings,
    ) {
        let Some(o) = &self.on_screen else {
            return;
        };
        let header = &o.frame.header;
        let viewport = &self.at(o.index);
        let text = annotate(
            &AnnotationLayout::default(),
            &AnnotationInput {
                header,
                viewport,
                identity: if settings.hide_identity {
                    Identity::Hide
                } else {
                    Identity::Show
                },
            },
        );
        // Small tiles show what matters most to tell images apart.
        let small = rect.width() < 300.0 || rect.height() < 240.0;
        let size = if small { 10.5 } else { 12.0 };
        let step = size + 3.0;
        let painter = ui.painter().with_clip_rect(rect);
        let inner = rect.shrink(6.0);
        let write = |lines: &[String], align: Align2| {
            let corner = align.pos_in_rect(&inner);
            for (i, line) in lines.iter().enumerate() {
                let dy = if align.y() == egui::Align::Min {
                    i as f32 * step
                } else {
                    (i + 1) as f32 * step - lines.len() as f32 * step
                };
                let at = corner + vec2(0.0, dy);
                image_text(&painter, at, align, line, size, theme::ANNOTATION);
            }
        };
        write(&text.top_left, Align2::LEFT_TOP);
        write(&text.top_right, Align2::RIGHT_TOP);
        let mut lower_left = text.bottom_left;
        let Some(view) = viewport.view() else {
            return;
        };
        // The value under the pointer comes last, so that the lines above it do not move.
        if let Some(p) = response.hover_pos() {
            let at = (p - rect.min) * scale as f32;
            let map = view.screen_to_pixel(viewport.size());
            let value = probe(&o.frame, map.apply([at.x, at.y].map(f64::from)));
            lower_left.insert(0, value.map_or(String::new(), |v| v.to_string()));
        }
        write(&lower_left, Align2::LEFT_BOTTOM);
        let mut lower_right = text.bottom_right;
        if let Some(spacing) = header.pixel_spacing
            && let Some(bar) = scale_bar(spacing, &view, f64::from(rect.width()) * scale / 4.0)
        {
            let label = if header.spacing_at_detector {
                format!("{} at the detector", bar.label)
            } else {
                bar.label
            };
            let length = (bar.pixels / scale) as f32;
            let end = pos2(inner.right(), inner.bottom() - 2.0);
            let start = end - vec2(length, 0.0);
            for (width, color) in [(3.5, Color32::BLACK), (1.2, theme::ANNOTATION)] {
                let line = Stroke::new(width, color);
                painter.line_segment([start, end], line);
                for x in [start, end] {
                    painter.line_segment([x, x - vec2(0.0, 5.0)], line);
                }
            }
            // Leaves room for the bar.
            lower_right.push(label);
            lower_right.push(String::new());
        }
        write(&lower_right, Align2::RIGHT_BOTTOM);
        if let Some(plane) = &header.geometry {
            let letters = edge_labels(plane, &view);
            let size = if small { 12.0 } else { 14.0 };
            for (text, align) in [
                (letters.left, Align2::LEFT_CENTER),
                (letters.right, Align2::RIGHT_CENTER),
                (letters.top, Align2::CENTER_TOP),
                (letters.bottom, Align2::CENTER_BOTTOM),
            ] {
                let at = align.pos_in_rect(&inner);
                image_text(&painter, at, align, text, size, theme::ANNOTATION);
            }
        }
    }

    /// The viewport as it was for the image on screen.
    fn at(&self, index: usize) -> std::borrow::Cow<'_, Viewport> {
        use std::borrow::Cow;
        if self.viewport.state().frame == index {
            return Cow::Borrowed(&self.viewport);
        }
        let mut viewport = self.viewport.clone();
        viewport.apply(Command::GoTo(index));
        Cow::Owned(viewport)
    }

    /// Where the image is in the series, along the right edge.
    fn position_mark(&self, ui: &Ui, rect: Rect) {
        let count = self.viewport.frame_count();
        if count < 2 {
            return;
        }
        let at = self.viewport.state().frame as f32 / (count - 1) as f32;
        let length = (rect.height() / count as f32).clamp(6.0, 60.0);
        let top = rect.top() + at * (rect.height() - length);
        let mark = Rect::from_min_size(pos2(rect.right() - 3.0, top), vec2(2.0, length));
        ui.painter().rect_filled(mark, 0.0, theme::ACCENT);
    }

    fn status(&mut self, ui: &mut Ui, rect: Rect, response: &Response) {
        let number = self.viewport.state().frame + 1;
        let count = self.viewport.frame_count();
        match self.state() {
            State::Shown => {}
            State::Failed(reason) => {
                let title = format!("Image {number} of {count} cannot be shown");
                theme::notice(ui, rect, &title, &reason, theme::ERROR);
                response.context_menu(|ui| {
                    if ui.button("Try again").clicked() {
                        self.retry();
                        ui.close();
                    }
                });
            }
            state => {
                let text = match state {
                    State::Stalled => "The disk does not answer",
                    _ => "Loading",
                };
                let at = rect.center_bottom() - vec2(0.0, 26.0);
                image_text(
                    &ui.painter().with_clip_rect(rect),
                    at,
                    Align2::CENTER_BOTTOM,
                    format!("{text}: image {number} of {count}"),
                    12.0,
                    theme::WARN,
                );
            }
        }
    }
}
