//! The memory budget is for the whole process, so this is a program with a single test.

mod common;

use std::ops::ControlFlow;
use viewer_render::*;
use viewer_types::*;

#[test]
fn budget_is_kept_and_given_back() {
    let Some((device, queue)) = common::device() else {
        return common::no_adapter();
    };
    let axial = PlaneGeometry {
        origin: [0.0; 3],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 1.0,
        row_spacing: 1.0,
    };
    let volume = Volume {
        dims: [32; 3],
        voxels: vec![1.0; 32 * 32 * 32].into(),
        first_slice: axial,
        slice_step: [0.0, 0.0, 1.0],
    };
    let frame = Frame {
        width: 100,
        height: 50,
        pixels: Pixels::Gray(vec![0.0; 5000].into()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: Some(VoiLut::new(0, vec![0u16; 300], 8, None).unwrap().into()),
    };
    let upload = || GpuVolume::upload(&device, &queue, &volume, ScalarFormat::R32Float);
    // Padding layers for OpenGL, see support.rs, make images larger there.
    let gl = u64::from(device.adapter_info().backend == wgpu::Backend::Gl);

    assert_eq!((memory::used(), memory::budget()), (0, None));
    let first = upload().unwrap();
    let whole = 4 * 32 * 32 * 32;
    assert_eq!((first.bytes(), memory::used()), (whole, whole));
    let copy = first.clone();
    drop(first);
    assert_eq!(memory::used(), whole);

    memory::set_budget(Some(2 * whole + 100));
    let second = upload().unwrap();
    assert_eq!(
        upload().map(|_| ()),
        Err(RenderError::OverBudget {
            what: "a volume",
            needed: whole,
            used: 2 * whole,
            budget: 2 * whole + 100,
        })
    );
    // Every other texture is counted too.
    assert!(matches!(
        GpuImage::upload(&device, &queue, &frame, Default::default()),
        Err(RenderError::OverBudget { .. })
    ));
    assert!(matches!(
        ResliceTarget::new(&device, [64, 64]),
        Err(RenderError::OverBudget { .. })
    ));
    // The refused ones left nothing behind.
    assert_eq!(memory::used(), 2 * whole);
    drop(second);
    let third = upload().unwrap();
    drop((copy, third));
    assert_eq!(memory::used(), 0);

    // The overlap of bricks costs memory as well: 17 instead of 16 per side.
    let options = VolumeOptions {
        max_axis: Some(17),
        ..Default::default()
    };
    let slices = || volume.voxels.chunks(32 * 32);
    let shape = VolumeShape::from(&volume);
    let split = GpuVolume::from_slices(&device, &queue, &shape, options, slices(), |_| {
        ControlFlow::Continue(())
    })
    .unwrap();
    assert_eq!(split.brick_count(), 8);
    // Voxels 0 to 16 and 16 to 31.
    assert_eq!(split.bytes(), 4 * (17 + 16) * (17 + 16) * (17 + 16));
    assert_eq!(memory::used(), split.bytes());
    drop(split);
    let cancelled = GpuVolume::from_slices(&device, &queue, &shape, options, slices(), |_| {
        assert!(memory::used() > 0);
        ControlFlow::Break(())
    });
    assert_eq!(cancelled.map(|_| ()), Err(RenderError::Cancelled));
    assert_eq!(memory::used(), 0);

    let target = ResliceTarget::new(&device, [64, 64]).unwrap();
    assert_eq!(memory::used(), 4 * 64 * 64 * (1 + gl));
    drop(target);
    let lut = 4 * 512;
    let image = GpuImage::upload(&device, &queue, &frame, Default::default()).unwrap();
    assert_eq!(memory::used(), 4 * 5000 * (1 + gl) + lut);

    // A view that shows the image keeps its texture, so it stays counted.
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let renderer = Renderer::new(&device, &queue, format).unwrap();
    let mut slot = renderer.new_slot(&device);
    let before = memory::used();
    let params = DisplayParams {
        base: Layer {
            image: &image,
            window: Window {
                center: 0.0,
                width: 1.0,
            },
            voi: VoiFunction::Linear,
            invert: false,
            clut: None,
            interpolation: Interpolation::Linear,
        },
        overlay: None,
        view: ViewTransform::fit([100, 50], 1.0, [100.0, 50.0]),
        background: [0.0; 3],
    };
    renderer
        .prepare(&device, &queue, &mut slot, &params, [0.0; 2], [100.0, 50.0])
        .unwrap();
    drop(image);
    assert_eq!(memory::used(), before);
    drop((slot, renderer));
    assert_eq!(memory::used(), 0);

    // Lowering the budget below what is in use refuses only what is new.
    let kept = upload().unwrap();
    memory::set_budget(Some(10));
    assert!(upload().is_err());
    assert_eq!(memory::used(), kept.bytes());
    memory::set_budget(None);
    assert!(upload().is_ok());
}
