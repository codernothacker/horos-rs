//! Public series on disk, which are not in the repository, and pictures of them for a
//! comparison with another program. Skipped without `VIEWER_CORPUS`, the folder that holds
//! `manifest.json`, and without `VIEWER_3D_EXPORT`, the folder for the pictures.

use super::curve::Curve;
use super::scene::Scene;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
