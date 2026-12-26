//! `--bench N`: what a frame of the viewer costs, and which part of it. Draws the real program
//! into a texture, without a window, so that the display and its waiting play no part.

use crate::adapter;
use crate::app::App;
use crate::args::Args;
use crate::gpu_info::device_descriptor;
use crate::settings;
use crate::timing::Summary;
use crate::viewer::{StudyView, ViewId};
use eframe::egui::{self, Color32, Pos2, Rect, Ui, pos2, vec2};
use eframe::egui_wgpu::{RenderState, Renderer, RendererOptions, ScreenDescriptor};
use eframe::epaint::{ClippedPrimitive, Primitive};
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_engine::{Command, Interpolation};
use viewer_library::StudySort;
use viewer_render::{memory, wgpu};

/// As the window that `--flow` uses on a screen of 1024 x 768.
const SIZE: [u32; 2] = [1000, 668];
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const LIMIT: Duration = Duration::from_secs(120);

pub fn run(args: &Args, frames: u32) -> Result<(), String> {
    let folder = match &args.library {
        Some(folder) => folder.clone(),
        None => settings::default_library()?,
    };
    let state = render_state(args)?;
    let info = state.adapter.get_info();
    println!("adapter: {} [{}]", info.name, info.backend);
    println!("{} x {} pixels, {frames} frames each", SIZE[0], SIZE[1]);
    println!("Each line: time from the start of the drawing until the adapter has finished,");
    println!("and how many times each pixel of the window is drawn on average.\n");
    let ctx = egui::Context::default();
    let mut b = Bench {
        target: target(&state.device),
        plain: renderer(&state.device, false),
        dithered: renderer(&state.device, true),
        ctx: egui::Context::default(),
        state,
        frames,
    };
    b.empty()?;

    let app = App::new(&ctx, folder, args.import.clone()).map_err(|e| e.to_string())?;
    b.program(ctx, app, !args.import.is_empty())
}

/// How fast the adapter is: milliseconds for one plain area over a window, as in [`run`].
pub fn plain_area(state: &RenderState) -> Result<f64, String> {
    let ctx = egui::Context::default();
    let mut b = Bench {
        target: target(&state.device),
        plain: renderer(&state.device, false),
        dithered: renderer(&state.device, true),
        ctx: ctx.clone(),
        state: state.clone(),
        frames: 0,
    };
    let mut times = Vec::new();
    // The first few include lazy work of the driver.
    for i in 0..8 {
        let (ms, _) = b.frame(&ctx, false, true, |ui| plain_areas(ui, 1))?;
        if i >= 3 {
            times.push(ms);
        }
    }
    Ok(Summary::of(times.into_iter()).median)
}

fn plain_areas(ui: &Ui, count: usize) {
    let area = Rect::from_min_size(Pos2::ZERO, vec2(SIZE[0] as f32, SIZE[1] as f32));
    for _ in 0..count {
        ui.painter().rect_filled(area, 0.0, Color32::DARK_GRAY);
    }
}

fn render_state(args: &Args) -> Result<RenderState, String> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = args.backends;
    let instance = wgpu::Instance::new(descriptor);
    let adapters = pollster::block_on(instance.enumerate_adapters(args.backends));
    let adapter = adapter::select(&adapters, None, args.software)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor(&adapter)))
        .map_err(|e| e.to_string())?;
    let renderer = Renderer::new(&device, FORMAT, RendererOptions::default());
    Ok(RenderState {
        adapter,
        available_adapters: adapters,
        instance,
        device,
        queue,
        target_format: FORMAT,
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
    })
}

fn renderer(device: &wgpu::Device, dithering: bool) -> Renderer {
    let options = RendererOptions {
        dithering,
        ..Default::default()
    };
    Renderer::new(device, FORMAT, options)
}

fn target(device: &wgpu::Device) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("bench"),
        size: wgpu::Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&Default::default())
}

struct Bench {
    state: RenderState,
    target: wgpu::TextureView,
    plain: Renderer,
    dithered: Renderer,
    /// For the parts without the program.
    ctx: egui::Context,
    frames: u32,
}

impl Bench {
    fn empty(&mut self) -> Result<(), String> {
        let ctx = self.ctx.clone();
        for layers in [0, 1, 4] {
            for dithering in [false, true] {
                let name = format!("{layers} plain areas over the window");
                self.measure(&ctx, &name, dithering, true, |ui| {
                    plain_areas(ui, layers);
                })?;
            }
        }
        Ok(())
    }

    fn program(&mut self, ctx: egui::Context, mut app: App, import: bool) -> Result<(), String> {
        app.set_gpu(&self.state).map_err(|e| e.to_string())?;
        let device = &self.state.device;
        let asked = (0..self.frames).map(|_| {
            let started = Instant::now();
            viewer_render::is_lost(device);
            started.elapsed().as_secs_f64() * 1e3
        });
        println!(
            "\nasking whether the device is lost, once per frame: {}",
            Summary::of(asked)
        );
        self.until(&ctx, &mut app, "the library", |a| {
            a.library_error().is_some() || (a.browser.settled() && (!import || a.report.is_some()))
        })?;
        if let Some(e) = app.library_error() {
            return Err(e.to_owned());
        }
        app.report = None;
        if !app.browser.sorted_by(StudySort::ImageCount) {
            app.browser.sort(StudySort::ImageCount);
        }
        self.until(&ctx, &mut app, "the list", |a| a.browser.settled())?;
        let study = app.browser.row(0).ok_or("the library is empty")?.id;
        app.browser.select(0, study);
        self.until(&ctx, &mut app, "the pictures", |a| {
            a.browser.preview().is_some_and(|p| !p.is_empty()) && a.pictures_ready()
        })?;
        println!();
        self.variants(&ctx, &mut app, "study list")?;

        let view = app.open(study, None).ok_or("the study did not open")?;
        for (rows, columns) in [(1, 1), (2, 2)] {
            app.set_layout(view, rows, columns);
            self.until(&ctx, &mut app, "the images", |a| {
                a.view(view).is_some_and(StudyView::settled) && a.pictures_ready()
            })?;
            println!();
            let name = format!("study {rows} x {columns}");
            self.variants(&ctx, &mut app, &name)?;
            self.images(&ctx, &mut app, view, &name)?;
            let mb = |bytes: u64| bytes as f64 / f64::from(1 << 20);
            println!(
                "{name}: {:.1} MB of graphics memory used, at most {:.0} MB",
                mb(memory::used()),
                memory::budget().map_or(f64::INFINITY, mb)
            );
        }
        Ok(())
    }

    fn variants(&mut self, ctx: &egui::Context, app: &mut App, name: &str) -> Result<(), String> {
        for dithering in [false, true] {
            self.measure(ctx, name, dithering, true, |ui| app.ui(ui))?;
        }
        self.measure(ctx, &format!("{name}, no images"), false, false, |ui| {
            app.ui(ui);
        })
    }

    fn images(
        &mut self,
        ctx: &egui::Context,
        app: &mut App,
        view: ViewId,
        name: &str,
    ) -> Result<(), String> {
        for (how, interpolation) in [
            ("nearest", Interpolation::Nearest),
            ("linear", Interpolation::Linear),
        ] {
            if let Some(view) = app.view_mut(view) {
                view.apply_to_all(&Command::SetInterpolation(interpolation));
            }
            // Something moves: the window changes with each frame.
            let name = format!("{name}, window changes, {how}");
            self.measure(ctx, &name, false, true, |ui| {
                if let Some(view) = app.view_mut(view) {
                    view.apply_to_all(&Command::DragWindow { dx: 1.0, dy: 1.0 });
                }
                app.ui(ui);
            })?;
        }
        app.settings_mut().viewer.annotations = false;
        let name = format!("{name}, no text on images");
        self.measure(ctx, &name, false, true, |ui| app.ui(ui))?;
        app.settings_mut().viewer.annotations = true;
        Ok(())
    }

    fn until(
        &mut self,
        ctx: &egui::Context,
        app: &mut App,
        what: &str,
        done: impl Fn(&App) -> bool,
    ) -> Result<(), String> {
        let started = Instant::now();
        while !done(app) {
            if started.elapsed() > LIMIT {
                return Err(format!("waited too long for {what}"));
            }
            app.logic(ctx);
            self.frame(ctx, false, true, |ui| app.ui(ui))?;
            std::thread::sleep(Duration::from_millis(3));
        }
        Ok(())
    }

    fn measure(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        dithering: bool,
        images: bool,
        mut draw: impl FnMut(&mut Ui),
    ) -> Result<(), String> {
        let mut times = Vec::new();
        let mut layers = 0.0;
        // The first few include lazy work of the driver.
        for i in 0..self.frames + 3 {
            let (ms, l) = self.frame(ctx, dithering, images, &mut draw)?;
            if i >= 3 {
                times.push(ms);
            }
            layers = l;
        }
        let summary = Summary::of(times.into_iter());
        let dither = if dithering { ", dithered" } else { "" };
        println!(
            "{:<52} {layers:>5.2} x  {summary}",
            format!("{name}{dither}")
        );
        Ok(())
    }

    /// Milliseconds of the adapter, and pixels drawn per pixel of the window.
    fn frame(
        &mut self,
        ctx: &egui::Context,
        dithering: bool,
        images: bool,
        mut draw: impl FnMut(&mut Ui),
    ) -> Result<(f64, f64), String> {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(SIZE[0] as f32, SIZE[1] as f32));
        let input = egui::RawInput {
            screen_rect: Some(area),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| draw(ui));
        let (device, queue) = (&self.state.device, &self.state.queue);
        let mut shapes = ctx.tessellate(output.shapes, 1.0);
        if !images {
            shapes.retain(|s| matches!(s.primitive, Primitive::Mesh(_)));
        }
        let layers = shapes.iter().map(drawn_area).sum::<f64>() / f64::from(area.area());
        // Both know all textures, so that they can take turns.
        for r in [&mut self.plain, &mut self.dithered] {
            for (id, deltas) in &output.textures_delta.set {
                for delta in deltas {
                    r.update_texture(device, queue, *id, delta);
                }
            }
        }
        // They have them now. In a debug build egui ends the program when some are left.
        output.textures_delta.set.clear();
        let renderer = if dithering {
            &mut self.dithered
        } else {
            &mut self.plain
        };
        let screen = ScreenDescriptor {
            size_in_pixels: SIZE,
            pixels_per_point: 1.0,
        };
        let started = Instant::now();
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut buffers = renderer.update_buffers(device, queue, &mut encoder, &shapes, &screen);
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            })
            .forget_lifetime();
        renderer.render(&mut pass, &shapes, &screen);
        drop(pass);
        buffers.push(encoder.finish());
        queue.submit(buffers);
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| e.to_string())?;
        let ms = started.elapsed().as_secs_f64() * 1e3;
        for id in std::mem::take(&mut output.textures_delta.free) {
            self.plain.free_texture(&id);
            self.dithered.free_texture(&id);
        }
        Ok((ms, layers))
    }
}

/// Pixels that a shape makes the adapter draw.
fn drawn_area(shape: &ClippedPrimitive) -> f64 {
    let clip = shape.clip_rect;
    match &shape.primitive {
        Primitive::Clear(area) => f64::from(area.intersect(clip).area().max(0.0)),
        Primitive::Callback(c) => f64::from(c.rect.intersect(clip).area().max(0.0)),
        Primitive::Mesh(mesh) => {
            let at = |i: &u32| mesh.vertices[*i as usize].pos;
            let (triangles, _) = mesh.indices.as_chunks::<3>();
            triangles
                .iter()
                .map(|t| clipped_area(t.each_ref().map(at), clip))
                .sum()
        }
    }
}

/// Area of a triangle within a rectangle: cuts at the four sides, one after the other.
fn clipped_area(triangle: [Pos2; 3], clip: Rect) -> f64 {
    let mut points = triangle.to_vec();
    for (x, limit, sign) in [
        (true, clip.min.x, 1.0),
        (true, clip.max.x, -1.0),
        (false, clip.min.y, 1.0),
        (false, clip.max.y, -1.0),
    ] {
        let inside = |p: &Pos2| ((if x { p.x } else { p.y }) - limit) * sign;
        let mut cut = Vec::with_capacity(points.len() + 1);
        for (i, a) in points.iter().enumerate() {
            let b = &points[(i + 1) % points.len()];
            let (da, db) = (inside(a), inside(b));
            if da >= 0.0 {
                cut.push(*a);
            }
            if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                let t = da / (da - db);
                cut.push(pos2(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t));
            }
        }
        points = cut;
        if points.is_empty() {
            return 0.0;
        }
    }
    let cross = |i: usize| {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        f64::from(a.x) * f64::from(b.y) - f64::from(b.x) * f64::from(a.y)
    };
    ((0..points.len()).map(cross).sum::<f64>() / 2.0).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_of_a_cut_triangle() {
        let t = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(0.0, 10.0)];
        let clip = |x0, y0, x1, y1| Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        assert_eq!(clipped_area(t, clip(-5.0, -5.0, 20.0, 20.0)), 50.0);
        assert_eq!(clipped_area(t, clip(0.0, 0.0, 5.0, 5.0)), 25.0);
        assert_eq!(clipped_area(t, clip(5.0, 0.0, 20.0, 20.0)), 12.5);
        assert_eq!(clipped_area(t, clip(11.0, 11.0, 20.0, 20.0)), 0.0);
    }
}
