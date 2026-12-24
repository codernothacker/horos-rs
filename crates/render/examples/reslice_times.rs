//! Prints how long reslices of 512 x 512 pixels take on this machine, from submission to idle.
//! `cargo run --release -p viewer-render --example reslice_times`
//! With a number after it, only so many pictures of the most usual cases.

use std::ops::ControlFlow;
use std::time::Instant;
use viewer_render::wgpu;
use viewer_render::*;
use viewer_types::slab::Samples;
use viewer_types::{PlaneGeometry, Volume};

fn main() {
    let short: Option<u32> = std::env::args().nth(1).map(|n| n.parse().unwrap());
    let pictures = short.unwrap_or(60);
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    println!("{:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();

    let axial = PlaneGeometry {
        origin: [-127.5; 3],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 1.0,
        row_spacing: 1.0,
    };
    let volume = Volume {
        dims: [256; 3],
        voxels: (0..1u32 << 24)
            .map(|i| (i.wrapping_mul(7919) % 4096) as f32)
            .collect(),
        first_slice: axial,
        slice_step: [0.0, 0.0, 1.0],
    };
    let whole = GpuVolume::upload(&device, &queue, &volume, ScalarFormat::R32Float).unwrap();
    let options = VolumeOptions {
        max_axis: Some(129),
        ..Default::default()
    };
    let slices = volume.voxels.chunks(256 * 256);
    let bricks =
        GpuVolume::from_slices(&device, &queue, &(&volume).into(), options, slices, |_| {
            ControlFlow::Continue(())
        })
        .unwrap();
    let reslicer = Reslicer::new(&device).unwrap();
    let target = ResliceTarget::new(&device, [512; 2]).unwrap();
    let started = Instant::now();
    let plane = ReslicePlane {
        geometry: axial,
        size: [512; 2],
    };
    let job = ResliceJob::new(&bricks, plane, Slab::THIN);
    reslicer.submit_job(&device, &queue, &job, &target).unwrap();
    println!("shader for bricks, once: {:.0?}", started.elapsed());
    // The first plane lies inside the volume; the second is mostly outside.
    for (place, half) in [("inside", 100.0), ("mostly outside", 400.0)] {
        let spacing = half / 256.0;
        for (label, thickness, samples) in [
            ("thin", 0.0, 1),
            ("64 samples", 40.0, 64),
            // One for each voxel as in earlier versions, two as now, and four.
            ("10 mm, x1", 10.0, 11),
            ("10 mm, x2", 10.0, 21),
            ("10 mm, x4", 10.0, 41),
            ("30 mm, x1", 30.0, 31),
            ("30 mm, x2", 30.0, 61),
            ("30 mm, x4", 30.0, 121),
        ] {
            if short.is_some() && (place != "inside" || label.ends_with("x4")) {
                continue;
            }
            let slab = Slab {
                mode: SlabMode::Mean,
                thickness,
                samples: Samples::Even(samples),
            };
            let time = |name: &str, volume: &GpuVolume, every: u32| {
                let mut times: Vec<f64> = (0..pictures)
                    .map(|i| {
                        let started = Instant::now();
                        let plane = ReslicePlane {
                            geometry: PlaneGeometry {
                                origin: [-half, -half * 0.8, -half * 0.6 + f64::from(i) * 0.1],
                                col_dir: [0.0, 0.8, 0.6],
                                col_spacing: spacing,
                                row_spacing: spacing,
                                ..axial
                            },
                            size: [512; 2],
                        };
                        let mut encoder = device.create_command_encoder(&Default::default());
                        let job = ResliceJob {
                            every,
                            ..ResliceJob::new(volume, plane, slab)
                        };
                        reslicer
                            .encode_job(&device, &queue, &mut encoder, &job, &target)
                            .unwrap();
                        queue.submit([encoder.finish()]);
                        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                        started.elapsed().as_secs_f64() * 1e3
                    })
                    .skip(pictures as usize / 6)
                    .collect();
                times.sort_by(f64::total_cmp);
                println!(
                    "{place}, {label}, {name}: median {:.2} ms, best {:.2} ms",
                    times[times.len() / 2],
                    times[0]
                );
            };
            time("one texture", &whole, 1);
            time(&format!("{} bricks", bricks.brick_count()), &bricks, 1);
            if samples > 1 {
                time("draft, 1 of 4", &whole, 4);
            }
        }
    }
    let started = Instant::now();
    for _ in 0..1000 {
        assert!(!is_lost(&device));
    }
    println!("is_lost: {:.1} us", started.elapsed().as_secs_f64() * 1e3);
}
