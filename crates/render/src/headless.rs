//! Rendering without a window: used by the tests and by the application's `--gpu-info`
//! report, which has to show that a machine's GPU stack gives correct pixels.

use crate::{
    Clut, DisplayParams, GpuImage, GpuVolume, Interpolation, Layer, RenderError, Renderer,
    ReslicePlane, ResliceTarget, Reslicer, ScalarFormat, Slab, SlabMode, UploadOptions,
    ViewTransform, reference,
};
use std::time::{Duration, Instant};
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
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |r| {
        // The receiver only goes away if this function already failed.
        let _ = send.send(r);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| gpu(&e))?;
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
    let renderer = Renderer::new(device, queue, format);
    let mut slot = renderer.new_slot(device);
    let texture = crate::upload::create_texture(
        device,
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
    renderer.prepare(
        device,
        queue,
        &mut slot,
        params,
        [0.0; 2],
        size.map(f64::from),
    )?;
    let mut encoder = device.create_command_encoder(&Default::default());
    let view = texture.create_view(&Default::default());
    renderer.draw(
        &mut encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Default::default(),
            })],
            ..Default::default()
        }),
        &slot,
    );
    queue.submit([encoder.finish()]);
    read_texture(device, queue, &texture)
}

/// Runs one reslice and reads the result back.
pub fn reslice(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    volume: &GpuVolume,
    plane: &ReslicePlane,
    slab: &Slab,
    outside: f32,
) -> Result<Vec<f32>, RenderError> {
    let target = ResliceTarget::new(device, plane.size)?;
    let mut encoder = device.create_command_encoder(&Default::default());
    Reslicer::new(device).encode(
        device,
        queue,
        &mut encoder,
        volume,
        plane,
        slab,
        outside,
        &target,
    )?;
    queue.submit([encoder.finish()]);
    Ok(floats(&read_texture(device, queue, target.texture())?))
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

#[derive(Clone, Copy, Debug)]
pub struct SelfCheck {
    /// Worst difference in displayed fraction; compare with [`DISPLAY_TOLERANCE`].
    pub display_error: f64,
    /// Worst relative difference of an oblique slab maximum.
    pub reslice_error: f64,
    /// Both passes with pipeline creation and readback.
    pub elapsed: Duration,
}

impl SelfCheck {
    pub fn passed(&self) -> bool {
        self.display_error <= DISPLAY_TOLERANCE && self.reslice_error <= DISPLAY_TOLERANCE
    }
}

/// Compares a rotated greyscale image and an oblique slab with the CPU reference.
pub fn self_check(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<SelfCheck, RenderError> {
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
        samples: 9,
    };

    let started = Instant::now();
    let image = GpuImage::upload(device, queue, &frame, UploadOptions::default())?;
    let format = wgpu::TextureFormat::Rgba32Float;
    let shown = floats(&render(device, queue, &params(&image, view), size, format)?);
    let gpu_volume = GpuVolume::upload(device, queue, &volume, ScalarFormat::default())?;
    let sliced = reslice(device, queue, &gpu_volume, &plane, &slab, 0.0)?;
    let elapsed = started.elapsed();

    let expected = reference::render(&params::<_, Clut>(&frame, view), size)?;
    let expected_slice = reference::reslice(&volume, &plane, &slab, 0.0)?;
    Ok(SelfCheck {
        display_error: max_error(
            shown.as_chunks::<4>().0.iter().map(|p| p[0].into()),
            expected.iter().map(|p| p[0]),
        ),
        reslice_error: max_error(sliced.into_iter().map(f64::from), expected_slice) / 1000.0,
        elapsed,
    })
}
