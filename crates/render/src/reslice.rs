use crate::upload::{array_view, create_texture};
use crate::{GpuImage, GpuVolume, RenderError, ScalarFormat, support};
use viewer_types::{PlaneGeometry, Vec3, Volume, cross, dot};

/// Keeps a single draw short enough not to trip the operating system's GPU watchdog.
pub const MAX_SLAB_SAMPLES: u32 = 1024;

/// Where the adapter can only render to R16Float, the largest rounding error that is accepted,
/// as a part of the range of values in the volume. A quarter of a grey level with a window
/// over the whole range. For CT values from -1024 to 3071 the error is at most 2 HU, and at
/// most 0.5 HU between -1024 and 1024.
pub const HALF_TOLERANCE: f64 = 1e-3;

/// Whether a volume with these values may be resliced to R16Float.
fn fits_half([min, max]: [f32; 2], outside: f32) -> bool {
    let largest = f64::from(min.abs().max(max.abs()));
    let limit = f64::from(half::f16::MAX);
    if !outside.is_finite() || largest.max(f64::from(outside).abs()) > limit {
        return false;
    }
    // The distance between neighbours, because the GPU may round either way.
    let smallest_normal = f64::from(half::f16::MIN_POSITIVE);
    let exponent = largest.max(smallest_normal).log2().floor() as i32;
    2f64.powi(exponent - 10) <= HALF_TOLERANCE * (f64::from(max) - f64::from(min))
}

/// The plane to sample. Its geometry is also that of the resulting image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReslicePlane {
    pub geometry: PlaneGeometry,
    pub size: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlabMode {
    Mean,
    /// Maximum intensity projection.
    Max,
    /// Minimum intensity projection.
    Min,
}

/// `samples` equally spaced and equally weighted planes, centred on the reslice plane, the
/// outermost two `thickness` mm apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slab {
    pub mode: SlabMode,
    pub thickness: f64,
    pub samples: u32,
}

impl Slab {
    pub const THIN: Self = Self {
        mode: SlabMode::Mean,
        thickness: 0.0,
        samples: 1,
    };
}

/// Affine map from (column, row, slab sample) to voxel coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VoxelMap {
    origin: Vec3,
    dcol: Vec3,
    drow: Vec3,
    dslab: Vec3,
}

impl VoxelMap {
    pub(crate) fn at(&self, col: f64, row: f64, k: f64) -> Vec3 {
        std::array::from_fn(|i| {
            self.origin[i] + col * self.dcol[i] + row * self.drow[i] + k * self.dslab[i]
        })
    }
}

pub(crate) fn voxel_mapping(
    volume: &Volume,
    plane: &ReslicePlane,
    slab: &Slab,
) -> Result<VoxelMap, RenderError> {
    mapping(&volume.first_slice, volume.slice_step, plane, slab)
}

fn mapping(
    first: &PlaneGeometry,
    step: Vec3,
    plane: &ReslicePlane,
    slab: &Slab,
) -> Result<VoxelMap, RenderError> {
    if slab.samples == 0 || slab.samples > MAX_SLAB_SAMPLES {
        return Err(RenderError::InvalidSlab("sample count out of range"));
    }
    if !slab.thickness.is_finite() || slab.thickness < 0.0 {
        return Err(RenderError::InvalidSlab(
            "thickness must be finite and not negative",
        ));
    }
    // Voxel axes in patient space; the slice step may be sheared (gantry tilt).
    let x = first.row_dir.map(|v| v * first.col_spacing);
    let y = first.col_dir.map(|v| v * first.row_spacing);
    let z = step;
    let det = dot(x, cross(y, z));
    let scale = [x, y, z]
        .iter()
        .map(|v| dot(*v, *v).sqrt())
        .product::<f64>();
    if !det.is_finite() || det.abs() <= scale * 1e-9 {
        return Err(RenderError::DegenerateGeometry);
    }
    let inverse = [cross(y, z), cross(z, x), cross(x, y)];
    let to_voxel = |v: Vec3| -> Vec3 { std::array::from_fn(|i| dot(inverse[i], v) / det) };

    let g = &plane.geometry;
    let gap = if slab.samples > 1 {
        slab.thickness / f64::from(slab.samples - 1)
    } else {
        0.0
    };
    let n = g.normal();
    let back = gap * f64::from(slab.samples - 1) / 2.0;
    let map = VoxelMap {
        origin: to_voxel(std::array::from_fn(|i| {
            g.origin[i] - n[i] * back - first.origin[i]
        })),
        dcol: to_voxel(g.row_dir.map(|v| v * g.col_spacing)),
        drow: to_voxel(g.col_dir.map(|v| v * g.row_spacing)),
        dslab: to_voxel(n.map(|v| v * gap)),
    };
    let finite = [map.origin, map.dcol, map.drow, map.dslab]
        .iter()
        .flatten()
        .all(|v| v.is_finite());
    if finite {
        Ok(map)
    } else {
        Err(RenderError::DegenerateGeometry)
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    origin: [f32; 4],
    dcol: [f32; 4],
    drow: [f32; 4],
    dslab: [f32; 4],
    dims: [i32; 3],
    samples: i32,
    outside: f32,
    mode: u32,
    pad: [u32; 2],
}

/// Reusable output of a reslice. Allocate once per viewport, then refill as slices change.
pub struct ResliceTarget {
    format: ScalarFormat,
    image: GpuImage,
    texture: wgpu::Texture,
    attachment: wgpu::TextureView,
    params: wgpu::Buffer,
}

impl ResliceTarget {
    /// Uses the format that [`Reslicer::new`] chooses for the same device.
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> Result<Self, RenderError> {
        Self::with_format(device, size, support::reslice_format(device)?)
    }

    pub fn with_format(
        device: &wgpu::Device,
        size: [u32; 2],
        format: ScalarFormat,
    ) -> Result<Self, RenderError> {
        if size.contains(&0) {
            return Err(RenderError::Empty([size[0], size[1], 1]));
        }
        let max = device.limits().max_texture_dimension_2d;
        if size.iter().any(|&n| n > max) {
            return Err(RenderError::TooLarge {
                what: "reslice plane",
                dims: [size[0], size[1], 1],
                limit: format!("{max} pixels per side"),
            });
        }
        let texture = create_texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("reslice"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: support::array_layers(device.adapter_info().backend, 1),
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: format.texture_format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        )?;
        Ok(Self {
            format,
            image: GpuImage {
                view: array_view(&texture),
                size,
                tile: size,
                tiles_x: 1,
                color: false,
                inverted: false,
                voi_lut: None,
            },
            attachment: texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                array_layer_count: Some(1),
                ..Default::default()
            }),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("reslice params"),
                size: size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            texture,
        })
    }

    /// The result, ready to be a display layer.
    pub fn image(&self) -> &GpuImage {
        &self.image
    }

    /// R32Float, or R16Float on adapters that cannot render to the former. See
    /// [`crate::headless::read_values`]. Only the first layer has a meaning.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

pub struct Reslicer {
    format: ScalarFormat,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl Reslicer {
    /// [`RenderError::Unsupported`] when the adapter can render to no float format. Where it
    /// has only R16Float, [`Self::encode`] refuses volumes that would lose more than
    /// [`HALF_TOLERANCE`].
    pub fn new(device: &wgpu::Device) -> Result<Self, RenderError> {
        Self::with_format(device, support::reslice_format(device)?)
    }

    pub fn with_format(device: &wgpu::Device, format: ScalarFormat) -> Result<Self, RenderError> {
        let (layout, pipeline) = crate::display::fullscreen_pipeline(
            device,
            "reslice",
            include_str!("reslice.wgsl"),
            &[
                crate::display::uniform_entry(0),
                crate::display::texture_entry(1, wgpu::TextureViewDimension::D3),
            ],
            format.texture_format(),
        )?;
        Ok(Self {
            format,
            pipeline,
            layout,
        })
    }

    /// Records one pass filling `target`. Its size must equal `plane.size`. Pixels whose
    /// whole slab lies outside the volume become `outside`; samples outside are ignored.
    /// A target holds one result per submission.
    #[expect(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        volume: &GpuVolume,
        plane: &ReslicePlane,
        slab: &Slab,
        outside: f32,
        target: &ResliceTarget,
    ) -> Result<(), RenderError> {
        if plane.size != target.image.size {
            return Err(RenderError::BufferSize {
                expected: u64::from(plane.size[0]) * u64::from(plane.size[1]),
                actual: u64::from(target.image.size[0]) * u64::from(target.image.size[1]),
            });
        }
        if target.format != self.format {
            return Err(RenderError::Unsupported {
                what: "a reslice target of another format than the pipeline",
            });
        }
        if self.format == ScalarFormat::R16Float && !fits_half(volume.range, outside) {
            return Err(RenderError::Unsupported {
                what: "reslicing this volume, whose values need R32Float",
            });
        }
        let map = mapping(&volume.first_slice, volume.slice_step, plane, slab)?;
        let pack = |v: Vec3| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
        let params = Params {
            origin: pack(map.origin),
            dcol: pack(map.dcol),
            drow: pack(map.drow),
            dslab: pack(map.dslab),
            dims: volume.dims.map(|n| n as i32),
            samples: slab.samples as i32,
            outside,
            mode: match slab.mode {
                SlabMode::Mean => 0,
                SlabMode::Max => 1,
                SlabMode::Min => 2,
            },
            pad: [0; 2],
        };
        queue.write_buffer(&target.params, 0, bytemuck::bytes_of(&params));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("reslice"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: target.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&volume.view),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("reslice"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.attachment,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_precision_only_for_values_that_survive_it() {
        // CT, and SUV as large and as small numbers.
        for good in [[-1024.0, 3071.0], [0.0, 12.5], [0.0, 1e-3], [-65504.0, 0.0]] {
            assert!(fits_half(good, -2000.0), "{good:?}");
        }
        for bad in [
            [0.0, 65505.0],     // no room
            [30000.0, 30100.0], // steps of 16 in a range of 100
            [0.0, 1e-5],        // steps of 6e-8
            [5.3, 5.3],
        ] {
            assert!(!fits_half(bad, 0.0), "{bad:?}");
        }
        assert!(!fits_half([0.0, 1.0], 1e6));
        assert!(!fits_half([0.0, 1.0], f32::NAN));
        // The bound holds for every value: compare with real conversions.
        let worst = (-1024 * 8..3071 * 8)
            .map(|i| f64::from(i) / 8.0)
            .map(|v| (f64::from(half::f16::from_f64(v)) - v).abs())
            .fold(0.0, f64::max);
        assert!(worst <= HALF_TOLERANCE * 4095.0, "{worst}");
    }
}
