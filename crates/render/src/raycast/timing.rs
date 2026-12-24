//! Where the time goes on an adapter: making a shader, its first use, and passes. Run alone, as
//! other work on the device or the processor would be measured too:
//!
//! `cargo test -p viewer-render --lib raycast::timing -- --ignored --nocapture`
//!
//! `VIEWER_SHADERS` is a folder for the shaders in the language of Direct3D, to look at with fxc.

use super::*;
use crate::{VolumeOptions, VolumeShape};
use std::ops::ControlFlow;
use std::time::Instant;
use viewer_types::PlaneGeometry;

/// Differs from the shader of the crate in how a sample finds its brick.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// As in the crate.
    Now,
    /// The eight voxels in a loop, which a compiler cannot turn into reading all bricks.
    Loop,
}

fn source(kind: Kind, places: u32, way: Way) -> String {
    let source = shader(kind, places, false);
    match way {
        Way::Now => source,
        Way::Loop => {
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
    }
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

/// One line: making the pipeline, two passes of one pixel, and up to `most` passes of a
/// picture with `limit` samples each.
fn measure(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    job: &RaycastJob,
    (places, way): (u32, Way),
    limit: u64,
    most: usize,
) {
    let kind = match job.mode {
        RayMode::Projection { .. } => Kind::Project,
        RayMode::Volume(_) => Kind::Render,
    };
    let caster = Raycaster::new(device).unwrap();
    let format = caster.format_of(&job.mode).unwrap();
    let target = RaycastTarget::new(device, SIZE, format).unwrap();
    let mut entries = vec![
        crate::display::uniform_entry(0),
        crate::display::uniform_entry(1),
    ];
    entries.extend((2..places + 2).map(brick_entry));
    let text = source(kind, places, way);
    let started = Instant::now();
    let (layout, pipeline) =
        crate::display::fullscreen_pipeline(device, "timing", &text, &entries, format).unwrap();
    let made = milliseconds(started);

    let (params, table) = job.params(SIZE, None).unwrap();
    let buffer = |bytes: &[u8]| {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, bytes);
        buffer
    };
    let uniforms = [
        buffer(bytemuck::bytes_of(&params)),
        buffer(bytemuck::cast_slice(&table)),
    ];
    let views = job.volume.views.iter().cycle().take(places as usize);
    let resources = uniforms
        .iter()
        .map(|b| b.as_entire_binding())
        .chain(views.map(wgpu::BindingResource::TextureView));
    let entries: Vec<_> = (0..)
        .zip(resources)
        .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
        .collect();
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &entries,
    });
    // Uploads are not part of the first pass.
    queue.submit([]);
    wait(device, None).unwrap();

    let samples = params.max_count as u32 * job.cost();
    let mut all = vec![[0, 0, 1, 1], [1, 0, 1, 1]];
    all.extend(areas(SIZE, samples, limit).take(most));
    let pixels: u32 = all[2..].iter().map(|a| a[2] * a[3]).sum();
    let mut passes = RaycastPasses {
        attachment: target.attachment.clone(),
        pipeline,
        group,
        areas: all,
        next: 0,
    };
    let mut times = Vec::new();
    loop {
        let started = Instant::now();
        let Some(index) = passes.submit_next(device, queue).unwrap() else {
            break;
        };
        wait(device, Some(index)).unwrap();
        times.push(milliseconds(started));
    }
    let (tiny, rest) = times.split_at(2);
    let first = rest[0];
    let mut sorted = rest.to_vec();
    sorted.sort_by(f64::total_cmp);
    let sum: f64 = rest.iter().sum();
    eprintln!(
        "{:2} bricks {places:2} places {way:?} {kind:?} cost {}: made {made:6.0} | pixel {:7.1} \
         then {:6.1} | {} passes of {:.2} M: first {first:7.1} median {:7.1} max {:7.1} | \
         {:6.1} M/s",
        job.volume.brick_count(),
        job.cost(),
        tiny[0],
        tiny[1],
        rest.len(),
        f64::from(pixels) * f64::from(samples) / rest.len() as f64 / 1e6,
        sorted[sorted.len() / 2],
        sorted[sorted.len() - 1],
        f64::from(pixels) * f64::from(samples) / sum / 1e3,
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

    let axis = |n| VolumeOptions {
        max_axis: Some(n),
        ..Default::default()
    };
    let volumes = [
        volume(&device, &queue, axis(96)),
        volume(&device, &queue, axis(49)),
        volume(&device, &queue, axis(25)),
    ];
    assert_eq!(volumes.each_ref().map(|v| v.brick_count()), [1, 2, 16]);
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
    let faint = |shading| {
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
    };
    let maximum = RayMode::Projection {
        mode: SlabMode::Max,
        outside: 0.0,
    };
    for (name, mode) in [
        ("maximum", maximum),
        ("colour", faint(None)),
        ("shaded", faint(Some(Shading::default()))),
    ] {
        eprintln!("{name}, times in ms");
        for (volume, cases) in [
            (
                &volumes[0],
                &[(1, Way::Now), (1, Way::Loop), (16, Way::Now)][..],
            ),
            (
                &volumes[1],
                &[
                    (2, Way::Now),
                    (2, Way::Loop),
                    (4, Way::Now),
                    (16, Way::Now),
                    (16, Way::Loop),
                ],
            ),
            (&volumes[2], &[(16, Way::Now), (16, Way::Loop)]),
        ] {
            let job = RaycastJob::new(volume, camera, mode.clone(), FULL);
            for &case in cases {
                measure(gpu, &job, case, 1 << 20, 6);
            }
            // Whether time grows with the size of a pass.
            measure(gpu, &job, cases[0], 4 << 20, 2);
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
        for places in [1, 2, 16] {
            for way in [Way::Now, Way::Loop] {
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
