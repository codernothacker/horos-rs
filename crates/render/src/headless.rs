//! Rendering without a window: used by the tests and by the application's `--gpu-info`
//! report, which has to show that a machine's GPU stack gives correct pixels.

use crate::device::{checked, create_texture, wait};
use crate::display::Glass;
use crate::{
    Clut, DisplayParams, GpuImage, GpuVolume, Interpolation, Layer, RenderError, Renderer,
    ResliceJob, ReslicePlane, ResliceTarget, Reslicer, ScalarFormat, Slab, SlabMode, UploadOptions,
    ViewTransform, reference,
};
use std::time::{Duration, Instant};
use viewer_types::slab::Samples;
use viewer_types::{Frame, Pixels, PlaneGeometry, VoiFunction, Volume, Window};

/// Allowed difference from the CPU reference in displayed fraction (0..=1), when the window
/// is at least about 1/1000 of the largest coordinate or value involved. An 8-bit display
/// step is 3.9e-3.
pub const DISPLAY_TOLERANCE: f64 = 5e-4;

/// Copies a texture's first layer to memory, without row padding.
pub fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<Vec<u8>, RenderError> {
    let gpu = |e: &dyn std::fmt::Display| RenderError::Gpu(e.to_string());
    let texel = texture
        .format()
        .block_copy_size(None)
        .ok_or_else(|| RenderError::Gpu("format cannot be copied".into()))?;
    let row = texture.width() * texel;
    let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let (send, receive) = std::sync::mpsc::channel();
    let (buffer, index) = checked(device, "a readback", || {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(stride) * u64::from(texture.height()),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: texture.width(),
                height: texture.height(),
                depth_or_array_layers: 1,
            },
        );
        let index = queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            // The receiver only goes away if this function already failed.
            let _ = send.send(r);
        });
        (buffer, index)
    })?;
    wait(device, Some(index))?;
    receive.recv().map_err(|e| gpu(&e))?.map_err(|e| gpu(&e))?;
    let mapped = buffer.get_mapped_range(..).map_err(|e| gpu(&e))?;
    Ok(mapped
        .chunks(stride as usize)
        .flat_map(|r| &r[..row as usize])
        .copied()
        .collect())
}

/// Draws into a new texture of `format` and returns its raw texels.
pub fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    params: &DisplayParams,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> Result<Vec<u8>, RenderError> {
    let renderer = Renderer::new(device, queue, format)?;
    over_each_other(device, queue, &[(renderer, params)], size, format)
}

/// The pictures of the left and of the right eye over each other, for a red glass before the
/// left eye and a cyan one before the right.
pub fn render_glasses(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    [left, right]: [&DisplayParams; 2],
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> Result<Vec<u8>, RenderError> {
    let eyes = [
        (
            Renderer::for_glass(device, queue, format, Glass::Red)?,
            left,
        ),
        (
            Renderer::for_glass(device, queue, format, Glass::Cyan)?,
            right,
        ),
    ];
    over_each_other(device, queue, &eyes, size, format)
}

fn over_each_other(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layers: &[(Renderer, &DisplayParams)],
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> Result<Vec<u8>, RenderError> {
    let (texture, _memory) = create_texture(
        device,
        "an offscreen image",
        &wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        },
    )?;
    let mut slots = Vec::new();
    for (renderer, params) in layers {
        let mut slot = renderer.new_slot(device);
        let viewport = size.map(f64::from);
        renderer.prepare(device, queue, &mut slot, params, [0.0; 2], viewport)?;
        slots.push(slot);
    }
    checked(device, "an offscreen image", || {
        let mut encoder = device.create_command_encoder(&Default::default());
        let view = texture.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Default::default(),
            })],
            ..Default::default()
        });
        for ((renderer, _), slot) in layers.iter().zip(&slots) {
            renderer.draw(&mut pass, slot);
        }
        drop(pass);
        queue.submit([encoder.finish()]);
    })?;
    read_texture(device, queue, &texture)
}

/// Runs one reslice and reads the result back. Uses the best format of the device.
pub fn reslice(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    volume: &GpuVolume,
    plane: &ReslicePlane,
    slab: &Slab,
    outside: f32,
) -> Result<Vec<f32>, RenderError> {
    let reslicer = Reslicer::new(device)?;
    let target = ResliceTarget::new(device, plane.size)?;
    let job = ResliceJob {
        outside,
        ..ResliceJob::new(volume, *plane, *slab)
    };
    reslicer.submit_job(device, queue, &job, &target)?;
    read_values(device, queue, target.texture())
}

/// The values of an R32Float or R32Uint texture, such as [`ResliceTarget::texture`].
pub fn read_values(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<Vec<f32>, RenderError> {
    let bytes = read_texture(device, queue, texture)?;
    match texture.format() {
        // The same bytes.
        wgpu::TextureFormat::R32Float | wgpu::TextureFormat::R32Uint => Ok(floats(&bytes)),
        wgpu::TextureFormat::R16Float => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| half::f16::from_ne_bytes(*b).to_f32())
            .collect()),
        _ => Err(RenderError::Unsupported {
            what: "reading this format as numbers",
        }),
    }
}

/// Native-endian f32 values from raw texels.
pub fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_ne_bytes(*b))
        .collect()
}

/// Largest absolute difference. NaN on either side counts as infinite.
pub fn max_error(gpu: impl IntoIterator<Item = f64>, cpu: impl IntoIterator<Item = f64>) -> f64 {
    gpu.into_iter()
        .zip(cpu)
        .map(|(g, c)| (g - c).abs())
        .fold(0.0, |worst, e| {
            if e.is_nan() {
                f64::INFINITY
            } else {
                worst.max(e)
            }
        })
}

/// Worst difference from the CPU reference, and how large it may be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Accuracy {
    pub error: f64,
    pub tolerance: f64,
}

impl std::fmt::Display for Accuracy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let verdict = if self.error <= self.tolerance {
            "PASS"
        } else {
            "FAIL"
        };
        let Self { error, tolerance } = self;
        write!(
            f,
            "{verdict} (error {error:.1e}, tolerance {tolerance:.1e})"
        )
    }
}

#[derive(Clone, Debug)]
pub struct SelfCheck {
    /// Displayed fraction of a rotated image.
    pub display: Result<Accuracy, RenderError>,
    /// An oblique slab maximum, relative to the largest voxel.
    pub reslice: Result<Accuracy, RenderError>,
    /// Both passes with pipeline creation and readback.
    pub elapsed: Duration,
}

impl SelfCheck {
    /// Whether images are shown correctly and nothing gives wrong values. A reslice that the
    /// adapter does not support is no failure.
    pub fn passed(&self) -> bool {
        let good = |a: &Accuracy| a.error <= a.tolerance;
        self.display.as_ref().is_ok_and(good)
            && match &self.reslice {
                Ok(a) => good(a),
                Err(e) => matches!(e, RenderError::Unsupported { .. }),
            }
    }
}

/// One line for each part, "not supported" where the adapter cannot do it.
impl std::fmt::Display for SelfCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (name, part) in [("display", &self.display), ("reslice", &self.reslice)] {
            match part {
                Ok(accuracy) => writeln!(f, "{name}: {accuracy}")?,
                Err(e @ RenderError::Unsupported { .. }) => {
                    writeln!(f, "{name}: not supported ({e})")?;
                }
                Err(e) => writeln!(f, "{name}: FAIL ({e})")?,
            }
        }
        write!(f, "time: {:.0?}", self.elapsed)
    }
}

/// Compares a rotated greyscale image and an oblique slab with the CPU reference.
pub fn self_check(device: &wgpu::Device, queue: &wgpu::Queue) -> SelfCheck {
    let started = Instant::now();
    SelfCheck {
        display: check_display(device, queue),
        reslice: check_reslice(device, queue),
        elapsed: started.elapsed(),
    }
}

fn check_display(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Accuracy, RenderError> {
    fn params<I, C>(image: &I, view: ViewTransform) -> DisplayParams<'_, I, C> {
        DisplayParams {
            base: Layer {
                image,
                window: Window {
                    center: 200.0,
                    width: 900.0,
                },
                voi: VoiFunction::Linear,
                invert: false,
                clut: None,
                interpolation: Interpolation::Linear,
            },
            overlay: None,
            view,
            background: [0.0; 3],
        }
    }
    let frame = Frame {
        width: 200,
        height: 150,
        pixels: Pixels::Gray(
            (0..200 * 150)
                .map(|i| ((i % 200) as f32 * 0.11).sin() * 800.0 + (i / 200) as f32 * 4.0)
                .collect(),
        ),
        inverted: true,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    let size = [320, 240];
    let mut view = ViewTransform::fit([200, 150], 1.3, size.map(f64::from));
    view.rotation = 0.4;

    let image = GpuImage::upload(device, queue, &frame, UploadOptions::default())?;
    let expected = reference::render(&params::<_, Clut>(&frame, view), size)?;
    let on_gpu = params(&image, view);
    let error = |shown: Vec<f64>| max_error(shown, expected.iter().map(|p| p[0]));
    match render(
        device,
        queue,
        &on_gpu,
        size,
        wgpu::TextureFormat::Rgba32Float,
    ) {
        Ok(texels) => Ok(Accuracy {
            error: error(
                floats(&texels)
                    .iter()
                    .step_by(4)
                    .map(|v| f64::from(*v))
                    .collect(),
            ),
            tolerance: DISPLAY_TOLERANCE,
        }),
        // OpenGL often has no float targets, but the window does not need them either.
        Err(RenderError::Unsupported { .. }) => {
            let texels = render(
                device,
                queue,
                &on_gpu,
                size,
                wgpu::TextureFormat::Rgba8Unorm,
            )?;
            let shown = texels.iter().step_by(4).map(|v| f64::from(*v) / 255.0);
            Ok(Accuracy {
                error: error(shown.collect()),
                // Rounding to 8 bits, with what the GPU may add to it.
                tolerance: DISPLAY_TOLERANCE + 0.55 / 255.0,
            })
        }
        Err(e) => Err(e),
    }
}

fn check_reslice(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Accuracy, RenderError> {
    let axial = PlaneGeometry {
        origin: [0.0; 3],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 1.0,
        row_spacing: 1.0,
    };
    let volume = Volume {
        dims: [40, 40, 40],
        voxels: (0..64000).map(|i| ((i * 7919) % 1000) as f32).collect(),
        first_slice: axial,
        slice_step: [0.0, 0.0, 1.5],
    };
    let plane = ReslicePlane {
        geometry: PlaneGeometry {
            origin: [1.3, 5.2, 20.1],
            col_dir: [0.0, 0.8, 0.6],
            ..axial
        },
        size: [48, 48],
    };
    let slab = Slab {
        mode: SlabMode::Max,
        thickness: 5.0,
        samples: Samples::Even(9),
    };

    let gpu_volume = GpuVolume::upload(device, queue, &volume, ScalarFormat::default())?;
    let expected = reference::reslice(&volume, &plane, &slab, 0.0)?;
    let job = ResliceJob::new(&gpu_volume, plane, slab);
    let target = ResliceTarget::new(device, plane.size)?;
    Reslicer::new(device)?.submit_job(device, queue, &job, &target)?;
    let sliced = read_values(device, queue, target.texture())?;
    Ok(Accuracy {
        error: max_error(sliced.into_iter().map(f64::from), expected) / 1000.0,
        tolerance: DISPLAY_TOLERANCE,
    })
}
