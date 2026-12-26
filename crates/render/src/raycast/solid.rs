//! Bodies and surfaces in a volume rendering: what is inside of an outline over several images,
//! and where the values of the volume reach a limit.

use super::scene::{inverse, minus};
use super::{Shading, steps};
use crate::device::{checked, create_texture};
use crate::memory::Reservation;
use crate::upload::{element_count, expect_len, extent};
use crate::{RenderError, VolumeShape};
use viewer_types::{Vec3, dot};

/// Bodies in one picture at most, and surfaces of the volume.
pub const MOST_BODIES: usize = 4;
pub const MOST_SURFACES: usize = 2;

/// Up to [`MOST_BODIES`] bodies on the GPU, all in one box of the patient. `viewer-roi` makes
/// them of ROIs.
#[derive(Clone, Debug)]
pub struct Bodies {
    pub(super) view: wgpu::TextureView,
    dims: [u32; 3],
    /// Middle of the first voxel, and the way to its neighbours.
    origin: Vec3,
    steps: [Vec3; 3],
    bytes: u64,
    _memory: Reservation,
}

impl Bodies {
    /// `depth` says for each voxel how deep it is inside of each body: from 128 on it is. The
    /// outermost voxels are outside of all of them.
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        dims: [u32; 3],
        origin: Vec3,
        steps: [Vec3; 3],
        depth: &[[u8; MOST_BODIES]],
    ) -> Result<Self, RenderError> {
        expect_len(depth.len(), element_count(dims)?)?;
        inverse(steps)?;
        let max = device.limits().max_texture_dimension_3d;
        if dims.iter().any(|&n| n > max) {
            return Err(RenderError::TooLarge {
                what: "body",
                dims,
                limit: format!("{max} voxels per side"),
            });
        }
        let descriptor = wgpu::TextureDescriptor {
            label: Some("bodies"),
            size: extent(dims),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        };
        let bytes = crate::device::texture_bytes(&descriptor);
        let (texture, memory) = create_texture(device, "a body", &descriptor)?;
        let view = checked(device, "a body", || {
            // Some layers at a time, as the queue keeps a copy of each.
            let layer = dims[0] as usize * dims[1] as usize;
            let some = (crate::upload::CHUNK_BYTES / (4 * layer)).max(1);
            for (i, part) in depth.chunks(layer * some).enumerate() {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: (i * some) as u32,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    part.as_flattened(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * dims[0]),
                        rows_per_image: Some(dims[1]),
                    },
                    extent([dims[0], dims[1], (part.len() / layer) as u32]),
                );
                queue.submit([]);
            }
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        })?;
        Ok(Self {
            view,
            dims,
            origin,
            steps,
            bytes,
            _memory: memory,
        })
    }

    /// Graphics memory taken.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// What a surface looks like. Both are 0..=1; an opacity of 0 leaves it out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Paint {
    pub color: [f32; 3],
    pub opacity: f32,
}

/// Where the values of the volume go from below `value` to it or above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Isosurface {
    pub value: f32,
    pub paint: Paint,
}

/// Bodies and surfaces with their colours. A ray that goes through one meets it twice, in front
/// and behind. A mask of the volume hides its surfaces, but no body; the crop box cuts both.
#[derive(Clone, Debug)]
pub struct Solids<'a> {
    pub bodies: Option<&'a Bodies>,
    pub paints: [Paint; MOST_BODIES],
    pub surfaces: [Option<Isosurface>; MOST_SURFACES],
    pub light: Shading,
    /// Leaves out the volume itself.
    pub alone: bool,
}

/// `Solids` in raycast_solid.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct SolidParams {
    from_base: [[f32; 4]; 3],
    inverse: [[f32; 4]; 3],
    dims: [i32; 3],
    bodies: u32,
    light: [f32; 4],
    colors: [[f32; 4]; MOST_BODIES + MOST_SURFACES],
    values: [f32; MOST_SURFACES],
    alone: u32,
    unused: u32,
}

impl SolidParams {
    /// Bodies of `size` voxels per side that are as large as a volume of `dims`, so that every
    /// sample needs both.
    pub(super) fn everywhere(self, size: u32, dims: [i32; 3]) -> Self {
        let from_base = std::array::from_fn(|i| {
            let scale = size as f32 / dims[i] as f32;
            let mut row = [0.0; 4];
            (row[i], row[3]) = (scale, 0.5 * scale - 0.5);
            row
        });
        let mut colors = self.colors;
        colors[..MOST_BODIES].fill([1.0, 1.0, 1.0, 1e-6]);
        Self {
            from_base,
            inverse: from_base.map(|r: [f32; 4]| [r[0], r[1], r[2], 0.0]),
            dims: [size as i32; 3],
            bodies: 1,
            colors,
            ..self
        }
    }
}

impl Solids<'_> {
    /// As if everything was there, but so faint that no ray ends, for a measurement of the speed.
    pub(super) fn faint(value: f32) -> Self {
        let paint = Paint {
            color: [1.0; 3],
            opacity: 1e-6,
        };
        Solids {
            bodies: None,
            paints: [paint; MOST_BODIES],
            surfaces: [Some(Isosurface { value, paint }); MOST_SURFACES],
            light: Shading::default(),
            alone: false,
        }
    }

    pub(super) fn params(&self, base: &VolumeShape) -> Result<SolidParams, RenderError> {
        let l = self.light;
        let light = [l.ambient, l.diffuse, l.specular, l.power];
        let surfaces = self.surfaces.map(|s| {
            s.unwrap_or(Isosurface {
                value: 0.0,
                paint: Paint::default(),
            })
        });
        let color = |p: Paint| [p.color[0], p.color[1], p.color[2], p.opacity];
        let mut colors = [[0.0; 4]; MOST_BODIES + MOST_SURFACES];
        for (to, paint) in colors
            .iter_mut()
            .zip(self.paints.into_iter().chain(surfaces.map(|s| s.paint)))
        {
            *to = color(paint);
        }
        if self.bodies.is_none() {
            colors[..MOST_BODIES].fill([0.0; 4]);
        }
        let mut fractions = colors.iter().flatten().chain(&light[..3]);
        let values = surfaces.map(|s| s.value);
        if !fractions.all(|v| (0.0..=1.0).contains(v))
            || !(1.0..=1000.0).contains(&l.power)
            || !values.iter().all(|v| v.is_finite())
        {
            return Err(RenderError::InvalidRaycast(
                "colours, opacities and light of surfaces must be from 0 to 1",
            ));
        }
        let (mut from_base, mut turned, mut dims) = ([[0.0; 4]; 3], [[0.0; 4]; 3], [1; 3]);
        if let Some(bodies) = self.bodies {
            let to_voxel = inverse(bodies.steps)?;
            let first = minus(base.first_slice.origin, bodies.origin);
            let axes = steps(base);
            from_base = to_voxel.map(|row| {
                let [x, y, z] = axes.map(|axis| dot(row, axis));
                [x, y, z, dot(row, first)].map(|v| v as f32)
            });
            turned = to_voxel.map(|v| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0]);
            dims = bodies.dims.map(|n| n as i32);
        }
        if !from_base.iter().flatten().all(|v| v.is_finite()) {
            return Err(RenderError::DegenerateGeometry);
        }
        Ok(SolidParams {
            from_base,
            inverse: turned,
            dims,
            bodies: u32::from(self.bodies.is_some()),
            light,
            colors,
            values,
            alone: u32::from(self.alone),
            unused: 0,
        })
    }
}
