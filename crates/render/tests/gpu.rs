//! Headless comparison of the shaders with the CPU reference and with analytic answers.
//! Every test returns early, with a notice on stderr, when the machine has no adapter. With
//! `VIEWER_REQUIRE_GPU=1` it fails instead, so that CI cannot pass without having drawn.

mod common;

use std::ops::ControlFlow;
use std::sync::OnceLock;
use viewer_render::headless::{self, DISPLAY_TOLERANCE, floats, max_error};
use viewer_render::wgpu::{self, TextureFormat};
use viewer_render::*;
use viewer_types::slab::Samples;
use viewer_types::*;

/// Worst absolute error of a reslice, for voxel values within ±1000.
const RESLICE_TOLERANCE: f64 = 0.05;
/// The same between neighbours that differ by up to 2000, where rounding a position by one
/// 65536th of a voxel is already 0.03 per axis.
const NOISE_TOLERANCE: f64 = 0.1;
/// Between one texture and bricks, for the same values. Both do the same arithmetic, but a
/// shader compiler may round the two differently.
const SEAM_TOLERANCE: f64 = 0.05;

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
            samples: Samples::Even(samples),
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
            samples: Samples::Even(6),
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
    // More than 16 bricks.
    long.dims = [max * 16, 1, 1];
    long.voxels = vec![0.0; max as usize * 16].into();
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

/// A colour table would show what half precision loses.
#[test]
fn no_results_in_half_precision() {
    let (device, _) = gpu_or_skip!();
    let refused = |e: Option<RenderError>| matches!(e, Some(RenderError::Unsupported { .. }));
    let half = ScalarFormat::R16Float;
    assert!(refused(Reslicer::with_format(device, half).err()));
    assert!(refused(
        ResliceTarget::with_format(device, [4, 3], half).err()
    ));
}

/// What an adapter of OpenGL does with PET in Bq/ml: the result has every value of the volume,
/// and the display shows it as it would show floats, below and above another image.
#[test]
fn reslice_as_bits_is_exact() {
    let (device, queue) = gpu_or_skip!();
    let size = [40, 30];
    let plane = reslice_plane(size);
    let pet = volume(|p| (p[0] * 0.4).sin().abs() * (p[1] * 0.3).cos().abs() * 250_000.0 + 0.3);
    let on_gpu = GpuVolume::upload(device, queue, &pet, ScalarFormat::R32Float).unwrap();
    let slab = Slab {
        mode: SlabMode::Mean,
        thickness: 4.0,
        samples: Samples::Even(5),
    };
    let reslicer = Reslicer::with_format(device, ScalarFormat::R32Uint).unwrap();
    let mut made = Vec::new();
    for slab in [Slab::THIN, slab] {
        let target = ResliceTarget::with_format(device, size, ScalarFormat::R32Uint).unwrap();
        assert_eq!(target.texture().format(), TextureFormat::R32Uint);
        let job = ResliceJob {
            outside: -1e30,
            ..ResliceJob::new(&on_gpu, plane, slab)
        };
        reslicer.submit_job(device, queue, &job, &target).unwrap();
        let got = headless::read_values(device, queue, target.texture()).unwrap();
        let expected = reference::reslice(&pet, &plane, &slab, -1e30).unwrap();
        let is_outside = |v: f64| v < -1e29;
        let mut inside = 0;
        for (got, wanted) in got.iter().zip(&expected) {
            let got = f64::from(*got);
            assert_eq!(is_outside(got), is_outside(*wanted));
            if !is_outside(got) {
                inside += 1;
                // As for values up to 1000, but in proportion.
                let far = (got - wanted).abs();
                assert!(far <= RESLICE_TOLERANCE * 250.0, "{got} {wanted}");
            }
        }
        assert!(inside > 200, "{inside}");
        made.push((target, got));
    }

    let floats_of = |i: usize| {
        frame(size[0], size[1], |x, y| {
            made[i].1[(y * size[0] + x) as usize]
        })
    };
    let frames = [floats_of(0), floats_of(1)];
    let floats = frames
        .each_ref()
        .map(|f| GpuImage::upload(device, queue, f, Default::default()).unwrap());
    let bits = [made[0].0.image(), made[1].0.image()];
    let hot = Clut::hot();
    let on_gpu = GpuClut::upload(device, queue, &hot);
    let window = Window {
        center: 100_000.0,
        width: 180_000.0,
    };
    for interpolation in [Interpolation::Nearest, Interpolation::Linear] {
        let look = |clut| Look {
            window,
            interpolation,
            clut,
            ..Default::default()
        };
        let view = turned(size, SIZE);
        fn pair<'a, I, C>(
            looks: [&Look; 2],
            images: [&'a I; 2],
            clut: &'a C,
            view: ViewTransform,
        ) -> DisplayParams<'a, I, C> {
            DisplayParams {
                base: looks[0].layer(images[0], None),
                overlay: Some(Overlay {
                    layer: looks[1].layer(images[1], Some(clut)),
                    pixel_from_base: Affine2::IDENTITY,
                    opacity: 0.6,
                }),
                view,
                background: [0.1, 0.2, 0.3],
            }
        }
        let (grey, colour) = (look(None), look(Some(&hot)));
        let looks = [&grey, &colour];
        let expected = pair(looks, [&frames[0], &frames[1]], &hot, view);
        let expected = reference::render(&expected, SIZE).unwrap();
        for images in [
            [bits[0], bits[1]],
            [&floats[0], bits[1]],
            [bits[0], &floats[1]],
        ] {
            let params = pair(looks, images, &on_gpu, view);
            let format = TextureFormat::Rgba8Unorm;
            let shown = headless::render(device, queue, &params, SIZE, format).unwrap();
            let wrong = shown.chunks(4).zip(&expected).filter(|(got, wanted)| {
                let near = |(g, w): (&u8, &f64)| (f64::from(*g) - w * 255.0).abs() <= 1.5;
                !got.iter().zip(*wanted).all(near)
            });
            // Rounding may pick the next entry of the colours.
            assert!(wrong.count() * 500 <= expected.len(), "{interpolation:?}");
        }
    }
}

/// Volumes and images are floats.
#[test]
fn bits_are_only_for_targets() {
    let (device, queue) = gpu_or_skip!();
    let options = UploadOptions {
        format: ScalarFormat::R32Uint,
        max_tile: None,
    };
    let image = GpuImage::upload(device, queue, &wavy(8, 8), options);
    assert!(matches!(image, Err(RenderError::Unsupported { .. })));
    let data = volume(|_| 1.0);
    let volume = GpuVolume::upload(device, queue, &data, ScalarFormat::R32Uint);
    assert!(matches!(volume, Err(RenderError::Unsupported { .. })));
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

/// [`headless::reslice`] with one [`Reslicer`] for all calls, because Direct3D compiles the
/// shader for bricks slowly.
fn resliced(volume: &GpuVolume, plane: &ReslicePlane, slab: &Slab) -> Vec<f32> {
    static RESLICER: OnceLock<Reslicer> = OnceLock::new();
    let (device, queue) = gpu().unwrap();
    let reslicer = RESLICER.get_or_init(|| Reslicer::new(device).unwrap());
    let target = ResliceTarget::new(device, plane.size).unwrap();
    let job = ResliceJob {
        outside: -2000.0,
        ..ResliceJob::new(volume, *plane, *slab)
    };
    reslicer.submit_job(device, queue, &job, &target).unwrap();
    headless::read_values(device, queue, target.texture()).unwrap()
}

/// Different at every voxel, within ±1000.
fn noise(i: u32) -> f32 {
    (i.wrapping_mul(2_654_435_761) >> 12) as f32 % 2000.0 - 1000.0
}

fn noisy(dims: [u32; 3]) -> Volume {
    Volume {
        dims,
        voxels: (0..dims.iter().product()).map(noise).collect(),
        ..volume(|_| 0.0)
    }
}

fn in_bricks(data: &Volume, options: VolumeOptions) -> GpuVolume {
    let (device, queue) = gpu().unwrap();
    let slice = (data.dims[0] * data.dims[1]) as usize;
    GpuVolume::from_slices(
        device,
        queue,
        &data.into(),
        options,
        // Several at once, as in the viewer: the parts of a slice are not beside each other then.
        data.voxels.chunks(slice * 7),
        |_| ControlFlow::Continue(()),
    )
    .unwrap()
}

/// Up to `axis` voxels per brick.
fn bricks_of(axis: u32) -> VolumeOptions {
    VolumeOptions {
        max_axis: Some(axis),
        ..Default::default()
    }
}

struct Random(u64);

impl Random {
    /// 0 to 1.
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as f64 / (1u64 << 31) as f64
    }

    fn unit(&mut self) -> Vec3 {
        loop {
            let v: Vec3 = std::array::from_fn(|_| self.next() * 2.0 - 1.0);
            let n = dot(v, v).sqrt();
            if n > 0.1 && n < 1.0 {
                return v.map(|x| x / n);
            }
        }
    }

    /// A plane in any direction with `centre` in its middle.
    fn plane(&mut self, centre: Vec3, spacing: f64, size: [u32; 2]) -> ReslicePlane {
        let row_dir = self.unit();
        let col_dir = loop {
            let c = cross(row_dir, self.unit());
            let n = dot(c, c).sqrt();
            if n > 0.1 {
                break c.map(|x| x / n);
            }
        };
        let half = size.map(|n| f64::from(n - 1) / 2.0 * spacing);
        ReslicePlane {
            geometry: PlaneGeometry {
                origin: std::array::from_fn(|i| {
                    centre[i] - row_dir[i] * half[0] - col_dir[i] * half[1]
                }),
                row_dir,
                col_dir,
                col_spacing: spacing,
                row_spacing: spacing,
            },
            size,
        }
    }
}

fn patient(data: &Volume, voxel: Vec3) -> Vec3 {
    let p = data.first_slice.pixel_to_patient(voxel[0], voxel[1]);
    std::array::from_fn(|i| p[i] + data.slice_step[i] * voxel[2])
}

/// Whether a sample of a pixel is so close to the edge of the volume that rounding decides if
/// it counts. For volumes with the geometry of [`volume`], solved by hand.
fn on_edge(data: &Volume, plane: &ReslicePlane, slab: &Slab, pixel: usize) -> bool {
    let g = &plane.geometry;
    let width = plane.size[0] as usize;
    let p = g.pixel_to_patient((pixel % width) as f64, (pixel / width) as f64);
    let gap = slab.thickness / f64::from((slab.samples.count() - 1).max(1));
    // Of positions in voxels, with some room.
    let rounding = 1e-4 + slab.thickness * 1e-6;
    (0..slab.samples.count()).any(|k| {
        let t = (f64::from(k) - f64::from(slab.samples.count() - 1) / 2.0) * gap;
        let q: Vec3 = std::array::from_fn(|i| p[i] + g.normal()[i] * t);
        let z = (q[2] + 5.0) / 2.0;
        let v = [q[0] + 10.0, (q[1] + 12.0 - 0.4 * z) / 1.5, z];
        (0..3).any(|i| {
            let high = f64::from(data.dims[i]) - 0.5;
            (v[i] + 0.5).abs() < rounding || (v[i] - high).abs() < rounding
        })
    })
}

/// Worst difference from the CPU, without the pixels of [`on_edge`], of which there must be few.
fn cpu_error(data: &Volume, plane: &ReslicePlane, slab: &Slab, got: &[f32], tolerance: f64) -> f64 {
    let expected = reference::reslice(data, plane, slab, -2000.0).unwrap();
    let (mut worst, mut left_out) = (0.0f64, 0);
    for (i, (g, e)) in got.iter().zip(&expected).enumerate() {
        let error = (f64::from(*g) - e).abs();
        if error <= tolerance {
            worst = worst.max(error);
        } else if on_edge(data, plane, slab, i) {
            left_out += 1;
        } else {
            worst = worst.max(error);
        }
    }
    assert!(left_out * 100 <= got.len(), "{left_out} pixels on the edge");
    worst
}

/// Worst differences of a volume in bricks, from the same in one texture and from the CPU.
#[derive(Default)]
struct Worst {
    whole: f64,
    reference: f64,
}

impl Worst {
    fn compare(&mut self, data: &Volume, bricks: &GpuVolume, plane: &ReslicePlane, slab: &Slab) {
        let (device, queue) = gpu().unwrap();
        let slice = |v| resliced(v, plane, slab);
        let whole = GpuVolume::upload(device, queue, data, ScalarFormat::R32Float).unwrap();
        assert_eq!(whole.brick_count(), 1);
        let (split, whole) = (slice(bricks), slice(&whole));
        self.reference = self
            .reference
            .max(cpu_error(data, plane, slab, &split, NOISE_TOLERANCE));
        let split = split.into_iter().map(f64::from);
        self.whole = self
            .whole
            .max(max_error(split, whole.into_iter().map(f64::from)));
    }

    fn check(&self, name: &str) {
        eprintln!(
            "{name}: split - whole {:.1e}, split - CPU {:.1e}",
            self.whole, self.reference
        );
        assert!(self.whole <= SEAM_TOLERANCE, "{name}: {}", self.whole);
        // Noise of ±1000 has slopes ten times those of the other tests.
        assert!(
            self.reference <= NOISE_TOLERANCE,
            "{name}: {}",
            self.reference
        );
    }
}

const MODES: [SlabMode; 3] = [SlabMode::Mean, SlabMode::Max, SlabMode::Min];

/// Many random planes and slabs through volumes cut in different ways.
#[test]
fn bricks_match_one_texture_on_random_planes() {
    gpu_or_skip!();
    let mut random = Random(7);
    for (dims, options, count) in [
        ([50, 40, 30], bricks_of(26), 8),
        ([50, 40, 30], bricks_of(21), 12),
        (
            [50, 40, 30],
            VolumeOptions {
                max_texture_bytes: Some(70_000),
                ..Default::default()
            },
            4,
        ),
        // Bricks of two voxels, and volumes one voxel thick.
        ([5, 5, 1], bricks_of(2), 16),
        ([1, 40, 30], bricks_of(16), 6),
        ([50, 1, 31], bricks_of(16), 8),
        ([17, 1, 1], bricks_of(2), 16),
    ] {
        let data = noisy(dims);
        let bricks = in_bricks(&data, options);
        assert_eq!(bricks.brick_count(), count, "{dims:?}");
        let mut worst = Worst::default();
        for mode in MODES {
            for samples in [1, 40] {
                for _ in 0..4 {
                    let inside = dims.map(|n| random.next() * f64::from(n) - 0.5);
                    let plane = random.plane(patient(&data, inside), 0.9, [60, 50]);
                    let slab = Slab {
                        mode,
                        thickness: f64::from(samples - 1) * 1.1,
                        samples: Samples::Even(samples),
                    };
                    worst.compare(&data, &bricks, &plane, &slab);
                }
            }
        }
        worst.check(&format!("{dims:?} in {count}"));
    }
}

/// Fine steps of a few hundredths of a voxel around the point where eight bricks meet, and
/// planes that lie exactly on seams. All of it is inside the volume.
#[test]
fn bricks_match_one_texture_where_eight_meet() {
    gpu_or_skip!();
    let data = noisy([51, 41, 31]);
    let bricks = in_bricks(&data, bricks_of(26));
    assert_eq!(bricks.brick_count(), 8);
    let mut random = Random(11);
    let corner = patient(&data, [25.0, 20.0, 15.0]);
    let mut worst = Worst::default();
    for mode in MODES {
        for (thickness, samples) in [(0.0, 1), (0.5, 9), (24.0, 40)] {
            let slab = Slab {
                mode,
                thickness,
                samples: Samples::Even(samples),
            };
            for _ in 0..3 {
                let plane = random.plane(corner, 0.04, [64, 64]);
                worst.compare(&data, &bricks, &plane, &slab);
            }
            for (row_dir, col_dir) in [
                ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
                ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
                ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            ] {
                let at = |v: Vec3| std::array::from_fn(|i| v[i] - 4.0 * (row_dir[i] + col_dir[i]));
                let plane = ReslicePlane {
                    geometry: PlaneGeometry {
                        origin: at(corner),
                        row_dir,
                        col_dir,
                        col_spacing: 0.25,
                        row_spacing: 0.25,
                    },
                    size: [33, 33],
                };
                worst.compare(&data, &bricks, &plane, &slab);
            }
        }
    }
    worst.check("eight corners");
}

/// More slices than one texture can have, for real.
#[test]
fn volume_beyond_the_texture_limit() {
    let (device, queue) = gpu_or_skip!();
    let long = device.limits().max_texture_dimension_3d + 100;
    let data = noisy([5, 4, long]);
    let v = GpuVolume::upload(device, queue, &data, ScalarFormat::R32Float).unwrap();
    assert_eq!(v.brick_count(), 2);
    let middle = f64::from(long - 1) / 2.0;
    let plane = Random(3).plane(patient(&data, [2.0, 1.5, middle]), 0.1, [80, 80]);
    for mode in MODES {
        let slab = Slab {
            mode,
            thickness: 3.0,
            samples: Samples::Even(7),
        };
        let got = resliced(&v, &plane, &slab);
        let expected = reference::reslice(&data, &plane, &slab, -2000.0).unwrap();
        // Positions near 1000 have fewer digits left than those of the small volumes.
        let e = max_error(got.into_iter().map(f64::from), expected);
        assert!(e <= 10.0 * NOISE_TOLERANCE, "{mode:?}: {e}");
    }
}

#[test]
fn upload_from_slices_reports_progress_and_stops() {
    let (device, queue) = gpu_or_skip!();
    let data = noisy([20, 10, 9]);
    let shape = VolumeShape::from(&data);
    let slices: Vec<&[f32]> = data.voxels.chunks(200).collect();
    let options = VolumeOptions::default();
    let go = |_| ControlFlow::Continue(());
    let from = |slices: &[&[f32]], options, progress: &mut dyn FnMut(UploadProgress) -> _| {
        GpuVolume::from_slices(device, queue, &shape, options, slices, progress).map(|_| ())
    };
    let mut seen = Vec::new();
    let mut note = |p: UploadProgress| {
        assert_eq!(p.total, 9);
        seen.push(p.slices);
        if p.slices == 4 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    assert_eq!(
        from(&slices, options, &mut note),
        Err(RenderError::Cancelled)
    );
    assert_eq!(seen, [1, 2, 3, 4]);

    assert_eq!(from(&slices, options, &mut { go }), Ok(()));
    let several = [&data.voxels[..600], &data.voxels[600..]];
    assert_eq!(from(&several, options, &mut { go }), Ok(()));
    let size = |actual| {
        Err(RenderError::BufferSize {
            expected: 1800,
            actual,
        })
    };
    assert_eq!(from(&slices[..8], options, &mut { go }), size(1600));
    assert_eq!(from(&[slices[0]; 10], options, &mut { go }), size(2000));
    assert_eq!(from(&[&slices[0][1..]], options, &mut { go }), size(199));
    let mut bad = data.voxels.to_vec();
    bad[777] = f32::NAN;
    let bad: Vec<&[f32]> = bad.chunks(200).collect();
    assert_eq!(
        from(&bad, options, &mut { go }),
        Err(RenderError::NonFinite { index: 777 })
    );

    // Half precision only where it is good enough.
    let half = VolumeOptions {
        format: ScalarFormat::R16Float,
        ..Default::default()
    };
    assert_eq!(from(&slices, half, &mut { go }), Ok(()));
    let narrow: Vec<f32> = data.voxels.iter().map(|v| 30_000.0 + v / 20.0).collect();
    let narrow: Vec<&[f32]> = narrow.chunks(200).collect();
    assert!(matches!(
        from(&narrow, half, &mut { go }),
        Err(RenderError::Unsupported { .. })
    ));
}

/// Passes of a few pixels each give the same bits as one pass.
#[test]
fn limited_passes_change_nothing() {
    let (device, queue) = gpu_or_skip!();
    let data = noisy([50, 40, 30]);
    let v = GpuVolume::upload(device, queue, &data, ScalarFormat::R32Float).unwrap();
    let plane = Random(5).plane(patient(&data, [25.0, 20.0, 15.0]), 0.7, [90, 70]);
    for mode in MODES {
        let slab = Slab {
            mode,
            thickness: 30.0,
            samples: Samples::Even(200),
        };
        let run = |limit: u64, submissions: bool| {
            let reslicer = Reslicer::new(device).unwrap().with_pass_limit(limit);
            let target = ResliceTarget::new(device, plane.size).unwrap();
            let job = ResliceJob::new(&v, plane, slab);
            if submissions {
                reslicer.submit_job(device, queue, &job, &target).unwrap();
            } else {
                let mut encoder = device.create_command_encoder(&Default::default());
                reslicer
                    .encode_job(device, queue, &mut encoder, &job, &target)
                    .unwrap();
                queue.submit([encoder.finish()]);
            }
            headless::read_values(device, queue, target.texture()).unwrap()
        };
        let once = run(u64::MAX, false);
        // 33 passes of about 200 pixels, and 7 of ten rows.
        assert!(run(200 * 200, false) == once, "{mode:?}");
        assert!(run(200 * 900, true) == once, "{mode:?}");
    }
}

/// The longest slab: a good part of it is outside, and clipped.
#[test]
fn longest_slab_matches_reference() {
    gpu_or_skip!();
    let data = noisy([50, 40, 30]);
    let v = in_bricks(&data, bricks_of(26));
    let mut random = Random(13);
    for mode in MODES {
        for thickness in [0.0, 1e-4, 50.0, 20_000.0] {
            let slab = Slab {
                mode,
                thickness,
                samples: Samples::Even(MAX_SLAB_SAMPLES),
            };
            let plane = random.plane(patient(&data, [25.0, 20.0, 15.0]), 2.0, [40, 30]);
            let got = resliced(&v, &plane, &slab);
            // 512 steps of 20 mm have a rounding error of their own.
            let tolerance = if thickness > 1000.0 {
                5.0
            } else {
                NOISE_TOLERANCE
            };
            let e = cpu_error(&data, &plane, &slab, &got, tolerance);
            assert!(e <= tolerance, "{mode:?} {thickness}: {e}");
        }
    }
}

/// The error stated for drafts, on a field whose steepest change is known.
#[test]
fn drafts_stay_within_the_stated_error() {
    let (device, queue) = gpu_or_skip!();
    // 1000 sin(z / 4): at most 250 per mm. Slices are 2 mm apart, interpolation only flattens.
    let data = volume(|p| (p[2] / 4.0).sin() * 1000.0);
    let v = GpuVolume::upload(device, queue, &data, ScalarFormat::R32Float).unwrap();
    let reslicer = Reslicer::new(device).unwrap();
    let plane = ReslicePlane {
        geometry: PlaneGeometry {
            origin: [0.0, 5.0, 20.0],
            row_dir: [0.6, 0.0, 0.8],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.3,
            row_spacing: 0.3,
        },
        size: [24, 24],
    };
    let target = ResliceTarget::new(device, plane.size).unwrap();
    for mode in MODES {
        let slab = Slab {
            mode,
            thickness: 12.0,
            samples: Samples::Even(64),
        };
        let run = |every| {
            let job = ResliceJob {
                every,
                ..ResliceJob::new(&v, plane, slab)
            };
            reslicer.submit_job(device, queue, &job, &target)?;
            headless::read_values(device, queue, target.texture())
        };
        let full = run(1).unwrap();
        for every in [2, 4, 8, 100] {
            let draft = run(every).unwrap();
            let expected = reference::reslice_draft(&data, &plane, &slab, 0.0, every).unwrap();
            let e = max_error(draft.iter().map(|&v| v.into()), expected);
            assert!(e <= RESLICE_TOLERANCE, "{mode:?} {every}: {e}");
            let bound = slab.draft_gap(every) * 250.0;
            for (d, f) in draft.iter().zip(&full) {
                let low = match mode {
                    SlabMode::Min => 0.0,
                    _ => -bound,
                };
                let high = match mode {
                    SlabMode::Max => 0.0,
                    _ => bound,
                };
                let e = f64::from(d - f);
                assert!(
                    (low - RESLICE_TOLERANCE..=high + RESLICE_TOLERANCE).contains(&e),
                    "{mode:?} {every}: {e}"
                );
            }
            let e = max_error(
                draft.iter().map(|&v| v.into()),
                full.iter().map(|&v| v.into()),
            );
            eprintln!("{mode:?}, 1 of {every}: differs by {e:.0}, at most {bound:.0}");
        }
        assert!(matches!(run(0), Err(RenderError::InvalidSlab(_))));
    }
}

/// Samples on the slices are those of the reference on the card too: for each axis, from both
/// sides, thinner than a slice, beyond the ends, and as a draft.
#[test]
fn samples_on_slices_match_the_reference() {
    let (device, queue) = gpu_or_skip!();
    // Slices along z, straight, and 5 mm apart.
    let mut seed = 7_u32;
    let voxels: Vec<f32> = (0..20 * 18 * 12)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 20) as f32 - 1024.0
        })
        .collect();
    let data = Volume {
        dims: [20, 18, 12],
        voxels: voxels.into(),
        first_slice: PlaneGeometry {
            origin: [-10.0, -9.0, -30.0],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.7,
            row_spacing: 0.9,
        },
        slice_step: [0.0, 0.0, 5.0],
    };
    let v = GpuVolume::upload(device, queue, &data, ScalarFormat::R32Float).unwrap();
    let reslicer = Reslicer::new(device).unwrap();
    let per_mm = [1.0 / 0.7, 1.0 / 0.9, 0.2];
    let views = [
        (2, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        (2, [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        (1, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        (0, [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
    ];
    for (axis, row_dir, col_dir) in views {
        for (depth, thickness) in [(1.3, 0.4), (2.0, 7.0), (-4.0, 12.0), (0.0, 300.0)] {
            let middle: Vec3 = std::array::from_fn(|i| {
                let last = f64::from(data.dims[i]) - 1.0;
                data.first_slice.origin[i] + last / 2.0 / per_mm[i]
            });
            let mut origin: Vec3 =
                std::array::from_fn(|i| middle[i] - 14.3 * (row_dir[i] + col_dir[i]) * 0.8);
            origin[axis] += depth;
            let plane = ReslicePlane {
                geometry: PlaneGeometry {
                    origin,
                    row_dir,
                    col_dir,
                    col_spacing: 0.8,
                    row_spacing: 0.8,
                },
                size: [29, 28],
            };
            let n = plane.geometry.normal();
            let normal = std::array::from_fn(|i| n[i] * per_mm[i]);
            let samples = Samples::of(data.dims, normal, thickness);
            assert!(matches!(samples, Samples::Slices(_)));
            let target = ResliceTarget::new(device, plane.size).unwrap();
            for mode in MODES {
                let slab = Slab {
                    mode,
                    thickness,
                    samples,
                };
                for every in [1, 3] {
                    let job = ResliceJob {
                        every,
                        outside: -5000.0,
                        ..ResliceJob::new(&v, plane, slab)
                    };
                    reslicer.submit_job(device, queue, &job, &target).unwrap();
                    let got = headless::read_values(device, queue, target.texture()).unwrap();
                    let wanted =
                        reference::reslice_draft(&data, &plane, &slab, -5000.0, every).unwrap();
                    assert!(wanted.iter().any(|v| *v > -2000.0));
                    let e = max_error(got.iter().map(|&v| v.into()), wanted);
                    assert!(
                        e <= 0.05,
                        "{axis} {depth} {thickness} {mode:?} {every}: {e}"
                    );
                }
            }
        }
    }
    // No such slices for a plane at an angle.
    let slab = Slab {
        mode: SlabMode::Max,
        thickness: 5.0,
        samples: Samples::Slices(9),
    };
    let oblique = reslice_plane([8, 8]);
    let refused = reference::reslice(&data, &oblique, &slab, 0.0);
    assert!(matches!(refused, Err(RenderError::InvalidSlab(_))));
}

/// How long a plane takes from the volume to the screen with each kind of target. Run alone:
/// `cargo test -p viewer-render --test gpu -- --ignored --nocapture time_of_the_targets`
#[test]
#[ignore = "only measures"]
fn time_of_the_targets() {
    let (device, queue) = gpu_or_skip!();
    let n = 192;
    let data = Volume {
        dims: [n; 3],
        voxels: (0..n * n * n).map(|i| (i % 4093) as f32).collect(),
        first_slice: reslice_plane([1, 1]).geometry,
        slice_step: [0.0, 0.0, 1.0],
    };
    let on_gpu = GpuVolume::upload(device, queue, &data, ScalarFormat::R32Float).unwrap();
    let size = [1024, 768];
    let mut plane = reslice_plane(size);
    let middle = data.first_slice.pixel_to_patient(95.0, 95.0);
    let to = plane.geometry.pixel_to_patient(512.0, 384.0);
    plane.geometry.origin = std::array::from_fn(|i| plane.geometry.origin[i] + middle[i] - to[i]);
    plane.geometry.origin[2] += 90.0;
    println!("{:?}", device.adapter_info());
    let renderer = Renderer::new(device, queue, TextureFormat::Rgba8Unorm).unwrap();
    let mut slot = renderer.new_slot(device);
    let screen = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let screen = screen.create_view(&Default::default());
    let hot = GpuClut::upload(device, queue, &Clut::hot());
    let thick = Slab {
        mode: SlabMode::Max,
        thickness: 30.0,
        samples: Samples::Even(48),
    };
    for (what, slab) in [("thin", Slab::THIN), ("48 samples", thick)] {
        for format in [ScalarFormat::R32Float, ScalarFormat::R32Uint] {
            let reslicer = Reslicer::with_format(device, format).unwrap();
            let target = ResliceTarget::with_format(device, size, format).unwrap();
            let job = ResliceJob::new(&on_gpu, plane, slab);
            let look = Look {
                window: Window {
                    center: 1000.0,
                    width: 3000.0,
                },
                ..Default::default()
            };
            let shown = DisplayParams {
                base: look.layer(target.image(), Some(&hot)),
                overlay: None,
                view: ViewTransform::fit(size, 1.0, size.map(f64::from)),
                background: [0.0; 3],
            };
            let mut times = [vec![], vec![]];
            for _ in 0..21 {
                let began = std::time::Instant::now();
                reslicer.submit_job(device, queue, &job, &target).unwrap();
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                times[0].push(began.elapsed().as_secs_f64() * 1e3);
                let began = std::time::Instant::now();
                let sizes = size.map(f64::from);
                renderer
                    .prepare(device, queue, &mut slot, &shown, [0.0; 2], sizes)
                    .unwrap();
                let mut encoder = device.create_command_encoder(&Default::default());
                renderer.draw(
                    &mut encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &screen,
                            depth_slice: None,
                            resolve_target: None,
                            ops: Default::default(),
                        })],
                        ..Default::default()
                    }),
                    &slot,
                );
                queue.submit([encoder.finish()]);
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                times[1].push(began.elapsed().as_secs_f64() * 1e3);
            }
            let [slice, show] = times.map(|mut t| {
                t.sort_by(f64::total_cmp);
                t[t.len() / 2]
            });
            println!("{what}, {format:?}: reslice {slice:.2} ms, display {show:.2} ms");
        }
    }
}
