//! Public series on disk, which are not in the repository, and pictures of them for a
//! comparison with another program. Skipped without `VIEWER_CORPUS`, the folder that holds
//! `manifest.json`, and without `VIEWER_3D_EXPORT`, the folder for the pictures.

use super::curve::Curve;
use super::gpu::{Gfx, Pace, Picture, Wanted};
use super::scene::Scene;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use viewer_engine::{DicomSource, FrameLoader, LoaderConfig};
use viewer_mpr::{BuildOptions, Job, SeriesFrames, SeriesVolume};
use viewer_render::{
    Camera, CropBox, FULL, GpuVolume, Preset, RayMode, RaycastJob, Raycaster, ScalarFormat,
    SlabMode, ViewFrom, VolumeShape, headless, wgpu,
};
use viewer_types::{FrameRef, Window};

/// Series, millimetres of a pixel of the other program, and its window for volume rendering.
const CASES: [(&str, &str, f64, f64); 2] = [
    ("pet_phantom", "tcia/qin_pet_phantom_81", 0.518726, 3000.0),
    (
        "prostate_axial",
        "tcia/prostate3t_t2_axial_21",
        0.183688,
        800.0,
    ),
];

/// Read with the options of the program.
fn volume(root: &Path, series: &str) -> SeriesVolume {
    let folder = root.join("data").join(series);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .unwrap_or_else(|e| panic!("{series}: {e}"))
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    let frames = files.into_iter().map(|path| FrameRef { path, frame: 0 });
    let source = Arc::new(DicomSource::default());
    let loader = FrameLoader::new(source, LoaderConfig::default(), || {}).unwrap();
    let frames = SeriesFrames::new(loader.open(frames.collect()));
    let job = Job::volume(Arc::new(frames), BuildOptions::default(), || {});
    job.wait().unwrap_or_else(|e| panic!("{series}: {e}"))
}

/// Values of projections as `f32`, once of all slices and once without the last two, which
/// Horos leaves out, and one volume rendering as red, green, blue and alpha.
#[test]
fn projections_for_a_comparison() {
    let folder = |name| std::env::var_os(name).map(PathBuf::from);
    let (Some(root), Some(out)) = (folder("VIEWER_CORPUS"), folder("VIEWER_3D_EXPORT")) else {
        eprintln!("SKIPPED: VIEWER_CORPUS and VIEWER_3D_EXPORT are not both set");
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let caster = Raycaster::new(&device).unwrap();
    for (name, series, mm, level) in CASES {
        let volume = Arc::new(volume(&root, series));
        let shape = VolumeShape::from(volume.volume());
        let on_gpu =
            GpuVolume::upload(&device, &queue, volume.volume(), ScalarFormat::R32Float).unwrap();
        let mut scene = Scene::new(name.into(), Arc::clone(&volume), None).unwrap();
        let side = (2.0 * scene.body.radius / mm).ceil() as u32;
        scene.place = [0, 0, side, side];
        let [nx, ny, nz] = shape.dims;
        let less = CropBox::voxels(&shape, [0; 3], [nx - 1, ny - 1, nz - 3]);
        for (from, view) in [
            (ViewFrom::Anterior, "front"),
            (ViewFrom::Left, "side"),
            (ViewFrom::Feet, "top"),
        ] {
            scene.look_from(from);
            let camera = Camera {
                field: [f64::from(side) * mm; 2],
                ..scene.camera()
            };
            let picture = |mode: RayMode, crop| {
                let job = RaycastJob {
                    crop,
                    ..RaycastJob::new(&on_gpu, camera, mode, FULL)
                };
                let target = caster.target(&device, &job.mode, [side; 2]).unwrap();
                let mut passes = caster.start(&device, &queue, &job, &target).unwrap();
                while passes.submit_next(&device, &queue).unwrap().is_some() {}
                target
            };
            for (what, crop) in [("all", None), ("less", Some(less))] {
                let mode = RayMode::Projection {
                    mode: SlabMode::Max,
                    outside: 0.0,
                };
                let target = picture(mode, crop);
                let values = headless::read_values(&device, &queue, target.texture()).unwrap();
                let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
                std::fs::write(out.join(format!("{name}_{view}_{what}.f32")), bytes).unwrap();
            }
            let info = json!({
                "size": side,
                "mm": mm,
                "focus": camera.focus,
                "axes": camera.axes().unwrap(),
                "series": series,
            });
            std::fs::write(out.join(format!("{name}_{view}.json")), info.to_string()).unwrap();
        }
        scene.look_from(ViewFrom::Anterior);
        let window = Window {
            center: level,
            width: level,
        };
        let curve = Curve::of(Preset::MrSurface, window).unwrap();
        let job = RaycastJob::new(
            &on_gpu,
            scene.camera(),
            RayMode::Volume(curve.look().unwrap()),
            FULL,
        );
        let target = caster.target(&device, &job.mode, [side; 2]).unwrap();
        let mut passes = caster.start(&device, &queue, &job, &target).unwrap();
        while passes.submit_next(&device, &queue).unwrap().is_some() {}
        let bytes = headless::read_texture(&device, &queue, target.texture()).unwrap();
        std::fs::write(out.join(format!("{name}_volume_{side}.rgba")), bytes).unwrap();
        println!("{name}: {side} x {side} pixels of {mm} mm");
    }
}

/// What the first look of a CT costs beside "Bone": samples of a ray, counted without the
/// adapter, and times of full pictures and drafts, taken in turns. `VIEWER_SERIES` is the folder
/// of a series.
#[test]
#[ignore = "prints times; run alone"]
fn what_the_first_look_costs() {
    let Some(folder) = std::env::var_os("VIEWER_SERIES").map(PathBuf::from) else {
        eprintln!("SKIPPED: VIEWER_SERIES is not set");
        return;
    };
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let caster = Raycaster::new(&device).unwrap();
    let volume = Arc::new(volume(Path::new(""), folder.to_str().unwrap()));
    let on_gpu =
        GpuVolume::upload(&device, &queue, volume.volume(), ScalarFormat::R16Float).unwrap();
    let mut scene = Scene::new(String::new(), Arc::clone(&volume), None).unwrap();
    let size = [1600, 932];
    scene.place = [0, 0, size[0], size[1]];
    let window = Window {
        center: 40.0,
        width: 400.0,
    };
    let look = |preset, light: usize| {
        let mut curve = Curve::of(preset, window).unwrap();
        curve.light = super::curve::Light::PRESETS[light].1;
        curve.look().unwrap()
    };
    let looks = [
        ("bone, standard light", look(Preset::CtBone, 0)),
        ("bone, bright light", look(Preset::CtBone, 1)),
        ("first look, standard light", look(Preset::CtMuscles, 0)),
        ("first look, bright light", look(Preset::CtMuscles, 1)),
    ];

    let camera = scene.camera();
    let [right, down, forward] = camera.axes().unwrap();
    let reach = scene.body.radius;
    let mode = RayMode::Volume(looks[0].1.clone());
    let job = RaycastJob::new(&on_gpu, camera, mode, FULL);
    let gap = job.gap;
    println!(
        "a full picture is charged {:.0} M samples",
        8.0 * (job.longest() / gap).ceil() * f64::from(size[0] * size[1]) / 1e6
    );
    for (name, look) in [&looks[0], &looks[3]] {
        let [mut all, mut read, mut lit, mut rays] = [0u64; 4];
        for (x, y) in (0..80).flat_map(|x| (0..46).map(move |y| (x, y))) {
            let [across, along] = [
                (f64::from(x) / 79.0 - 0.5) * camera.field[0],
                (f64::from(y) / 45.0 - 0.5) * camera.field[1],
            ];
            let mut clear = 1.0f64;
            rays += 1;
            for i in 0..(2.0 * reach / gap) as u32 {
                let t = f64::from(i) * gap - reach;
                let at = std::array::from_fn(|k| {
                    camera.focus[k] + across * right[k] + along * down[k] + t * forward[k]
                });
                let Some(sample) = volume.sample(at) else {
                    continue;
                };
                all += 1;
                if clear < 1e-3 {
                    continue;
                }
                read += 1;
                let opacity = look.transfer.at(sample.value)[3];
                if opacity > 0.0 {
                    lit += 1;
                    clear *= (1.0 - opacity).powf(gap);
                }
            }
        }
        let of = |n: u64| n as f64 / rays as f64;
        println!(
            "{name}: a ray has {:.0} samples, reads {:.0} and lights {:.0}",
            of(all),
            of(read),
            of(lit)
        );
    }

    // Beside the same picture with a light for every sample.
    let [exact, draft] = [false, true].map(|draft| {
        let mode = RayMode::Volume(looks[3].1.clone());
        let job = RaycastJob {
            draft,
            ..RaycastJob::new(&on_gpu, camera, mode, super::gpu::DRAFTS[0])
        };
        let target = caster.target(&device, &job.mode, [800, 466]).unwrap();
        let mut passes = caster.start(&device, &queue, &job, &target).unwrap();
        while passes.submit_next(&device, &queue).unwrap().is_some() {}
        headless::read_texture(&device, &queue, target.texture()).unwrap()
    });
    let mut apart: Vec<u8> = exact
        .iter()
        .zip(&draft)
        .map(|(a, b)| a.abs_diff(*b))
        .collect();
    apart.sort_unstable();
    let part = |p: usize| apart[(apart.len() - 1) * p / 1000];
    println!(
        "a draft differs by {} in 95 %, {} in 99 %, {} in 99.9 % and {} at most, of 255 ms",
        part(950),
        part(990),
        part(999),
        part(1000)
    );

    let mut qualities = vec![FULL];
    qualities.extend(super::gpu::DRAFTS);
    for quality in qualities {
        let mut times = [const { Vec::new() }; 4];
        for turn in 0..12 {
            let camera = scene.camera().orbited(f64::from(turn) * 0.05, 0.1).unwrap();
            for (i, (_, look)) in looks.iter().enumerate() {
                let job = RaycastJob::new(&on_gpu, camera, RayMode::Volume(look.clone()), quality);
                let target = caster
                    .target(&device, &job.mode, quality.size(size))
                    .unwrap();
                let started = std::time::Instant::now();
                let mut passes = caster.start(&device, &queue, &job, &target).unwrap();
                while passes.submit_next(&device, &queue).unwrap().is_some() {}
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                // The first ones make shaders.
                if turn > 1 {
                    times[i].push(started.elapsed().as_secs_f64() * 1e3);
                }
            }
        }
        for (all, (name, _)) in times.iter_mut().zip(&looks) {
            all.sort_by(f64::total_cmp);
            println!(
                "{quality:?}, {name}: at best {:.1} ms, median {:.1}",
                all[0],
                all[all.len() / 2]
            );
        }
    }
}

/// Turning, letting go, and turning again while the full picture is on its way, as a window does
/// it but without one: when the pictures of 120 inputs are done, and the full one.
#[test]
#[ignore = "prints times; run alone"]
fn how_smooth_turning_is() {
    let Some(folder) = std::env::var_os("VIEWER_SERIES").map(PathBuf::from) else {
        eprintln!("SKIPPED: VIEWER_SERIES is not set");
        return;
    };
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    // As the program does.
    let device = adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
        ..Default::default()
    });
    let (device, queue) = pollster::block_on(device).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let volume = Arc::new(volume(Path::new(""), folder.to_str().unwrap()));
    let started = Instant::now();
    let on_gpu =
        GpuVolume::upload(&device, &queue, volume.volume(), ScalarFormat::R16Float).unwrap();
    println!("sent in {:.0?}", started.elapsed());
    let mut scene = Scene::new(String::new(), Arc::clone(&volume), None).unwrap();
    scene.place = [0, 0, 2800, 1744];
    let window = Window {
        center: 40.0,
        width: 400.0,
    };
    let even = Pace {
        quiet: 1.0,
        ..Pace::HARDWARE
    };
    for (name, preset, light, pace) in [
        ("bone, as in turning", Preset::CtBone, 0, even),
        ("bone", Preset::CtBone, 0, Pace::HARDWARE),
        ("first look, as in turning", Preset::CtMuscles, 1, even),
        ("first look", Preset::CtMuscles, 1, Pace::HARDWARE),
    ] {
        let gfx = Gfx::new(&device, &queue, format, pace, Arc::new(|| {})).unwrap();
        super::gpu::prepare(&gfx, &on_gpu).unwrap();
        let mut curve = Curve::of(preset, window).unwrap();
        curve.light = super::curve::Light::PRESETS[light].1;
        let mode = RayMode::Volume(curve.look().unwrap());
        let wanted = |n: u32| Wanted {
            volume: on_gpu.clone(),
            number: 1,
            camera: scene.camera().orbited(f64::from(n) * 0.02, 0.1).unwrap(),
            mode: mode.clone(),
            crop: None,
            mask: None,
            top: None,
            within: None,
            size: [2800, 1744],
            efforts: Default::default(),
        };
        let mut picture = Picture::default();
        let ctx = eframe::egui::Context::default();
        for round in 0..4 {
            // Each input asks for a picture, and one that is done says for which it was.
            let done: Arc<Mutex<Vec<(u32, Instant)>>> = Arc::default();
            let (mut inputs, mut seen) = (Vec::new(), None);
            let begun = Instant::now();
            let mut full = None;
            let every = Duration::from_micros(16_667);
            let turns = 120;
            while full.is_none() {
                let n = (begun.elapsed().as_micros() / every.as_micros()).min(turns - 1) as u32;
                while inputs.len() <= n as usize {
                    inputs.push(begun + every * inputs.len() as u32);
                }
                picture.update(&gfx, wanted(round * 1000 + n), &ctx);
                if let Some(shown) = picture.shown() {
                    let id = shown.wanted.camera;
                    if seen != Some((id, shown.quality)) {
                        seen = Some((id, shown.quality));
                        let (done, is_full) = (Arc::clone(&done), shown.is_full());
                        let which = (0..=n)
                            .rev()
                            .find(|n| wanted(round * 1000 + n).camera == id);
                        if let Some(which) = which {
                            queue.on_submitted_work_done(move || {
                                done.lock().unwrap().push((which, Instant::now()));
                            });
                            if is_full {
                                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                                full = Some(begun.elapsed() - every * (turns as u32 - 1));
                            }
                        }
                    }
                }
                // The next frame of a screen.
                let since = begun.elapsed().as_micros() % every.as_micros();
                std::thread::sleep(every - Duration::from_micros(since as u64));
            }
            let done = done.lock().unwrap();
            let ms = |d: Duration| d.as_secs_f64() * 1e3;
            let mut between: Vec<f64> = done.windows(2).map(|p| ms(p[1].1 - p[0].1)).collect();
            // The steps to the full picture come after the last input.
            between.retain(|t| *t < 100.0);
            // An input is answered by the first picture of it or of a later one.
            let mut answers: Vec<f64> = (0..inputs.len())
                .filter_map(|i| {
                    let first = done.iter().find(|d| d.0 as usize >= i)?;
                    Some(ms(first.1.saturating_duration_since(inputs[i])))
                })
                .collect();
            for all in [&mut between, &mut answers] {
                all.sort_by(f64::total_cmp);
            }
            let part = |all: &[f64], p: usize| all[(all.len() - 1) * p / 100];
            println!(
                "{name} {round}: between pictures {:.1} / {:.1} ms, input to picture {:.1} / \
                 {:.1} / {:.1} ms, full after {:.0} ms, {} trials, {}",
                part(&between, 50),
                part(&between, 95),
                part(&answers, 50),
                part(&answers, 95),
                part(&answers, 100),
                ms(full.unwrap()),
                gfx.caster.trials().len(),
                picture.state()
            );
            // A hand that comes back while the full picture is on its way.
            let mut late = Vec::new();
            for k in 0..8 {
                let rest = Instant::now();
                while rest.elapsed() < Duration::from_millis(450) {
                    picture.update(&gfx, wanted(round * 1000 + 500 + k), &ctx);
                    std::thread::sleep(Duration::from_millis(4));
                }
                let input = Instant::now();
                let next = wanted(round * 1000 + 501 + k);
                while picture.done_for(&next).is_none() {
                    picture.update(&gfx, next.clone(), &ctx);
                    std::thread::sleep(Duration::from_millis(1));
                }
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                late.push(ms(input.elapsed()));
            }
            println!("  and when the hand comes back: {late:.0?} ms");
        }
    }
}
