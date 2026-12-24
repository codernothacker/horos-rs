//! Destroys the device under objects that are in use. A program of its own, so that nothing
//! else shares the device.

mod common;

use std::ops::ControlFlow;
use viewer_render::*;
use viewer_types::*;

fn volume() -> Volume {
    Volume {
        dims: [16; 3],
        voxels: (0..4096).map(|i| (i % 97) as f32).collect(),
        first_slice: plane().geometry,
        slice_step: [0.0, 0.0, 1.0],
    }
}

fn plane() -> ReslicePlane {
    ReslicePlane {
        geometry: PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        },
        size: [16; 2],
    }
}

fn frame() -> Frame {
    Frame {
        width: 8,
        height: 8,
        pixels: Pixels::Gray((0..64).map(|i| i as f32).collect()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    }
}

fn params(image: &GpuImage) -> DisplayParams<'_> {
    DisplayParams {
        base: Layer {
            image,
            window: Window {
                center: 32.0,
                width: 64.0,
            },
            voi: VoiFunction::Linear,
            invert: false,
            clut: None,
            interpolation: Interpolation::Linear,
        },
        overlay: None,
        view: ViewTransform::fit([8, 8], 1.0, [8.0; 2]),
        background: [0.0; 3],
    }
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const LOST: RenderError = RenderError::DeviceLost;

#[test]
fn lost_device_gives_typed_errors_and_everything_can_be_rebuilt() {
    let Some((device, queue)) = common::device() else {
        return common::no_adapter();
    };
    let (data, frame) = (volume(), frame());
    let small_bricks = VolumeOptions {
        max_axis: Some(9),
        ..Default::default()
    };
    let bricks = |device, queue| {
        let slices = data.voxels.chunks(256);
        GpuVolume::from_slices(device, queue, &(&data).into(), small_bricks, slices, |_| {
            ControlFlow::Continue(())
        })
    };
    let whole = |device, queue| GpuVolume::upload(device, queue, &data, ScalarFormat::R32Float);
    let picture = |device, queue| {
        let image = GpuImage::upload(device, queue, &frame, Default::default())?;
        headless::render(device, queue, &params(&image), [8; 2], FORMAT)
    };
    let slice = |device, queue| {
        let v = bricks(device, queue)?;
        headless::reslice(device, queue, &v, &plane(), &Slab::THIN, 0.0)
    };

    assert!(!is_lost(&device));
    let before = (
        picture(&device, &queue).unwrap(),
        slice(&device, &queue).unwrap(),
    );
    let volumes = [
        whole(&device, &queue).unwrap(),
        bricks(&device, &queue).unwrap(),
    ];
    let image = GpuImage::upload(&device, &queue, &frame, Default::default()).unwrap();
    let renderer = Renderer::new(&device, &queue, FORMAT).unwrap();
    let mut slot = renderer.new_slot(&device);
    let prepare = |slot: &mut ViewSlot| {
        renderer.prepare(&device, &queue, slot, &params(&image), [0.0; 2], [8.0; 2])
    };
    prepare(&mut slot).unwrap();
    let reslicer = Reslicer::new(&device).unwrap();
    let target = ResliceTarget::new(&device, [16; 2]).unwrap();

    let caster = Raycaster::new(&device).unwrap();
    let mode = RayMode::Projection {
        mode: SlabMode::Max,
        outside: 0.0,
    };
    let camera = Camera::fit(
        &(&data).into(),
        ViewFrom::Anterior,
        Projection::Orthographic,
        [16; 2],
    );
    let view = caster.target(&device, &volumes[0], &mode, [16; 2]).unwrap();
    // Every shader exists before, and one picture is half done.
    let jobs = volumes
        .each_ref()
        .map(|v| RaycastJob::new(v, camera, mode.clone(), FULL));
    for job in &jobs {
        caster.submit_job(&device, &queue, job, &view).unwrap();
    }
    let mut passes = caster.start(&device, &queue, &jobs[0], &view).unwrap();

    // Lost in the middle of an upload.
    let slices = data.voxels.chunks(256);
    let shape = VolumeShape::from(&data);
    let interrupted =
        GpuVolume::from_slices(&device, &queue, &shape, Default::default(), slices, |p| {
            if p.slices == 5 {
                device.destroy();
            }
            ControlFlow::Continue(())
        });
    assert_eq!(interrupted.map(|_| ()), Err(LOST));
    assert!(is_lost(&device));

    // Objects made before, and new ones. Twice: before and after wgpu frees its resources,
    // which it does when polled.
    for _ in 0..2 {
        assert_eq!(prepare(&mut slot), Err(LOST));
        for v in &volumes {
            let job = ResliceJob::new(v, plane(), Slab::THIN);
            let mut encoder = device.create_command_encoder(&Default::default());
            assert_eq!(
                reslicer.encode_job(&device, &queue, &mut encoder, &job, &target),
                Err(LOST)
            );
            // What an application does with the rest of its frame must not panic either.
            queue.submit([encoder.finish()]);
            assert_eq!(
                reslicer.submit_job(&device, &queue, &job, &target),
                Err(LOST)
            );
        }
        assert_eq!(
            headless::read_values(&device, &queue, target.texture()),
            Err(LOST)
        );
        assert_eq!(passes.submit_next(&device, &queue).map(|_| ()), Err(LOST));
        for job in &jobs {
            assert_eq!(caster.submit_job(&device, &queue, job, &view), Err(LOST));
            let pick = caster.pick(&device, &queue, job, [16; 2], [7.5; 2]);
            assert_eq!(pick, Err(LOST));
        }
        // Shaders with a mask were not made before.
        let prepared = caster.prepare(&device, &queue, &volumes[0], true);
        assert_eq!(prepared.map(|_| ()), Err(LOST));
        assert_eq!(Raycaster::new(&device).map(|_| ()), Err(LOST));
        assert_eq!(
            caster
                .target(&device, &volumes[0], &mode, [4; 2])
                .map(|_| ()),
            Err(LOST)
        );
        let mask = VolumeMask::upload(&device, &queue, [16; 3], &[1; 256]);
        assert_eq!(mask.map(|_| ()), Err(LOST));
        assert_eq!(whole(&device, &queue).map(|_| ()), Err(LOST));
        assert_eq!(bricks(&device, &queue).map(|_| ()), Err(LOST));
        assert_eq!(picture(&device, &queue), Err(LOST));
        assert_eq!(slice(&device, &queue), Err(LOST));
        assert_eq!(
            Renderer::new(&device, &queue, FORMAT).map(|_| ()),
            Err(LOST)
        );
        assert_eq!(Reslicer::new(&device).map(|_| ()), Err(LOST));
        assert_eq!(ResliceTarget::new(&device, [4; 2]).map(|_| ()), Err(LOST));
        let clut = GpuClut::upload(&device, &queue, &Clut::hot());
        let mut unusable = renderer.new_slot(&device);
        let mut coloured = params(&image);
        coloured.base.clut = Some(&clut);
        assert_eq!(
            renderer.prepare(
                &device,
                &queue,
                &mut unusable,
                &coloured,
                [0.0; 2],
                [8.0; 2]
            ),
            Err(LOST)
        );
        assert!(!headless::self_check(&device, &queue).passed());
        let _ = device.poll(wgpu::PollType::Poll);
    }

    // The way back that lib.rs describes.
    drop((passes, caster, view));
    drop((volumes, image, renderer, slot, reslicer, target));
    assert_eq!(memory::used(), 0);
    let (device, queue) = common::device().unwrap();
    assert!(!is_lost(&device));
    let after = (
        picture(&device, &queue).unwrap(),
        slice(&device, &queue).unwrap(),
    );
    assert!(before == after);
}
