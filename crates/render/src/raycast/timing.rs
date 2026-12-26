//! Where the time goes on an adapter: making a shader, its first use, and passes. Run alone, as
//! other work on the device or the processor would be measured too:
//!
//! `cargo test -p viewer-render --lib raycast::timing -- --ignored --nocapture`
//!
//! `VIEWER_SHADERS` is a folder for the shaders in the language of Direct3D, to look at with fxc.

use super::*;
use crate::reslice::brick_textures;
use crate::{ResliceJob, ReslicePlane, ResliceTarget, Reslicer, Slab, VolumeOptions, VolumeShape};
use std::ops::ControlFlow;
use viewer_types::PlaneGeometry;
use viewer_types::slab::Samples;

/// How a sample finds its brick.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// As in the crate.
    Tree,
    /// As it was: one `switch` over all bricks.
    Switch,
    /// The switch around a loop over the eight voxels. Not in the crate, as it rounds otherwise.
    Loop,
}

fn bricks_in(way: Way, places: u32, first: u32) -> String {
    if way == Way::Tree || places == 1 {
        return brick_source(places, first);
    }
    let mut source = brick_textures(places, first)
        + "fn interpolate(a: vec3i, b: vec3i, f: vec3f) -> f32 {
            let brick = min(a / params.step, params.grid - 1);
            let start = brick * params.step;
            switch brick.x + params.grid.x * (brick.y + params.grid.y * brick.z) {\n";
    for i in 1..places {
        source +=
            &format!("case {i}: {{ return trilinear(brick{i}, a - start, b - start, f); }}\n");
    }
    source + "default: { return trilinear(brick0, a - start, b - start, f); }}}"
}

fn source(kind: Kind, places: u32, way: Way) -> String {
    let source =
        shader(kind, places, false).replace(&brick_source(places, 2), &bricks_in(way, places, 2));
    if way != Way::Loop {
        return source;
    }
    let from = source.find("fn trilinear").unwrap();
    let to = source.find("fn sample_volume").unwrap();
    let body = "fn trilinear(t: texture_3d<f32>, a: vec3i, b: vec3i, f: vec3f) -> f32 {
        var sum = 0.0;
        for (var i = 0; i < 8; i++) {
            let far = vec3<bool>((i & 1) != 0, (i & 2) != 0, (i & 4) != 0);
            let w = select(1.0 - f, f, far);
            sum += w.x * w.y * w.z * textureLoad(t, select(a, b, far), 0).r;
        }
        return sum;
    }\n";
    source[..from].to_owned() + body + &source[to..]
}

fn milliseconds(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

const SIZE: [u32; 2] = [256, 64];

/// A volume whose rays are all inside, cut as told.
fn volume(device: &wgpu::Device, queue: &wgpu::Queue, options: VolumeOptions) -> GpuVolume {
    let dims = [48, 48, 96];
    let first_slice = PlaneGeometry {
        origin: [0.0; 3],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 1.0,
        row_spacing: 1.0,
    };
    let shape = VolumeShape {
        dims,
        first_slice,
        slice_step: [0.0, 0.0, 1.0],
    };
    let voxels: Vec<f32> = (0..48 * 48 * 96u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 12) as f32 % 2000.0)
        .collect();
    GpuVolume::from_slices(device, queue, &shape, options, [voxels], |_| {
        ControlFlow::Continue(())
    })
    .unwrap()
}

fn sorted(times: &[f64]) -> Vec<f64> {
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted
}

/// One line for a shader: making it, its first and second pixel, and a pass of a picture.
fn measure_way(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    volume: &GpuVolume,
    kind: Kind,
    (places, way): (u32, Way),
) {
    let caster = Raycaster::new(device).unwrap();
    let project = RayMode::Projection {
        mode: SlabMode::Max,
        outside: 0.0,
    };
    let format = match kind {
        Kind::Project => caster.format_of(&project).unwrap(),
        _ => wgpu::TextureFormat::Rgba8Unorm,
    };
    let started = Instant::now();
    let text = source(kind, places, way);
    let all = Places {
        solids: false,
        bricks: places,
        masked: false,
        top: 0,
    };
    let (layout, pipeline) = pipeline(device, &text, all, format).unwrap();
    let made = milliseconds(started);
    let (bindings, volumes) = ((&layout, all), (volume, None));
    let trial = Trial::new(device, queue, kind, volumes, bindings, format).unwrap();
    let time = |pixels| {
        let time = trial
            .time(device, queue, &pipeline, pixels, pixels)
            .unwrap();
        time.whole.as_secs_f64() * 1e3
    };
    let (first, second) = (time(1), time(1));
    // Rays along the slices see few bricks; see `picture` for others.
    let pixels = ((1 << 20) / trial.samples).clamp(1, 1 << 14);
    let times = [time(pixels), time(pixels), time(pixels)];
    let samples = pixels * trial.samples;
    eprintln!(
        "  {:2} bricks, {places:2} places, {way:?}: made {made:.0}, pixel {first:.1} then \
         {second:.1}, {:.2} M samples {:.1} {:.1} {:.1}, {:.1} M/s",
        volume.brick_count(),
        samples as f64 / 1e6,
        times[0],
        times[1],
        times[2],
        samples as f64 / sorted(&times)[0] / 1e3,
    );
}

/// A whole picture as the application gets it, through bricks at an angle, with each pass
/// waited for.
fn picture((device, queue): (&wgpu::Device, &wgpu::Queue), caster: &Raycaster, job: &RaycastJob) {
    let target = caster.target(device, &job.mode, SIZE).unwrap();
    let mut passes = caster.start(device, queue, job, &target).unwrap();
    let mut times = Vec::new();
    loop {
        let started = Instant::now();
        let Some(index) = passes.submit_next(device, queue).unwrap() else {
            break;
        };
        wait(device, Some(index)).unwrap();
        times.push(milliseconds(started));
    }
    let samples = passes.pixel_samples * u64::from(SIZE[0] * SIZE[1]);
    let total: f64 = times.iter().sum();
    let order = sorted(&times);
    eprintln!(
        "  {:2} bricks: {} passes, first {:.1}, median {:.1}, maximum {:.1}, all {total:.0}, \
         {:.1} M/s",
        job.volume.brick_count(),
        times.len(),
        times[0],
        order[order.len() / 2],
        order[order.len() - 1],
        samples as f64 / total / 1e3,
    );
}

/// A slab of 64 samples at an angle, in one pass.
fn slab((device, queue): (&wgpu::Device, &wgpu::Queue), volume: &GpuVolume, places: u32, way: Way) {
    let reslicer = Reslicer::new(device).unwrap().with_pass_limit(u64::MAX);
    let started = Instant::now();
    if places > 1 {
        let text = bricks_in(way, places, 1);
        let made = crate::reslice::pipeline(device, reslicer.format, places, &text).unwrap();
        // The place that the reslicer looks at for this volume.
        let real = brick_places(volume.brick_count()).ilog2() as usize;
        assert!(places == 1 << real && reslicer.pipelines[real].set(made).is_ok());
    }
    let made = milliseconds(started);
    let (s, c) = 0.4f64.sin_cos();
    let time = |size: [u32; 2]| {
        let plane = ReslicePlane {
            geometry: PlaneGeometry {
                origin: [6.0, 8.0, 10.0],
                row_dir: [0.0, s, c],
                col_dir: [0.0, c, -s],
                col_spacing: 0.25,
                row_spacing: 0.25,
            },
            size,
        };
        let slab = Slab {
            mode: SlabMode::Max,
            thickness: 32.0,
            samples: Samples::Even(64),
        };
        let target = ResliceTarget::new(device, size).unwrap();
        let job = ResliceJob::new(volume, plane, slab);
        let started = Instant::now();
        reslicer.submit_job(device, queue, &job, &target).unwrap();
        wait(device, None).unwrap();
        milliseconds(started)
    };
    let size = [256, 64];
    let (first, times) = (time([1, 1]), [time(size), time(size), time(size)]);
    eprintln!(
        "  {:2} bricks, {places:2} places, {way:?}: made {made:.0}, pixel {first:.1}, 1.05 M \
         samples {:.1} {:.1} {:.1}, {:.1} M/s",
        volume.brick_count(),
        times[0],
        times[1],
        times[2],
        1048.576 / sorted(&times)[0],
    );
}

#[test]
#[ignore = "prints times; run alone"]
fn where_the_time_goes() {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let info = adapter.get_info();
    let flags = wgpu::InstanceFlags::from_env_or_default();
    eprintln!(
        "{} {:?} {:?}, {flags:?}",
        info.name, info.backend, info.device_type
    );
    let gpu = adapter.request_device(&Default::default());
    let (device, queue) = pollster::block_on(gpu).unwrap();
    let gpu = (&device, &queue);

    let cut = |max_axis, max_texture_bytes| VolumeOptions {
        max_axis,
        max_texture_bytes,
        ..Default::default()
    };
    let volumes = [
        volume(&device, &queue, cut(None, None)),
        volume(&device, &queue, cut(Some(49), None)),
        volume(&device, &queue, cut(None, Some(240_000))),
        volume(&device, &queue, cut(None, Some(135_000))),
        volume(&device, &queue, cut(Some(25), None)),
    ];
    let counts = volumes.each_ref().map(|v| v.brick_count());
    assert_eq!(counts, [1, 2, 4, 8, 16]);
    let camera = Camera::fit(
        volumes[0].shape(),
        ViewFrom::Left,
        Projection::Orthographic,
        SIZE,
    );
    let camera = Camera {
        field: [32.0, 8.0],
        ..camera.orbited(0.3, 0.5).unwrap()
    };
    let maximum = RayMode::Projection {
        mode: SlabMode::Max,
        outside: 0.0,
    };
    let ways = |bricks: usize| match bricks {
        1 => vec![(1, Way::Tree)],
        2 => vec![(2, Way::Tree), (2, Way::Switch)],
        n => [Way::Tree, Way::Switch, Way::Loop]
            .map(|way| (n as u32, way))
            .to_vec(),
    };
    eprintln!("times in ms; samples count as those of a reslice");
    for kind in [Kind::Project, Kind::Render] {
        eprintln!("shaders for {kind:?}");
        for volume in &volumes {
            for way in ways(volume.brick_count()) {
                measure_way(gpu, volume, kind, way);
            }
        }
    }
    eprintln!("slabs of the reslicer");
    for volume in &volumes {
        for (places, way) in ways(volume.brick_count()) {
            slab(gpu, volume, places, way);
        }
    }
    let caster = Arc::new(Raycaster::new(&device).unwrap());
    eprintln!("prepared in the background");
    for volume in &volumes {
        for masked in [false, true] {
            if masked && volume.brick_count() == 16 {
                continue;
            }
            let started = Instant::now();
            let thread = caster.prepare_in_background(&device, &queue, volume, masked);
            for p in thread.join().unwrap().unwrap() {
                eprintln!(
                    "  {}, {} bricks, mask {masked}: shader {:.0?}, first use {:.1?}, {:.1} M/s, \
                     passes of {:.2} M",
                    p.what,
                    p.bricks,
                    p.shader,
                    p.first_use,
                    p.speed.unwrap_or(0.0) / 1e6,
                    p.pass_samples as f64 / 1e6,
                );
            }
            eprintln!("    all of it {:.0} ms", milliseconds(started));
        }
    }
    for (name, mode) in [
        ("maximum", maximum),
        ("colour", faint(None)),
        ("shaded", faint(Some(Shading::default()))),
    ] {
        eprintln!("pictures, {name}");
        for volume in &volumes {
            let job = RaycastJob::new(volume, camera, mode.clone(), FULL);
            picture(gpu, &caster, &job);
        }
    }
    for shading in [None, Some(Shading::default())] {
        eprintln!("the first volume in others, shaded {}", shading.is_some());
        for volume in volumes.iter().take(4) {
            let top = Top {
                volume: &volumes[0],
                transfer: TransferFunction::faint(),
            };
            let job = RaycastJob::new(volume, camera, faint(shading), FULL).with_top(top, FULL);
            picture(gpu, &caster, &job);
        }
    }
}

/// Too faint to end a ray early.
fn faint(shading: Option<Shading>) -> RayMode {
    let point = TransferPoint {
        value: 0.0,
        color: [1.0; 3],
        opacity: 1e-4,
    };
    RayMode::Volume(VolumeLook {
        transfer: TransferFunction::new(vec![point]).unwrap(),
        shading,
        background: [0.0; 3],
    })
}

struct Stop<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What a spoiled trial costs, and that the frames of a window do not spoil one.
#[test]
#[ignore = "measures times; run alone"]
fn a_spoiled_trial_costs_little() {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let software = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
    // As in the application.
    let gpu = adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
        ..Default::default()
    });
    let (device, queue) = pollster::block_on(gpu).unwrap();
    let volume = volume(&device, &queue, VolumeOptions::default());
    let most = if software { 1 << 20 } else { 8 << 20 };
    let caster = || Raycaster::new(&device).unwrap().with_pass_limit(most);
    let mode = RayMode::Projection {
        mode: SlabMode::Max,
        outside: 0.0,
    };
    let speeds = |caster: &Raycaster| {
        let made = caster.prepare(&device, &queue, &volume, false).unwrap();
        [made[0], made[1]].map(|p| p.speed.unwrap() / 1e6)
    };
    let camera = |size| {
        let from = ViewFrom::Left;
        Camera::fit(volume.shape(), from, Projection::Orthographic, size)
    };
    let quiet = caster();
    let alone = speeds(&quiet);

    // As a full window does with the software adapter of Windows: 165 ms for a frame, and a second
    // one waits behind it.
    let kind = quiet.kind_of(&mode).unwrap();
    let places = Places::of(1, false, None).unwrap();
    let made = quiet
        .made(&device, &queue, kind, (&volume, None), places)
        .unwrap();
    let trial = Trial::new(
        &device,
        &queue,
        kind,
        (&volume, None),
        (&made.layout, places),
        kind.format(),
    )
    .unwrap();
    // The clock of the adapter and ours, while nothing else happens.
    let pixels = ((alone[0] * 1e6 * 0.05) as u64 / trial.samples).max(1);
    let clocks: Vec<_> = (0..5)
        .map(|_| trial.time(&device, &queue, &made.pipeline, pixels, 1 << 14))
        .map(Result::unwrap)
        .collect();
    eprintln!("{pixels} pixels: {clocks:.2?}");
    for took in &clocks {
        if let Some(work) = took.work {
            assert!(work <= took.whole && work > took.whole / 3, "{took:?}");
        }
    }
    let stop = std::sync::atomic::AtomicBool::new(false);
    let beside = std::thread::scope(|scope| {
        scope.spawn(|| {
            let relaxed = std::sync::atomic::Ordering::Relaxed;
            let mut waiting = std::collections::VecDeque::new();
            while !stop.load(relaxed) {
                let mut encoder = device.create_command_encoder(&Default::default());
                let mut pixels = (alone[0] * 1e6 * 0.165) as u64 / trial.samples;
                while pixels > 0 {
                    let part = pixels.min(u64::from(Trial::SIZE).pow(2));
                    let rows = (part as u32).div_ceil(Trial::SIZE);
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &trial.attachment,
                            depth_slice: None,
                            resolve_target: None,
                            ops: Default::default(),
                        })],
                        ..Default::default()
                    });
                    pass.set_pipeline(&made.pipeline);
                    pass.set_bind_group(0, &trial.group, &[]);
                    pass.set_scissor_rect(0, 0, Trial::SIZE, rows);
                    pass.draw(0..3, 0..1);
                    pixels -= part;
                }
                waiting.push_back(queue.submit([encoder.finish()]));
                if waiting.len() > 1 {
                    wait(&device, waiting.pop_front()).unwrap();
                }
            }
        });
        // Also when something in here fails, as the scope waits for the thread.
        let _stop = Stop(&stop);
        std::thread::sleep(Duration::from_millis(600));
        (0..5)
            .map(|_| {
                let fresh = caster();
                let speeds = speeds(&fresh);
                fresh.trials().iter().for_each(|t| eprintln!("  {t:.2?}"));
                let shares = [
                    (mode.clone(), [512, 256]),
                    (faint(Some(Shading::default())), [256, 64]),
                ]
                .map(|(mode, size)| {
                    let job = RaycastJob::new(&volume, camera(size), mode, FULL);
                    let time = |caster: &Raycaster| {
                        let target = caster.target(&device, &job.mode, size).unwrap();
                        let started = Instant::now();
                        caster.submit_job(&device, &queue, &job, &target).unwrap();
                        wait(&device, None).unwrap();
                        started.elapsed().as_secs_f64()
                    };
                    let (good, ours) = (time(&quiet), time(&fresh));
                    eprintln!(
                        "beside frames: a picture after a trial without them {good:.2} s, with \
                         them {ours:.2} s"
                    );
                    ours / good
                });
                (speeds, shares)
            })
            .collect::<Vec<_>>()
    });
    wait(&device, None).unwrap();
    eprintln!("projection and rendering, M/s: alone {alone:.2?}, beside frames, and shares:");
    beside.iter().for_each(|b| eprintln!("  {b:.2?}"));

    let size = [1024, 768];
    let job = RaycastJob::new(&volume, camera(size), mode.clone(), FULL);
    let target = quiet.target(&device, &mode, size).unwrap();
    let pictures = |count: u32| {
        let started = Instant::now();
        for _ in 0..count {
            quiet.submit_job(&device, &queue, &job, &target).unwrap();
        }
        wait(&device, None).unwrap();
        started.elapsed().as_secs_f64()
    };
    pictures(1);
    // One where that takes long, or as many as are needed for a trial beside them.
    let count = (5.0 / pictures(1)).ceil().min(500.0) as u32;
    let spoil = || *lock(&made.limit) = Limit::new(0.13e6, most);
    let mut shares = Vec::new();
    for _ in 0..3 {
        let good = pictures(count);
        spoil();
        let spoiled = pictures(count);
        let after = lock(&made.limit).speed / 1e6;
        eprintln!(
            "{count} pictures: {good:.2} s, after a spoiled trial {spoiled:.2} s, then {after:.2} M/s"
        );
        shares.push(spoiled / good);
    }
    assert!(sorted(&shares)[1] < 1.3, "{shares:.2?}");
    // The frames take a part of the adapter, and then a trial says less. What counts is that
    // pictures beside them do not take longer for that, and that it never says too much.
    for i in 0..2 {
        let shares: Vec<_> = beside.iter().map(|b| b.1[i]).collect();
        let speeds: Vec<_> = beside.iter().map(|b| b.0[i]).collect();
        if software {
            assert!(sorted(&shares)[2] < 1.3, "{shares:.2?}");
            assert!(sorted(&speeds)[2] < alone[i] * 1.3, "{speeds:.2?}");
        } else {
            // Such pictures take a hundredth of a second. Submissions may be large every time.
            let least = sorted(&speeds)[0] * 1e6;
            assert_eq!(fitting(least, most), most, "{speeds:.2?}");
        }
    }
}

/// For fxc, which says how much a pixel really reads.
#[test]
#[ignore = "writes files for fxc"]
fn write_shaders() {
    use naga::back::hlsl;
    let folder = std::env::var_os("VIEWER_SHADERS").expect("VIEWER_SHADERS is a folder");
    for kind in [Kind::Project, Kind::Render] {
        for places in [4, 16] {
            for way in [Way::Tree, Way::Switch] {
                let module = naga::front::wgsl::parse_str(&source(kind, places, way)).unwrap();
                let info = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::empty(),
                )
                .validate(&module)
                .unwrap();
                let options = hlsl::Options {
                    shader_model: hlsl::ShaderModel::V5_1,
                    fake_missing_bindings: true,
                    ..Default::default()
                };
                let mut text = String::new();
                hlsl::Writer::new(&mut text, &options, &Default::default())
                    .write(&module, &info, None)
                    .unwrap();
                let name = format!("{kind:?}-{places}-{way:?}.hlsl");
                std::fs::write(std::path::Path::new(&folder).join(name), text).unwrap();
            }
        }
    }
}
