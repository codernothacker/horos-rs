//! Tiles on a real adapter. Without one the tests are skipped with a notice.

use super::cell::{Cell, Images, overlay_scale};
use super::gpu::{Above, Gfx, OVERLAY, display, without_gaps};
use super::made::Recipe;
use super::tile::State;
use crate::gpu_info::device_descriptor;
use eframe::egui;
use eframe::egui_wgpu::{RenderState, Renderer, RendererOptions};
use std::path::PathBuf;
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use viewer_engine::{
    CancelToken, Command, Focus, FrameHeader, FrameLoader, FrameSource, ImageInfo, LoadError,
    LoadedFrame, LoaderConfig, Overlay, Series, Viewport, Zoom, color_table,
};
use viewer_render::{Clut, headless, memory, reference, wgpu};
use viewer_types::{Frame, FrameRef, Pixels, VoiFunction, Window};

struct Gpu {
    gfx: Arc<Gfx>,
    state: RenderState,
    _alone: MutexGuard<'static, ()>,
}

fn gpu() -> Option<Gpu> {
    let alone = crate::testing::GPU
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    let instance = wgpu::Instance::new(descriptor);
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let Some(adapter) = adapters.first().cloned() else {
        eprintln!("notice: no graphics adapter, the test is skipped");
        return None;
    };
    let request = adapter.request_device(&device_descriptor(&adapter));
    let (device, queue) = pollster::block_on(request).unwrap();
    let target_format = wgpu::TextureFormat::Rgba8Unorm;
    let renderer = Renderer::new(&device, target_format, RendererOptions::default());
    let state = RenderState {
        adapter,
        available_adapters: adapters,
        instance,
        device,
        queue,
        target_format,
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
    };
    let gfx = Gfx::new(&state, &egui::Context::default()).unwrap();
    Some(Gpu {
        gfx: Arc::new(gfx),
        state,
        _alone: alone,
    })
}

fn frame(number: u32) -> LoadedFrame {
    let (width, height) = (40, 30);
    let value = |i: u32| ((i % width) * 20 + (i / width) * 7 + number) as f32;
    let frame = Frame {
        width,
        height,
        pixels: Pixels::Gray((0..width * height).map(value).collect()),
        inverted: number % 2 == 1,
        geometry: None,
        pixel_spacing: None,
        default_window: Some(Window {
            center: 500.0,
            width: 900.0,
        }),
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    let mut loaded = LoadedFrame::new(frame, Arc::new(FrameHeader::default()));
    // A frame one pixel wide that begins left of the image.
    let mask = (0..20 * 12_u32).map(|i| {
        let (x, y) = (i % 20, i / 20);
        u8::from(x == 0 || y == 0 || x == 19 || y == 11 || x == y)
    });
    loaded.overlays.push(Overlay {
        group: 0x6000,
        label: None,
        description: None,
        is_roi: false,
        width: 20,
        height: 12,
        origin_column: -3,
        origin_row: 9,
        mask: mask.collect(),
    });
    loaded
}

struct Made;

impl FrameSource for Made {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        Ok(self
            .decode(frame, &CancelToken::default())?
            .header
            .as_ref()
            .clone())
    }

    fn decode(&self, at: &FrameRef, _: &CancelToken) -> Result<LoadedFrame, LoadError> {
        Ok(frame(at.frame))
    }
}

fn series(count: u32) -> (FrameLoader, Series) {
    let loader = FrameLoader::new(Arc::new(Made), LoaderConfig::default(), || {}).unwrap();
    let frames = (0..count).map(|frame| FrameRef {
        path: PathBuf::from("made-up"),
        frame,
    });
    let series = loader.open(frames.collect());
    series.set_focus(Focus {
        count: count as usize,
        ..Focus::frame(0)
    });
    let started = Instant::now();
    while (0..count as usize).any(|i| series.get(i).ready().is_none()) {
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(2));
    }
    (loader, series)
}

/// Runs something with a place to draw.
fn with_ui(mut act: impl FnMut(&egui::Ui)) {
    egui::__run_test_ui(|ui| act(ui));
}

fn from(series: &Series) -> Images<'_> {
    Images {
        series,
        mask: None,
        phase: 0,
    }
}

#[test]
fn tables_and_overlays_equal_the_reference() {
    let Some(gpu) = gpu() else { return };
    let size = [97, 81];
    for (number, zoom, table) in [
        (0, 0.4, "Jet"),
        (1, 1.0, "Inverse Red"),
        (0, 3.7, "Viridis"),
        (1, 0.13, "Hue1"),
    ] {
        let loaded = Arc::new(frame(number));
        let mut viewport = Viewport::new(1, size.map(f64::from));
        viewport.set_image(ImageInfo::of(&loaded));
        for command in [
            Command::SetZoom(Zoom::Scale(zoom)),
            Command::FlipHorizontal,
            Command::Rotate(0.4),
            Command::Pan { dx: 5.0, dy: -3.0 },
            Command::ToggleInvert,
        ] {
            assert!(viewport.apply(command));
        }
        let reduce = overlay_scale(&viewport);
        assert_eq!(
            reduce,
            if zoom < 0.2 {
                8
            } else if zoom < 1.0 {
                4
            } else {
                1
            }
        );
        let image = gpu
            .gfx
            .upload(&loaded, (0, 0))
            .result()
            .unwrap()
            .unwrap()
            .unwrap();
        let over = gpu.gfx.upload_overlay(&loaded, reduce);
        let over = over.result().unwrap().unwrap().unwrap();
        let colors = gpu.gfx.table(color_table(table).unwrap());
        let params = display(
            &viewport,
            &image,
            Some(&colors),
            Some(Above::Lines(&over, reduce)),
        );
        let (device, queue) = (&gpu.state.device, &gpu.state.queue);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let drawn = headless::render(device, queue, &params.unwrap(), size, format).unwrap();

        let frame = without_gaps(&loaded);
        let colors = Clut(*color_table(table).unwrap());
        let over = loaded.overlay_image(reduce, OVERLAY).unwrap();
        let params = display(
            &viewport,
            &frame,
            Some(&colors),
            Some(Above::Lines(&over, reduce)),
        );
        let wanted = reference::render(&params.unwrap(), size).unwrap();
        let (drawn, _) = drawn.as_chunks::<4>();
        assert_eq!(drawn.len(), wanted.len());
        let mut overlay_pixels = 0;
        for (i, (d, w)) in drawn.iter().zip(&wanted).enumerate() {
            for c in 0..3 {
                let w = (w[c] * 255.0).round() as u8;
                assert!(d[c].abs_diff(w) <= 1, "{table} {i}: {d:?} {w:?}");
            }
            overlay_pixels += usize::from(d[..3] == OVERLAY);
        }
        assert!(overlay_pixels > 0 || zoom < 1.0, "{table}");
    }
}

#[test]
fn a_lost_device_is_no_error_of_an_image() {
    let Some(gpu) = gpu() else { return };
    let (_loader, series) = series(2);
    let mut cell = Cell::default();
    with_ui(|ui| {
        cell.update(
            &from(&series),
            0,
            &Recipe::default(),
            Some(&gpu.gfx),
            false,
            ui,
        )
    });
    assert_eq!(
        cell.state(&series, (0, 0), &Recipe::default()),
        State::Shown
    );
    assert!(!gpu.gfx.is_lost());
    gpu.state.device.destroy();
    let _ = gpu.state.device.poll(wgpu::PollType::Poll);
    with_ui(|ui| {
        cell.update(
            &from(&series),
            1,
            &Recipe::default(),
            Some(&gpu.gfx),
            false,
            ui,
        )
    });
    assert!(gpu.gfx.is_lost());
    // Nothing to try again: the program starts anew.
    assert_eq!(
        cell.state(&series, (1, 0), &Recipe::default()),
        State::Loading
    );
    // No more uploads, which would only fail again.
    let more = gpu.gfx.upload(series.get(0).ready().unwrap(), (0, 0));
    assert!(more.result().is_none());
}

#[test]
fn hidden_images_make_room_for_visible_ones() {
    let Some(gpu) = gpu() else { return };
    let (_loader, series) = series(6);
    let gfx = Some(&gpu.gfx);
    let mut cells: Vec<Cell> = (0..4).map(|_| Cell::default()).collect();
    let before = memory::used();
    with_ui(|ui| cells[0].update(&from(&series), 0, &Recipe::default(), gfx, false, ui));
    let one = memory::used() - before;
    assert!(one > 0);
    // Room for two images.
    memory::set_budget(Some(before + 2 * one + one / 2));
    let update = |cells: &mut [Cell], wanted: [usize; 4]| {
        with_ui(|ui| {
            for (cell, i) in cells.iter_mut().zip(wanted) {
                cell.update(&from(&series), i, &Recipe::default(), gfx, false, ui);
            }
        });
        let states = cells.iter().zip(wanted);
        states
            .map(|(c, i)| c.state(&series, (i, 0), &Recipe::default()))
            .collect::<Vec<_>>()
    };
    let full = || State::Failed("Not enough graphics memory".into());
    let (shown, wanted) = (|| State::Shown, [0, 1, 2, 3]);
    let states = update(&mut cells, wanted);
    assert_eq!(states, [shown(), shown(), full(), full()]);
    // Another image in a full tile takes the room of the old one.
    let wanted = [4, 1, 2, 3];
    let states = update(&mut cells, wanted);
    assert_eq!(states, [shown(), shown(), full(), full()]);
    // A tile that is hidden gives its room back, and one that waits takes it by itself.
    cells[1].clear();
    with_ui(|ui| cells[2].update(&from(&series), 2, &Recipe::default(), gfx, false, ui));
    assert_eq!(cells[2].state(&series, (2, 0), &Recipe::default()), shown());
    memory::set_budget(None);
    with_ui(|ui| cells[3].update(&from(&series), 3, &Recipe::default(), gfx, false, ui));
    assert_eq!(cells[3].state(&series, (3, 0), &Recipe::default()), shown());
    for cell in &mut cells {
        cell.clear();
    }
}
