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
                let target = caster
                    .target(&device, job.volume, &job.mode, [side; 2])
                    .unwrap();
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
        let target = caster
            .target(&device, job.volume, &job.mode, [side; 2])
            .unwrap();
        let mut passes = caster.start(&device, &queue, &job, &target).unwrap();
        while passes.submit_next(&device, &queue).unwrap().is_some() {}
        let bytes = headless::read_texture(&device, &queue, target.texture()).unwrap();
        std::fs::write(out.join(format!("{name}_volume_{side}.rgba")), bytes).unwrap();
        println!("{name}: {side} x {side} pixels of {mm} mm");
    }
}
