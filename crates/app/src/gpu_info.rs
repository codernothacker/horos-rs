//! `--gpu-info`: what the GPU stack offers and whether it renders correctly.

use crate::args::Args;
use crate::prototype::synthetic;
use crate::timing::Summary;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viewer_render::wgpu::{self, Features, TextureFormat, TextureUsages};
use viewer_render::{
    DisplayParams, GpuImage, GpuVolume, Interpolation, Layer, RenderError, Renderer, ReslicePlane,
    ResliceTarget, Reslicer, ScalarFormat, Slab, SlabMode, Support, UploadOptions, ViewTransform,
    headless,
};
use viewer_types::slab::Samples;
use viewer_types::{Frame, Pixels, PlaneGeometry, VoiFunction, Window};

/// Limits the app asks for: wgpu's defaults, raised to the adapter's texture sizes and
/// lowered wherever the adapter offers less.
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let available = adapter.limits();
    wgpu::DeviceDescriptor {
        label: Some("viewer"),
        // Tells the work for a picture from the time that it waited.
        required_features: adapter.features() & Features::TIMESTAMP_QUERY,
        required_limits: wgpu::Limits::default()
            .using_resolution(available.clone())
            .or_worse_values_from(&available),
        ..Default::default()
    }
}

/// Software adapters: WARP, lavapipe, SwiftShader.
pub fn is_software(adapter: &wgpu::Adapter) -> bool {
    crate::adapter::in_use(&adapter.get_info()).software()
}

pub fn report(args: &Args) -> Result<(), String> {
    println!(
        "viewer-app {} on {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = args.backends;
    println!("backends asked for: {:?}", args.backends);
    let instance = wgpu::Instance::new(descriptor);
    let found = pollster::block_on(instance.enumerate_adapters(args.backends));
    let adapters: Vec<_> = found
        .into_iter()
        .filter(|a| !args.software || is_software(a))
        .collect();
    if adapters.is_empty() {
        return Err("no matching adapter".into());
    }
    for force_fallback_adapter in [false, true] {
        let choice = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter,
            ..Default::default()
        }));
        let name = choice.map_or_else(
            |e| format!("none ({e})"),
            |a| format!("{} [{}]", a.get_info().name, a.get_info().backend),
        );
        let label = if force_fallback_adapter {
            "fallback"
        } else {
            "default"
        };
        println!("{label} adapter: {name}");
    }
    let mut failures = 0;
    for (i, adapter) in adapters.iter().enumerate() {
        println!();
        describe(i, adapter);
        if let Err(e) = exercise(adapter) {
            failures += 1;
            println!("  FAILED: {e}");
        }
    }
    match failures {
        0 => Ok(()),
        n => Err(format!("{n} of {} adapters failed", adapters.len())),
    }
}

/// `--gpu-threads`: one thread keeps the device for three seconds, as a slow call of the driver
/// does, while another one draws and a third one asks whether the device is there. All of them
/// have to go on afterwards. `original`: with the limit of wgpu, where they panic.
pub fn threads(args: &Args, original: bool) -> Result<(), String> {
    if original {
        wgpu::hal::patient::set_limit(Duration::from_secs(1));
    }
    const LONG: Duration = Duration::from_secs(3);
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = args.backends;
    let instance = wgpu::Instance::new(descriptor);
    let found = pollster::block_on(instance.enumerate_adapters(args.backends));
    let adapter = found.into_iter().find(|a| !args.software || is_software(a));
    let adapter = adapter.ok_or("no matching adapter")?;
    let info = adapter.get_info();
    println!("{} [{}]", info.name, info.backend);
    let gpu = pollster::block_on(adapter.request_device(&device_descriptor(&adapter)));
    let (device, queue) = gpu.map_err(|e| e.to_string())?;
    let done = AtomicBool::new(false);
    let started = Instant::now();
    let failed = || "a thread ended".to_owned();
    std::thread::scope(|scope| {
        let long = scope.spawn(|| {
            let mut held = false;
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(500));
                held = viewer_render::occupy(&device, LONG);
            }
            done.store(true, Ordering::Release);
            held
        });
        let asking = scope.spawn(|| {
            let mut longest = Duration::ZERO;
            while !done.load(Ordering::Acquire) {
                let began = Instant::now();
                if viewer_render::is_lost(&device) {
                    return Err("the device is lost".to_owned());
                }
                longest = longest.max(began.elapsed());
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(longest)
        });
        let drawing = scope.spawn(|| {
            let (mut longest, mut pictures) = (Duration::ZERO, 0);
            while !done.load(Ordering::Acquire) {
                let began = Instant::now();
                time_display(&device, &queue).map_err(|e| e.to_string())?;
                longest = longest.max(began.elapsed());
                pictures += 1;
            }
            Ok::<_, String>((longest, pictures))
        });
        let held = long.join().map_err(|_| failed())?;
        let asked = asking.join().map_err(|_| failed())??;
        let (drawn, rounds) = drawing.join().map_err(|_| failed())??;
        println!("kept for {LONG:?}, three times: {held}");
        println!("longest question {asked:.1?}, longest of {rounds} rounds of drawing {drawn:.1?}");
        println!("all threads went on; {:.1?}", started.elapsed());
        Ok(())
    })
}

fn describe(index: usize, adapter: &wgpu::Adapter) {
    let info = adapter.get_info();
    let limits = adapter.limits();
    let features = adapter.features();
    println!("adapter {index}: {}", info.name);
    println!("  backend {}, type {:?}", info.backend, info.device_type);
    println!("  vendor {:#06x}, device {:#06x}", info.vendor, info.device);
    println!("  driver {:?} {:?}", info.driver, info.driver_info);
    println!(
        "  max texture: 2D {}, 3D {}, layers {}; max buffer {} MiB",
        limits.max_texture_dimension_2d,
        limits.max_texture_dimension_3d,
        limits.max_texture_array_layers,
        limits.max_buffer_size >> 20
    );
    for (name, feature) in [
        ("FLOAT32_FILTERABLE", Features::FLOAT32_FILTERABLE),
        ("TIMESTAMP_QUERY", Features::TIMESTAMP_QUERY),
        (
            "TEXTURE_FORMAT_16BIT_NORM",
            Features::TEXTURE_FORMAT_16BIT_NORM,
        ),
        ("SHADER_F16", Features::SHADER_F16),
    ] {
        println!(
            "  {name}: {}",
            if features.contains(feature) {
                "yes"
            } else {
                "no"
            }
        );
    }
    for format in [TextureFormat::R32Float, TextureFormat::R32Uint] {
        let usages = adapter.get_texture_format_features(format).allowed_usages;
        println!(
            "  {format:?}: sampled {}, render target {}",
            usages.contains(TextureUsages::TEXTURE_BINDING),
            usages.contains(TextureUsages::RENDER_ATTACHMENT)
        );
    }
    let support = Support::of(adapter);
    let show =
        |part: Result<String, RenderError>| part.unwrap_or_else(|e| format!("not supported ({e})"));
    println!(
        "  2D display: {}",
        show(support.display.map(|()| "yes".into()))
    );
    println!(
        "  reslicing: {}",
        show(support.reslice.map(|f| format!("yes, to {f:?}")))
    );
    println!(
        "  downlevel compliant: {}",
        adapter.get_downlevel_capabilities().is_webgpu_compliant()
    );
}

fn exercise(adapter: &wgpu::Adapter) -> Result<(), String> {
    let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor(adapter)))
        .map_err(|e| format!("cannot create a device: {e}"))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let outcome = check_and_time(&device, &queue);
    if let Some(e) = pollster::block_on(scope.pop()) {
        return Err(e.to_string());
    }
    outcome.map_err(|e| e.to_string())?
}

fn check_and_time(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<Result<(), String>, RenderError> {
    let check = headless::self_check(device, queue);
    println!(
        "  self-check: {}",
        if check.passed() { "PASS" } else { "FAIL" }
    );
    for line in check.to_string().lines() {
        println!("    {line}");
    }
    match time_reslices(device, queue) {
        Err(e @ RenderError::Unsupported { .. }) => println!("  reslice: not supported ({e})"),
        other => other?,
    }
    time_display(device, queue)?;
    Ok(if check.passed() {
        Ok(())
    } else {
        Err("rendering differs from the CPU reference".into())
    })
}

/// Submit-to-idle times, so they include driver overhead as well as GPU work.
fn time_reslices(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<(), RenderError> {
    let reslicer = Reslicer::new(device)?;
    let volume = synthetic::ct(256);
    let volume = GpuVolume::upload(device, queue, &volume, ScalarFormat::R32Float)?;
    let size = [512, 512];
    let target = ResliceTarget::new(device, size)?;
    let spacing = synthetic::FIELD / 512.0;
    let mut plane = ReslicePlane {
        geometry: PlaneGeometry {
            origin: [-200.0, -200.0, 0.0],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 0.8, 0.6],
            col_spacing: spacing,
            row_spacing: spacing,
        },
        size,
    };
    for (label, thickness, samples) in [("thin", 0.0, 1), ("slab MIP of 64", 40.0, 64)] {
        let slab = Slab {
            mode: SlabMode::Max,
            thickness,
            samples: Samples::Even(samples),
        };
        let times = measure(device, |i| {
            plane.geometry.origin[2] = i as f64 * 0.5 - 100.0;
            let mut encoder = device.create_command_encoder(&Default::default());
            reslicer.encode(
                device,
                queue,
                &mut encoder,
                &volume,
                &plane,
                &slab,
                0.0,
                &target,
            )?;
            queue.submit([encoder.finish()]);
            Ok(())
        })?;
        println!("  reslice 512 x 512, {label}: {times}");
    }
    Ok(())
}

fn time_display(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<(), RenderError> {
    let size = [512u32, 512];
    let frame = Frame {
        width: size[0],
        height: size[1],
        pixels: Pixels::Gray((0..512 * 512).map(|i| (i % 1000) as f32).collect()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    let image = GpuImage::upload(device, queue, &frame, UploadOptions::default())?;
    let screen = [1920u32, 1080];
    let format = TextureFormat::Rgba8Unorm;
    let renderer = Renderer::new(device, queue, format)?;
    let mut slot = renderer.new_slot(device);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("timing"),
        size: wgpu::Extent3d {
            width: screen[0],
            height: screen[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let viewport = screen.map(f64::from);
    let times = measure(device, |i| {
        let params = DisplayParams {
            base: Layer {
                image: &image,
                window: Window {
                    center: i as f64,
                    width: 400.0,
                },
                voi: VoiFunction::Linear,
                invert: false,
                clut: None,
                interpolation: Interpolation::Linear,
            },
            overlay: None,
            view: ViewTransform::fit(size, 1.0, viewport),
            background: [0.0; 3],
        };
        renderer.prepare(device, queue, &mut slot, &params, [0.0; 2], viewport)?;
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.draw(
            &mut encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            }),
            &slot,
        );
        queue.submit([encoder.finish()]);
        Ok(())
    })?;
    println!("  window/level redraw at 1920 x 1080: {times}");
    Ok(())
}

fn measure(
    device: &wgpu::Device,
    mut submit: impl FnMut(usize) -> Result<(), RenderError>,
) -> Result<Summary, RenderError> {
    let mut times = Vec::new();
    for i in 0..60 {
        let started = Instant::now();
        submit(i)?;
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| RenderError::Gpu(e.to_string()))?;
        // The first few include lazy driver work.
        if i >= 10 {
            times.push(started.elapsed().as_secs_f64() * 1e3);
        }
    }
    Ok(Summary::of(times.into_iter()))
}
