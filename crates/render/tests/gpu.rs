//! Headless comparison of the shaders with the CPU reference and with analytic answers.
//! Every test returns early, with a notice on stderr, when the machine has no adapter. With
//! `VIEWER_REQUIRE_GPU=1` it fails instead, so that CI cannot pass without having drawn.

use std::sync::OnceLock;
use viewer_render::headless::{self, DISPLAY_TOLERANCE, floats, max_error};
use viewer_render::wgpu::{self, TextureFormat};
use viewer_render::*;
use viewer_types::*;

/// Worst absolute error of a reslice, for voxel values within ±1000.
const RESLICE_TOLERANCE: f64 = 0.05;

fn gpu() -> Option<&'static (wgpu::Device, wgpu::Queue)> {
    static GPU: OnceLock<Option<(wgpu::Device, wgpu::Queue)>> = OnceLock::new();
    let gpu = GPU.get_or_init(|| {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .ok()?;
        let gpu = adapter.request_device(&wgpu::DeviceDescriptor {
            // Nothing optional: the crate must not depend on FLOAT32_FILTERABLE.
            required_features: wgpu::Features::empty(),
            ..Default::default()
        });
        eprintln!("adapter: {:?}", adapter.get_info());
        Some(pollster::block_on(gpu).unwrap())
    });
    if gpu.is_none() {
        assert!(
            std::env::var_os("VIEWER_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "VIEWER_REQUIRE_GPU=1, but there is no wgpu adapter"
        );
        eprintln!("SKIPPED: no wgpu adapter on this machine");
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

fn frame(w: u32, h: u32, f: impl Fn(u32, u32) -> f32) -> Frame {
    Frame {
        width: w,
        height: h,
        pixels: Pixels::Gray((0..w * h).map(|i| f(i % w, i / w)).collect()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    }
}

fn wavy(w: u32, h: u32) -> Frame {
    frame(w, h, |x, y| {
        ((x as f32 * 0.7).sin() * (y as f32 * 0.4).cos() * 1000.0).round()
    })
}

struct Look<'a> {
    window: Window,
    voi: VoiFunction,
    invert: bool,
    clut: Option<&'a Clut>,
    interpolation: Interpolation,
}

impl Default for Look<'_> {
    fn default() -> Self {
        Self {
            window: Window {
                center: 40.0,
                width: 1200.0,
            },
            voi: VoiFunction::Linear,
            invert: false,
            clut: None,
            interpolation: Interpolation::Linear,
        }
    }
}

impl Look<'_> {
    fn layer<'b, I, C>(&self, image: &'b I, clut: Option<&'b C>) -> Layer<'b, I, C> {
        Layer {
            image,
            window: self.window,
            voi: self.voi,
            invert: self.invert,
            clut,
            interpolation: self.interpolation,
        }
    }
}

type Second<'a> = (&'a Frame, Look<'a>, Affine2, f32);

/// Renders on both sides and returns the worst difference over RGB.
fn difference(
    base: (&Frame, &Look),
    overlay: Option<&Second>,
    view: ViewTransform,
    size: [u32; 2],
    options: UploadOptions,
) -> f64 {
    let (device, queue) = gpu().unwrap();
    let upload = |f: &Frame| GpuImage::upload(device, queue, f, options).unwrap();
    let clut = |l: &Look| l.clut.map(|c| GpuClut::upload(device, queue, c));
    let (image, base_clut) = (upload(base.0), clut(base.1));
    let second = overlay.map(|o| (upload(o.0), clut(&o.1)));
    let background = [0.1, 0.2, 0.3];
    let on_gpu = DisplayParams {
        base: base.1.layer(&image, base_clut.as_ref()),
        overlay: overlay.zip(second.as_ref()).map(|(o, (i, c))| Overlay {
            layer: o.1.layer(i, c.as_ref()),
            pixel_from_base: o.2,
            opacity: o.3,
        }),
        view,
        background,
    };
    let on_cpu = DisplayParams {
        base: base.1.layer(base.0, base.1.clut),
        overlay: overlay.map(|o| Overlay {
            layer: o.1.layer(o.0, o.1.clut),
            pixel_from_base: o.2,
            opacity: o.3,
        }),
        view,
        background,
    };
    let raw = headless::render(device, queue, &on_gpu, size, TextureFormat::Rgba32Float).unwrap();
    let got = floats(&raw);
    assert!(
        got.iter().all(|v| v.is_finite()),
        "NaN or infinity on screen"
    );
    max_error(
        got.chunks(4).flat_map(|p| &p[..3]).map(|&v| v.into()),
        reference::render(&on_cpu, size)
            .unwrap()
            .into_iter()
            .flatten(),
    )
}

fn turned(image: [u32; 2], size: [u32; 2]) -> ViewTransform {
    let mut v = ViewTransform::fit(image, 1.4, size.map(f64::from));
    v.rotation = 0.37;
    v.flip_v = true;
    v.zoom *= 0.83;
    v.pan([3.3, -7.1]);
    v
}

const SIZE: [u32; 2] = [173, 131];

#[test]
fn display_matches_reference() {
    gpu_or_skip!();
    let hot = Clut::hot();
    let mut inverted = wavy(64, 48);
    inverted.inverted = true;
    for format in [ScalarFormat::R32Float, ScalarFormat::R16Float] {
        for f in [&wavy(64, 48), &inverted] {
            for invert in [false, true] {
                let look = Look {
                    invert,
                    ..Default::default()
                };
                let options = UploadOptions {
                    format,
                    max_tile: None,
                };
                let e = difference((f, &look), None, turned([64, 48], SIZE), SIZE, options);
                assert!(e <= DISPLAY_TOLERANCE, "{format:?} {invert}: {e}");
            }
        }
    }
    // Nearest neighbour gives one flat value per pixel, so even the colour lookup is exact.
    let look = Look {
        clut: Some(&hot),
        interpolation: Interpolation::Nearest,
        ..Default::default()
    };
    let f = wavy(64, 48);
    let e = difference(
        (&f, &look),
        None,
        turned([64, 48], SIZE),
        SIZE,
        Default::default(),
    );
    assert!(e <= DISPLAY_TOLERANCE, "clut: {e}");
}

#[test]
fn unit_zoom_shows_exact_window_values() {
    let (device, queue) = gpu_or_skip!();
    // Pixel (x, y) holds the integer x + 64 y, covering every value of a 12-bit window.
    let f = frame(64, 64, |x, y| (x + 64 * y) as f32);
    let image = GpuImage::upload(device, queue, &f, Default::default()).unwrap();
    let window = Window {
        center: 2048.0,
        width: 4096.0,
    };
    let look = Look {
        window,
        ..Default::default()
    };
    let params = DisplayParams {
        base: look.layer(&image, None),
        overlay: None,
        view: ViewTransform::fit([64, 64], 1.0, [64.0; 2]),
        background: [0.0; 3],
    };
    let raw = headless::render(device, queue, &params, [64; 2], TextureFormat::Rgba32Float);
    let got = floats(&raw.unwrap());
    let e = max_error(
        got.iter().step_by(4).map(|&v| v.into()),
        (0..4096).map(|v| window.linear(v.into())),
    );
    assert!(e <= 1e-6, "{e}");
    // Eight-bit targets must hold the same code values. A plain target is correctly rounded.
    // An sRGB one goes through the GPU's fixed-function encoder, which is less exact: an
    // Apple M4 is up to 0.84 code values off, even where the curve is a straight line.
    for (format, tolerance) in [
        (TextureFormat::Rgba8Unorm, 0.55),
        (TextureFormat::Rgba8UnormSrgb, 1.0),
    ] {
        let raw = headless::render(device, queue, &params, [64; 2], format).unwrap();
        let e = max_error(
            raw.iter().step_by(4).map(|&v| v.into()),
            (0..4096).map(|v| window.linear(v.into()) * 255.0),
        );
        assert!(e <= tolerance, "{format:?}: {e} code values");
    }
}

/// Values on, just beside and far from the edges of narrow windows, compared directly with
/// `Window::apply`.
#[test]
fn narrow_and_zero_widths_match_window_apply() {
    let (device, queue) = gpu_or_skip!();
    let f = frame(64, 64, |x, y| (x + 64 * y) as f32 / 512.0 - 4.0);
    let Pixels::Gray(values) = &f.pixels else {
        unreachable!()
    };
    let image = GpuImage::upload(device, queue, &f, Default::default()).unwrap();
    for voi in [
        VoiFunction::Linear,
        VoiFunction::LinearExact,
        VoiFunction::Sigmoid,
    ] {
        for width in [-1.0, 0.0, 1e-30, 0.001, 0.25, 0.5, 1.0, 1.5, 3.0] {
            // Too narrow for f32: the shader has a step there, without the one value of 0.5.
            if voi == VoiFunction::Sigmoid && width == 1e-30 {
                continue;
            }
            for center in [0.0, 0.25, 1.0] {
                let window = Window { center, width };
                let look = Look {
                    window,
                    voi,
                    ..Default::default()
                };
                for interpolation in [Interpolation::Nearest, Interpolation::Linear] {
                    let mut layer = look.layer(&image, None);
                    layer.interpolation = interpolation;
                    let params = DisplayParams {
                        base: layer,
                        overlay: None,
                        view: ViewTransform::fit([64, 64], 1.0, [64.0; 2]),
                        background: [0.0; 3],
                    };
                    let format = TextureFormat::Rgba32Float;
                    let raw = headless::render(device, queue, &params, [64; 2], format).unwrap();
                    let e = max_error(
                        floats(&raw).iter().step_by(4).map(|&v| v.into()),
                        values.iter().map(|&v| window.apply(voi, v.into()).unwrap()),
                    );
                    assert!(
                        e <= DISPLAY_TOLERANCE,
                        "{voi:?} {window:?} {interpolation:?}: {e}"
                    );
                }
            }
        }
    }
}

/// Every value from below the first to above the last entry of tables that jump up and down,
/// at one screen pixel for each image pixel.
#[test]
fn voi_lut_gives_the_exact_entries() {
    let (device, queue) = gpu_or_skip!();
    let zigzag = |n: u32, top: u32| -> Vec<u16> {
        (0..n).map(|i| (i * 40_503 % (top + 1)) as u16).collect()
    };
    for (first, count, bits) in [
        (-1000, 2001, 10),
        (-32_768, 65_536, 16),
        (5, 1, 8),
        (0, 257, 16),
    ] {
        let lut = VoiLut::new(first, zigzag(count, (1 << bits) - 1), bits, None).unwrap();
        let mut f = frame(256, 260, |x, y| (x + 256 * y) as f32 + first as f32 - 100.0);
        f.voi_lut = Some(lut.clone().into());
        let image = GpuImage::upload(device, queue, &f, Default::default()).unwrap();
        let look = Look {
            voi: VoiFunction::Lut,
            interpolation: Interpolation::Nearest,
            // Not used, so not checked either.
            window: Window {
                center: f64::NAN,
                width: 0.0,
            },
            ..Default::default()
        };
        let params = DisplayParams {
            base: look.layer(&image, None),
            overlay: None,
            view: ViewTransform::fit([256, 260], 1.0, [256.0, 260.0]),
            background: [0.0; 3],
        };
        let format = TextureFormat::Rgba32Float;
        let raw = headless::render(device, queue, &params, [256, 260], format).unwrap();
        // The table again, without the code under test.
        let expected = (0..256 * 260).map(|i| {
            let entry = (i - 100).clamp(0, i64::from(count) - 1) as usize;
            f64::from(lut.entries()[entry]) / f64::from((1u32 << bits) - 1)
        });
        let e = max_error(floats(&raw).iter().step_by(4).map(|&v| v.into()), expected);
        assert!(e <= 1e-6, "{first} {count} {bits}: {e}");
    }
}

#[test]
fn sigmoid_and_lut_match_reference() {
    let (device, queue) = gpu_or_skip!();
    let view = turned([64, 48], SIZE);
    // Half a sine wave: smooth, as interpolation multiplies position errors by the slope.
    let table: Vec<u16> = (0..1500)
        .map(|i| ((f64::from(i) / 1500.0 * std::f64::consts::PI).sin() * 4095.0) as u16)
        .collect();
    let mut ct = wavy(64, 48);
    ct.voi_lut = Some(VoiLut::new(-700, table, 12, None).unwrap().into());
    let hot = Clut::hot();
    let mut pet = frame(20, 15, |x, y| ((x * y) % 23) as f32 * 40.0);
    pet.voi_lut = Some(
        VoiLut::new(0, (0..1000u16).collect::<Vec<_>>(), 10, None)
            .unwrap()
            .into(),
    );
    let map = Affine2 {
        m: [[0.25, 0.02], [-0.02, 0.25]],
        t: [1.03, 0.52],
    };
    for invert in [false, true] {
        for voi in [VoiFunction::Sigmoid, VoiFunction::Lut] {
            let look = Look {
                voi,
                invert,
                ..Default::default()
            };
            let e = difference((&ct, &look), None, view, SIZE, Default::default());
            assert!(e <= DISPLAY_TOLERANCE, "{voi:?}: {e}");
            // Two different tables at once.
            let over = Look {
                voi: VoiFunction::Lut,
                clut: Some(&hot),
                interpolation: Interpolation::Nearest,
                ..Default::default()
            };
            let second = (&pet, over, map, 0.6);
            let e = difference((&ct, &look), Some(&second), view, SIZE, Default::default());
            assert!(e <= DISPLAY_TOLERANCE, "fused {voi:?}: {e}");
        }
    }

    // Another table for the same upload.
    let look = Look {
        voi: VoiFunction::Lut,
        ..Default::default()
    };
    let white = VoiLut::new(0, [255u16], 8, None).unwrap();
    let image = GpuImage::upload(device, queue, &ct, Default::default()).unwrap();
    let image = image.with_voi_lut(device, queue, &white).unwrap();
    let show = |image: &GpuImage| {
        let params = DisplayParams {
            base: look.layer(image, None),
            overlay: None,
            view: ViewTransform::fit([64, 48], 1.0, [64.0, 48.0]),
            background: [0.0; 3],
        };
        headless::render(device, queue, &params, [64, 48], TextureFormat::Rgba8Unorm)
    };
    assert!(show(&image).unwrap().iter().all(|v| *v == 255));

    // Without a table there is nothing to show, except for colour, which ignores it.
    let bare = wavy(64, 48);
    let plain = GpuImage::upload(device, queue, &bare, Default::default()).unwrap();
    assert_eq!(show(&plain), Err(RenderError::MissingVoiLut));
    let on_cpu = DisplayParams {
        base: look.layer(&bare, None),
        overlay: None,
        view,
        background: [0.0; 3],
    };
    assert_eq!(
        reference::render(&on_cpu, SIZE),
        Err(RenderError::MissingVoiLut)
    );
    let colour = Frame {
        pixels: Pixels::Rgba8(vec![9; 64 * 48 * 4].into()),
        ..wavy(64, 48)
    };
    let colour = GpuImage::upload(device, queue, &colour, Default::default()).unwrap();
    assert!(show(&colour).is_ok());
}

#[test]
fn tiles_are_seamless() {
    let (device, queue) = gpu_or_skip!();
    let f = wavy(101, 67);
    let options = UploadOptions {
        max_tile: Some(16),
        ..Default::default()
    };
    let image = GpuImage::upload(device, queue, &f, options).unwrap();
    assert_eq!(image.tile_count(), 7 * 5);
    let e = difference(
        (&f, &Look::default()),
        None,
        turned([101, 67], SIZE),
        SIZE,
        options,
    );
    assert!(e <= DISPLAY_TOLERANCE, "{e}");
}

/// Wider than the 8192 default limit, so it has to be tiled for real.
#[test]
fn image_beyond_the_texture_limit_is_tiled() {
    let (device, queue) = gpu_or_skip!();
    let f = frame(20_000, 3, |x, _| (x % 1000) as f32);
    let image = GpuImage::upload(device, queue, &f, Default::default()).unwrap();
    assert!(image.tile_count() > 1);
    let mut view = ViewTransform::fit([20_000, 3], 1.0, [173.0, 131.0]);
    for x in [0.0, 9_999.0, 19_990.0] {
        view.center[0] = x;
        view.zoom = 5.0;
        let look = Look::default();
        let e = difference((&f, &look), None, view, SIZE, Default::default());
        assert!(e <= DISPLAY_TOLERANCE, "at {x}: {e}");
    }
}

#[test]
fn fusion_and_colour_match_reference() {
    gpu_or_skip!();
    let ct = wavy(64, 48);
    let pet = frame(20, 15, |x, y| ((x * y) % 23) as f32 / 4.0);
    // Transparent at the bottom, so cold areas leave the CT alone.
    let mut hot = Clut::hot();
    for (i, entry) in hot.0.iter_mut().enumerate() {
        entry[3] = i as u8;
    }
    let pet_look = Look {
        window: Window {
            center: 2.0,
            width: 4.0,
        },
        voi: VoiFunction::LinearExact,
        clut: Some(&hot),
        interpolation: Interpolation::Nearest,
        ..Default::default()
    };
    let map = Affine2 {
        m: [[0.25, 0.02], [-0.02, 0.25]],
        t: [1.03, 0.52],
    };
    let view = turned([64, 48], SIZE);
    let second = (&pet, pet_look, map, 0.6);
    let ct_look = Look::default();
    let e = difference(
        (&ct, &ct_look),
        Some(&second),
        view,
        SIZE,
        Default::default(),
    );
    assert!(e <= DISPLAY_TOLERANCE, "fusion: {e}");

    let rgb = Frame {
        pixels: Pixels::Rgba8(
            (0..64 * 48 * 4)
                .map(|i| {
                    if i % 4 == 3 {
                        255
                    } else {
                        (i * 37 % 256) as u8
                    }
                })
                .collect(),
        ),
        ..wavy(64, 48)
    };
    let e = difference((&rgb, &ct_look), None, view, SIZE, Default::default());
    assert!(e <= DISPLAY_TOLERANCE, "rgb: {e}");
}

/// The slot is reused with a new window and the same uploaded image, inside an offset
/// viewport like the one a docked pane gets.
#[test]
fn window_change_reuses_the_upload_and_origin_is_honoured() {
    let (device, queue) = gpu_or_skip!();
    let f = wavy(40, 40);
    let image = GpuImage::upload(device, queue, &f, Default::default()).unwrap();
    let renderer = Renderer::new(device, queue, TextureFormat::Rgba32Float).unwrap();
    let mut slot = renderer.new_slot(device);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 100,
            height: 90,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = ViewTransform::fit([40, 40], 1.0, [60.0, 50.0]);
    for width in [300.0, 1500.0] {
        let look = Look {
            window: Window { center: 0.0, width },
            ..Default::default()
        };
        let params = DisplayParams {
            base: look.layer(&image, None),
            overlay: None,
            view,
            background: [0.0; 3],
        };
        renderer
            .prepare(
                device,
                queue,
                &mut slot,
                &params,
                [30.0, 20.0],
                [60.0, 50.0],
            )
            .unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let target = texture.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            pass.set_viewport(30.0, 20.0, 60.0, 50.0, 0.0, 1.0);
            renderer.draw(&mut pass, &slot);
        }
        queue.submit([encoder.finish()]);
        let got = floats(&headless::read_texture(device, queue, &texture).unwrap());
        let on_cpu = DisplayParams {
            base: look.layer(&f, None),
            overlay: None,
            view,
            background: [0.0; 3],
        };
        let expected = reference::render(&on_cpu, [60, 50]).unwrap();
        let inside = (0..50 * 60).map(|i| got[4 * ((i / 60 + 20) * 100 + i % 60 + 30)]);
        let e = max_error(inside.map(f64::from), expected.iter().map(|p| p[0]));
        assert!(e <= DISPLAY_TOLERANCE, "width {width}: {e}");
    }
}

fn reslice_plane(size: [u32; 2]) -> ReslicePlane {
    let (s, c) = 0.5f64.sin_cos();
    ReslicePlane {
        geometry: PlaneGeometry {
            origin: [2.0, 6.0, 4.0],
            row_dir: [c, s, 0.0],
            col_dir: [-s * 0.8, c * 0.8, 0.6],
            col_spacing: 0.7,
            row_spacing: 0.9,
        },
        size,
    }
}

/// Oblique slices, 1 mm by 1.5 mm pixels, and a sheared slice step as from a tilted gantry.
fn volume(f: impl Fn(Vec3) -> f64) -> Volume {
    let first_slice = PlaneGeometry {
        origin: [-10.0, -12.0, -5.0],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 1.0,
        row_spacing: 1.5,
    };
    let (dims, step) = ([50u32, 40, 30], [0.0, 0.4, 2.0]);
    let mut voxels = Vec::new();
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let p = first_slice.pixel_to_patient(x.into(), y.into());
                let p = std::array::from_fn(|i| p[i] + step[i] * f64::from(z));
                voxels.push(f(p) as f32);
            }
        }
    }
    Volume {
        dims,
        voxels: voxels.into(),
        first_slice,
        slice_step: step,
    }
}

/// Trilinear interpolation reproduces a linear field exactly, so the answer is known without
/// any reference code: the field itself, shifted by half the slab for MIP and MinIP.
#[test]
fn reslice_of_a_linear_field_is_analytic() {
    let (device, queue) = gpu_or_skip!();
    let gradient = [7.0, -4.0, 9.0];
    let field = |p: Vec3| dot(p, gradient) + 30.0;
    let v = GpuVolume::upload(device, queue, &volume(field), ScalarFormat::R32Float).unwrap();
    let plane = reslice_plane([20, 16]);
    let lean = dot(plane.geometry.normal(), gradient).abs();
    for (mode, thickness, samples, shift) in [
        (SlabMode::Mean, 0.0, 1, 0.0),
        (SlabMode::Mean, 6.0, 13, 0.0),
        (SlabMode::Max, 6.0, 13, 3.0 * lean),
        (SlabMode::Min, 6.0, 13, -3.0 * lean),
    ] {
        let slab = Slab {
            mode,
            thickness,
            samples,
        };
        let got = headless::reslice(device, queue, &v, &plane, &slab, -1.0).unwrap();
        let expected = (0..20 * 16).map(|i| {
            let p = plane
                .geometry
                .pixel_to_patient((i % 20).into(), (i / 20).into());
            field(p) + shift
        });
        let e = max_error(got.into_iter().map(f64::from), expected);
        assert!(e <= RESLICE_TOLERANCE, "{slab:?}: {e}");
    }
}

/// A plane much larger than the volume, over data with sharp detail.
#[test]
fn reslice_matches_reference_across_the_volume_edge() {
    let (device, queue) = gpu_or_skip!();
    let data = volume(|p| (p[0] * 1.3).sin() * (p[1] * 0.9).cos() * (p[2] * 0.7).sin() * 1000.0);
    let v = GpuVolume::upload(device, queue, &data, ScalarFormat::R32Float).unwrap();
    let mut plane = reslice_plane([120, 90]);
    plane.geometry.origin = [-25.3, -30.1, -12.7];
    for mode in [SlabMode::Mean, SlabMode::Max, SlabMode::Min] {
        let slab = Slab {
            mode,
            thickness: 4.3,
            samples: 6,
        };
        let got = headless::reslice(device, queue, &v, &plane, &slab, -2000.0).unwrap();
        assert!(got.contains(&-2000.0) && got.iter().any(|&x| x > -1000.0));
        let expected = reference::reslice(&data, &plane, &slab, -2000.0).unwrap();
        let e = max_error(got.into_iter().map(f64::from), expected);
        assert!(e <= RESLICE_TOLERANCE, "{mode:?}: {e}");
    }
}

#[test]
fn bad_input_gives_typed_errors() {
    let (device, queue) = gpu_or_skip!();
    let upload = |f: &Frame, o| GpuImage::upload(device, queue, f, o).map(|_| ());
    let half = UploadOptions {
        format: ScalarFormat::R16Float,
        max_tile: None,
    };
    assert_eq!(
        upload(&frame(0, 4, |_, _| 0.0), half),
        Err(RenderError::Empty([0, 4, 1]))
    );
    let mut short = wavy(8, 8);
    short.width = 9;
    assert!(matches!(
        upload(&short, half),
        Err(RenderError::BufferSize { expected: 72, .. })
    ));
    assert_eq!(
        upload(
            &frame(4, 4, |x, y| if x == y && x == 2 { f32::NAN } else { 0.0 }),
            half
        ),
        Err(RenderError::NonFinite { index: 10 })
    );
    let large = frame(4, 4, |_, _| 70_000.0);
    assert!(matches!(
        upload(&large, half),
        Err(RenderError::OutOfHalfRange { index: 0, .. })
    ));
    assert_eq!(upload(&large, Default::default()), Ok(()));
    let tiny_tiles = UploadOptions {
        max_tile: Some(1),
        ..Default::default()
    };
    assert!(matches!(
        upload(&wavy(64, 64), tiny_tiles),
        Err(RenderError::TooLarge { .. })
    ));

    let max = device.limits().max_texture_dimension_3d;
    let mut long = volume(|_| 0.0);
    long.dims = [max + 1, 1, 1];
    long.voxels = vec![0.0; max as usize + 1].into();
    assert!(matches!(
        GpuVolume::upload(device, queue, &long, ScalarFormat::R32Float),
        Err(RenderError::TooLarge { what: "volume", .. })
    ));
    let mut flat = volume(|_| 0.0);
    flat.slice_step = [1.0, 1.0, 0.0];
    let flat = GpuVolume::upload(device, queue, &flat, ScalarFormat::R32Float).unwrap();
    assert_eq!(
        headless::reslice(
            device,
            queue,
            &flat,
            &reslice_plane([4, 4]),
            &Slab::THIN,
            0.0
        ),
        Err(RenderError::DegenerateGeometry)
    );

    let image = GpuImage::upload(device, queue, &wavy(8, 8), Default::default()).unwrap();
    let mut look = Look::default();
    look.window.center = f64::NAN;
    let params = DisplayParams {
        base: look.layer(&image, None),
        overlay: None,
        view: ViewTransform::fit([8, 8], 1.0, [8.0; 2]),
        background: [0.0; 3],
    };
    assert_eq!(
        headless::render(device, queue, &params, [8; 2], TextureFormat::Rgba8Unorm),
        Err(RenderError::InvalidWindow)
    );
}

#[test]
fn self_check_passes() {
    let (device, queue) = gpu_or_skip!();
    let check = headless::self_check(device, queue);
    eprintln!("{check}");
    assert!(check.passed(), "{check:?}");
}

/// What an adapter without R32Float targets would do.
#[test]
fn half_precision_reslice() {
    let (device, queue) = gpu_or_skip!();
    let reslicer = Reslicer::with_format(device, ScalarFormat::R16Float).unwrap();
    let slice = |data: &Volume, target: &ResliceTarget| {
        let v = GpuVolume::upload(device, queue, data, ScalarFormat::R32Float).unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        let plane = reslice_plane([40, 30]);
        reslicer.encode(
            device,
            queue,
            &mut encoder,
            &v,
            &plane,
            &Slab::THIN,
            -2000.0,
            target,
        )?;
        queue.submit([encoder.finish()]);
        headless::read_values(device, queue, target.texture())
    };
    let target = ResliceTarget::with_format(device, [40, 30], ScalarFormat::R16Float).unwrap();
    // The range of 12-bit CT.
    let ct = volume(|p| (p[0] * 1.3).sin() * (p[1] * 0.9).cos() * 2047.0 + 1024.0);
    let got = slice(&ct, &target).unwrap();
    let expected = reference::reslice(&ct, &reslice_plane([40, 30]), &Slab::THIN, -2000.0);
    let e = max_error(got.into_iter().map(f64::from), expected.unwrap());
    assert!(e <= HALF_TOLERANCE * 4094.0 && e > 0.0, "{e}");

    // PET in Bq/ml does not fit.
    let pet = volume(|p| p[0].abs() * 1e4);
    assert!(matches!(
        slice(&pet, &target),
        Err(RenderError::Unsupported { .. })
    ));
    let full = ResliceTarget::new(device, [40, 30]).unwrap();
    assert_eq!(full.texture().format(), TextureFormat::R32Float);
    assert!(matches!(
        slice(&ct, &full),
        Err(RenderError::Unsupported { .. })
    ));
}

/// Formats that no adapter can render to stand in for those that OpenGL cannot.
#[test]
fn unsupported_targets_are_typed_errors() {
    let (device, queue) = gpu_or_skip!();
    for format in [TextureFormat::Rgb9e5Ufloat, TextureFormat::Rgba8Snorm] {
        assert!(matches!(
            Renderer::new(device, queue, format).map(|_| ()),
            Err(RenderError::Unsupported { .. })
        ));
        let image = GpuImage::upload(device, queue, &wavy(8, 8), Default::default()).unwrap();
        let params = DisplayParams {
            base: Look::default().layer(&image, None),
            overlay: None,
            view: ViewTransform::fit([8, 8], 1.0, [8.0; 2]),
            background: [0.0; 3],
        };
        assert!(matches!(
            headless::render(device, queue, &params, [8; 2], format),
            Err(RenderError::Unsupported { .. })
        ));
    }
}
