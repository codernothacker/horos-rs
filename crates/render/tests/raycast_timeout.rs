//! How long submissions take. A program with a single test, so that no other work is measured.

mod common;

use std::ops::ControlFlow;
use std::sync::OnceLock;
use std::time::Instant;
use viewer_render::wgpu;
use viewer_render::*;
use viewer_types::*;

fn gpu() -> Option<&'static (wgpu::Device, wgpu::Queue)> {
    static GPU: OnceLock<Option<(wgpu::Device, wgpu::Queue)>> = OnceLock::new();
    let gpu = GPU.get_or_init(common::device);
    if gpu.is_none() {
        common::no_adapter();
    }
    gpu.as_ref()
}

macro_rules! gpu_or_skip {
    () => {
        match gpu() {
            Some((device, queue)) => (device, queue),
            None => return,
        }
    };
}

fn upload(volume: &Volume) -> GpuVolume {
    let (device, queue) = gpu().unwrap();
    GpuVolume::upload(device, queue, volume, ScalarFormat::R32Float).unwrap()
}

fn in_bricks(volume: &Volume, axis: u32) -> GpuVolume {
    let (device, queue) = gpu().unwrap();
    let options = VolumeOptions {
        max_axis: Some(axis),
        ..Default::default()
    };
    let slices = volume
        .voxels
        .chunks((volume.dims[0] * volume.dims[1]) as usize);
    GpuVolume::from_slices(device, queue, &volume.into(), options, slices, |_| {
        ControlFlow::Continue(())
    })
    .unwrap()
}

/// Oblique slices with three different spacings, and a step that is not at right angles.
fn tilted(dims: [u32; 3], f: impl Fn(u32) -> f32) -> Volume {
    let (s, c) = 0.3f64.sin_cos();
    Volume {
        dims,
        voxels: (0..dims.iter().product()).map(f).collect(),
        first_slice: PlaneGeometry {
            origin: [-30.0, 12.0, 100.0],
            row_dir: [c, s, 0.0],
            col_dir: [-s, c, 0.0],
            col_spacing: 0.8,
            row_spacing: 1.1,
        },
        slice_step: [0.2, 0.6, 2.3],
    }
}

/// Different at every voxel, within ±1000.
fn noise(i: u32) -> f32 {
    (i.wrapping_mul(2_654_435_761) >> 12) as f32 % 2000.0 - 1000.0
}

fn project(mode: SlabMode) -> RayMode {
    RayMode::Projection {
        mode,
        outside: -3000.0,
    }
}

fn point(value: f32, color: [f32; 3], opacity: f32) -> TransferPoint {
    TransferPoint {
        value,
        color,
        opacity,
    }
}

fn look(points: &[TransferPoint], shading: Option<Shading>) -> RayMode {
    RayMode::Volume(VolumeLook {
        transfer: TransferFunction::new(points.to_vec()).unwrap(),
        shading,
        background: [0.1, 0.2, 0.3],
    })
}

/// The heaviest work there is, see-through and shaded everywhere, with the limits that the
/// crate chooses for this adapter.
#[test]
fn no_submission_comes_near_the_driver_timeout() {
    let (device, queue) = gpu_or_skip!();
    let raycaster = Raycaster::new(device).unwrap();
    let data = tilted([96, 96, 64], noise);
    for (name, volume) in [
        ("one texture", upload(&data)),
        ("bricks", in_bricks(&data, 49)),
    ] {
        for p in raycaster.prepare(device, queue, &volume, false).unwrap() {
            eprintln!(
                "{name}, {}: shader for {} made in {:.0?}, first pixel {:.1?}, {:.1} M samples/s, \
                 passes of {:.2} M",
                p.what,
                p.bricks,
                p.shader,
                p.first_use,
                p.speed.unwrap_or(0.0) / 1e6,
                p.pass_samples as f64 / 1e6
            );
        }
        let size = [512, 48];
        let camera = Camera {
            field: [32.0, 3.0],
            ..Camera::fit(
                volume.shape(),
                ViewFrom::Anterior,
                Projection::Orthographic,
                size,
            )
        };
        let faint = [point(0.0, [1.0; 3], 1e-4)];
        for mode in [
            project(SlabMode::Max),
            look(&faint, Some(Shading::default())),
        ] {
            let kind = match mode {
                RayMode::Volume(_) => "shaded",
                _ => "maximum",
            };
            let job = RaycastJob::new(&volume, camera, mode, FULL);
            let target = raycaster
                .target(device, job.volume, &job.mode, size)
                .unwrap();
            let mut passes = raycaster.start(device, queue, &job, &target).unwrap();
            // Drivers finish compiling when a shader is first used.
            headless::read_texture(device, queue, target.texture()).unwrap();
            let mut times = Vec::new();
            loop {
                let started = Instant::now();
                let Some(index) = passes.submit_next(device, queue).unwrap() else {
                    break;
                };
                let wait = wgpu::PollType::Wait {
                    submission_index: Some(index),
                    timeout: None,
                };
                device.poll(wait).unwrap();
                times.push(started.elapsed().as_secs_f64());
            }
            let (first, total) = (times[0], times.iter().sum::<f64>());
            times.sort_by(f64::total_cmp);
            let longest = times[times.len() - 1];
            eprintln!(
                "{name}, {kind}, {size:?}: {} passes, first {:.0} ms, median {:.0} ms, longest \
                 {:.0} ms, all {:.0} ms",
                times.len(),
                first * 1e3,
                times[times.len() / 2] * 1e3,
                longest * 1e3,
                total * 1e3
            );
            assert!(longest < 1.5, "{name} {kind}: {longest} s");
        }
    }
}
