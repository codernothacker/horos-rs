//! One viewport: what it shows, how the mouse changes it, and the paint callback.

use crate::prototype::synthetic::FIELD;
use crate::timing::FrameTimes;
use eframe::egui::{self, Color32, PointerButton, Rect, Sense};
use eframe::egui_wgpu::{self, CallbackResources, ScreenDescriptor};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use viewer_render::wgpu;
use viewer_render::{
    Affine2, DisplayParams, GpuClut, GpuVolume, Interpolation, Layer, Overlay, RenderError,
    Renderer, ReslicePlane, ResliceTarget, Reslicer, Slab, SlabMode, ViewSlot, ViewTransform,
};
use viewer_types::slab::Samples;
use viewer_types::{PlaneGeometry, Vec3, VoiFunction, Window};

/// Reslice output, pixels per side.
const PIXELS: u32 = 512;
/// Scroll distance, in points, that counts as one wheel step on a trackpad.
const POINTS_PER_SLICE: f32 = 12.0;

/// A panicking thread must not take the other windows with it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// GPU objects shared by every viewport and window.
pub struct Scene {
    pub renderer: Renderer,
    pub reslicer: Reslicer,
    pub ct: GpuVolume,
    pub pet: GpuVolume,
    pub hot: GpuClut,
}

/// GPU objects of one viewport, touched only while painting.
struct PaneGpu {
    slot: ViewSlot,
    ct: ResliceTarget,
    pet: ResliceTarget,
    resliced: Option<(ReslicePlane, Slab)>,
    error: Option<RenderError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Axial,
    Coronal,
    Oblique,
}

impl Orientation {
    fn directions(self) -> (Vec3, Vec3) {
        match self {
            Self::Axial => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            Self::Coronal => ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
            Self::Oblique => ([0.8, 0.6, 0.0], [0.0, 0.0, -1.0]),
        }
    }
}

pub struct Pane {
    pub title: &'static str,
    /// Set when the user wants the pane back in the dock.
    pub dock_requested: bool,
    pub times: FrameTimes,
    /// Frames drawn since the start.
    pub frames: u64,
    orientation: Orientation,
    /// Signed distance of the plane from the volume's centre, mm.
    offset: f64,
    slice_step: f64,
    window: Window,
    slab: Slab,
    fusion: bool,
    invert: bool,
    view: Option<(ViewTransform, [f64; 2])>,
    wheel: f32,
    gpu: Arc<Mutex<PaneGpu>>,
    scene: Arc<Scene>,
}

impl Pane {
    pub fn new(
        title: &'static str,
        orientation: Orientation,
        slab: Slab,
        fusion: bool,
        slice_step: f64,
        scene: &Arc<Scene>,
        device: &wgpu::Device,
    ) -> Result<Self, RenderError> {
        Ok(Self {
            title,
            dock_requested: false,
            times: FrameTimes::default(),
            frames: 0,
            orientation,
            offset: 0.0,
            slice_step,
            window: Window {
                center: 40.0,
                width: 400.0,
            },
            slab,
            fusion,
            invert: false,
            view: None,
            wheel: 0.0,
            gpu: Arc::new(Mutex::new(PaneGpu {
                slot: scene.renderer.new_slot(device),
                ct: ResliceTarget::new(device, [PIXELS; 2])?,
                pet: ResliceTarget::new(device, [PIXELS; 2])?,
                resliced: None,
                error: None,
            })),
            scene: scene.clone(),
        })
    }

    fn plane(&self) -> ReslicePlane {
        let (row_dir, col_dir) = self.orientation.directions();
        let spacing = FIELD / f64::from(PIXELS);
        let half = (f64::from(PIXELS) - 1.0) / 2.0 * spacing;
        let mut geometry = PlaneGeometry {
            origin: [0.0; 3],
            row_dir,
            col_dir,
            col_spacing: spacing,
            row_spacing: spacing,
        };
        let normal = geometry.normal();
        geometry.origin =
            std::array::from_fn(|i| normal[i] * self.offset - (row_dir[i] + col_dir[i]) * half);
        ReslicePlane {
            geometry,
            size: [PIXELS; 2],
        }
    }

    pub fn scroll(&mut self, slices: f64) {
        let limit = FIELD / 2.0;
        self.offset = (self.offset + slices * self.slice_step).clamp(-limit, limit);
    }

    /// Something different every frame, for benchmarks: a window drag plus scrolling.
    pub fn animate(&mut self) {
        let t = self.frames as f64;
        self.window.center = 40.0 + 200.0 * (t * 0.05).sin();
        self.offset = 60.0 * (t * 0.02).sin();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.times.tick();
        self.frames += 1;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.fusion, "Fusion");
            ui.checkbox(&mut self.invert, "Invert");
            for (label, mode) in [
                ("Mean", SlabMode::Mean),
                ("MIP", SlabMode::Max),
                ("MinIP", SlabMode::Min),
            ] {
                ui.selectable_value(&mut self.slab.mode, mode, label);
            }
            let slab = egui::Slider::new(&mut self.slab.thickness, 0.0..=60.0).text("mm slab");
            if ui.add(slab).changed() {
                self.slab.samples =
                    Samples::Even((self.slab.thickness / self.slice_step).ceil() as u32 + 1);
            }
            if let Some((view, _)) = &mut self.view {
                if ui.button("Rotate").clicked() {
                    view.rotation += std::f64::consts::FRAC_PI_2;
                }
                if ui.button("Flip").clicked() {
                    view.flip_h ^= true;
                }
            }
        });

        let scale = f64::from(ui.ctx().pixels_per_point());
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let viewport = [rect.width(), rect.height()].map(|v| (f64::from(v) * scale).max(1.0));
        let image = [PIXELS; 2];
        let fit = ViewTransform::fit(image, 1.0, viewport);
        let mut view = match self.view {
            Some((view, old)) if old == viewport => view,
            // Resized, or moved to a monitor with another scale: keep the same framing.
            Some((mut view, old)) => {
                view.zoom *= fit.zoom / ViewTransform::fit(image, 1.0, old).zoom;
                view
            }
            None => fit,
        };
        self.mouse(ui, &response, rect, scale, viewport, &mut view);
        self.view = Some((view, viewport));

        let plane = self.plane();
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            PaneCallback {
                scene: self.scene.clone(),
                gpu: self.gpu.clone(),
                rect,
                plane,
                slab: self.slab,
                window: self.window,
                invert: self.invert,
                fusion: self.fusion,
                view,
            },
        ));
        self.overlay_text(ui, &response, rect, scale, viewport, &view, &plane);
    }

    fn mouse(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
        scale: f64,
        viewport: [f64; 2],
        view: &mut ViewTransform,
    ) {
        let drag = response.drag_delta();
        if response.dragged_by(PointerButton::Primary) {
            // Proportional to the width, so SUV-sized windows are as easy to set as CT ones.
            let speed = (self.window.width / 300.0).max(0.001);
            self.window.width = (self.window.width + f64::from(drag.x) * speed).max(0.0);
            self.window.center += f64::from(drag.y) * speed;
        }
        if response.dragged_by(PointerButton::Secondary) {
            view.pan([drag.x, drag.y].map(|v| f64::from(v) * scale));
        }
        if response.double_clicked() {
            view.refit([PIXELS; 2], viewport);
        }
        let Some(pointer) = response.hover_pos() else {
            return;
        };
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            let anchor = (pointer - rect.min) * scale as f32;
            let zoom = (view.zoom * f64::from(zoom)).clamp(0.01, 200.0) / view.zoom;
            view.zoom_about(zoom, [anchor.x, anchor.y].map(f64::from), viewport);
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
        self.wheel -= whole;
        self.scroll(whole.into());
    }

    #[expect(clippy::too_many_arguments)]
    fn overlay_text(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
        scale: f64,
        viewport: [f64; 2],
        view: &ViewTransform,
        plane: &ReslicePlane,
    ) {
        let mut text = format!(
            "Synthetic data, not for diagnosis\nWL {:.1}  WW {:.1}\nOffset {:.2} mm\nScale {scale:.2}  Zoom {:.2}",
            self.window.center, self.window.width, self.offset, view.zoom
        );
        if let Some(latest) = self.times.latest() {
            let s = self.times.summary();
            text += &format!(
                "\nFrame {latest:.1} ms, median {:.1}, p95 {:.1}",
                s.median, s.p95
            );
        }
        if let Some(p) = response.hover_pos() {
            let at = (p - rect.min) * scale as f32;
            let [col, row] = view
                .screen_to_pixel(viewport)
                .apply([at.x, at.y].map(f64::from));
            let [x, y, z] = plane.geometry.pixel_to_patient(col, row);
            text += &format!("\nPixel {col:.1}, {row:.1}\nLPS {x:.1}, {y:.1}, {z:.1} mm");
        }
        if let Some(e) = &lock(&self.gpu).error {
            text += &format!("\n{e}");
        }
        ui.painter().with_clip_rect(rect).text(
            rect.min + egui::vec2(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            text,
            egui::FontId::monospace(12.0),
            Color32::from_rgb(255, 220, 120),
        );
    }
}

struct PaneCallback {
    scene: Arc<Scene>,
    gpu: Arc<Mutex<PaneGpu>>,
    rect: Rect,
    plane: ReslicePlane,
    slab: Slab,
    window: Window,
    invert: bool,
    fusion: bool,
    view: ViewTransform,
}

impl PaneCallback {
    fn encode(
        &self,
        gpu: &mut PaneGpu,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
    ) -> Result<(), RenderError> {
        // Slices are resampled only when the plane moves; a window drag skips this. The work
        // is submitted here rather than through egui's encoder, because eframe throws that
        // encoder away when the window's surface is not available (first frames, occlusion),
        // and the slice would then be marked as done without ever being drawn.
        if gpu.resliced != Some((self.plane, self.slab)) {
            let mut encoder = device.create_command_encoder(&Default::default());
            for (volume, target, outside) in [
                (&self.scene.ct, &gpu.ct, -1000.0),
                (&self.scene.pet, &gpu.pet, 0.0),
            ] {
                self.scene.reslicer.encode(
                    device,
                    queue,
                    &mut encoder,
                    volume,
                    &self.plane,
                    &self.slab,
                    outside,
                    target,
                )?;
            }
            queue.submit([encoder.finish()]);
            gpu.resliced = Some((self.plane, self.slab));
        }
        let layer = |image, window, voi, clut: Option<_>| Layer {
            image,
            window,
            voi,
            invert: self.invert && clut.is_none(),
            clut,
            interpolation: Interpolation::Linear,
        };
        let suv = Window {
            center: 3.0,
            width: 6.0,
        };
        let params = DisplayParams {
            base: layer(gpu.ct.image(), self.window, VoiFunction::Linear, None),
            overlay: self.fusion.then(|| Overlay {
                layer: layer(
                    gpu.pet.image(),
                    suv,
                    VoiFunction::LinearExact,
                    Some(&self.scene.hot),
                ),
                pixel_from_base: Affine2::IDENTITY,
                opacity: 0.7,
            }),
            view: self.view,
            background: [0.0; 3],
        };
        // The same rounding egui applies when it sets the viewport for `paint`.
        let px = egui::PaintCallbackInfo {
            viewport: self.rect,
            clip_rect: self.rect,
            pixels_per_point: screen.pixels_per_point,
            screen_size_px: screen.size_in_pixels,
        }
        .viewport_in_pixels();
        self.scene.renderer.prepare(
            device,
            queue,
            &mut gpu.slot,
            &params,
            [px.left_px as f32, px.top_px as f32],
            [px.width_px, px.height_px].map(f64::from),
        )
    }
}

impl egui_wgpu::CallbackTrait for PaneCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        _: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let mut gpu = lock(&self.gpu);
        gpu.error = self.encode(&mut gpu, device, queue, screen).err();
        Vec::new()
    }

    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _: &CallbackResources,
    ) {
        let gpu = lock(&self.gpu);
        // After an error the slot still holds the previous frame, which must not be shown
        // as if it were current.
        if gpu.error.is_none() {
            self.scene.renderer.draw(pass, &gpu.slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prototype::synthetic;
    use egui_wgpu::CallbackTrait;
    use viewer_render::{Clut, ScalarFormat, headless};

    /// eframe drops its encoder when a window has no surface to draw to. The slice must
    /// still be there on the next frame.
    #[test]
    fn slice_survives_a_dropped_frame() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            assert!(
                std::env::var_os("VIEWER_REQUIRE_GPU").is_none_or(|v| v != "1"),
                "VIEWER_REQUIRE_GPU=1, but there is no wgpu adapter"
            );
            eprintln!("SKIPPED: no wgpu adapter on this machine");
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let upload = |v| GpuVolume::upload(&device, &queue, &v, ScalarFormat::R32Float).unwrap();
        let scene = Arc::new(Scene {
            renderer: Renderer::new(&device, &queue, wgpu::TextureFormat::Bgra8Unorm).unwrap(),
            reslicer: Reslicer::new(&device).unwrap(),
            ct: upload(synthetic::ct(32)),
            pet: upload(synthetic::pet(16)),
            hot: GpuClut::upload(&device, &queue, &Clut::hot()),
        });
        let pane = Pane::new(
            "t",
            Orientation::Axial,
            Slab::THIN,
            true,
            1.0,
            &scene,
            &device,
        );
        let pane = pane.unwrap();
        let size = [64.0, 64.0];
        let callback = PaneCallback {
            scene: scene.clone(),
            gpu: pane.gpu.clone(),
            rect: Rect::from_min_size(egui::Pos2::ZERO, size.into()),
            plane: pane.plane(),
            slab: pane.slab,
            window: pane.window,
            invert: false,
            fusion: true,
            view: ViewTransform::fit([PIXELS; 2], 1.0, size.map(f64::from)),
        };
        let screen = ScreenDescriptor {
            size_in_pixels: [64, 64],
            pixels_per_point: 1.0,
        };
        let mut dropped = device.create_command_encoder(&Default::default());
        let resources = &mut CallbackResources::default();
        callback.prepare(&device, &queue, &screen, &mut dropped, resources);
        drop(dropped);

        let gpu = lock(&pane.gpu);
        assert_eq!(gpu.error, None);
        let texels = headless::read_texture(&device, &queue, gpu.ct.texture()).unwrap();
        let values = headless::floats(&texels);
        assert_eq!(values[0], -1000.0, "air in the corner");
        let middle = values[values.len() / 2 + PIXELS as usize / 2];
        assert!(
            (middle - 40.0).abs() < 20.0,
            "tissue in the middle: {middle}"
        );
    }
}
