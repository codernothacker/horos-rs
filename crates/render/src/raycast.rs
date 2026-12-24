//! Three-dimensional views of a whole volume: projections, volume rendering and picking.
//!
//! A picture is an image like a reslice: draw [`RaycastTarget::image`] with
//! [`crate::Renderer`], which also enlarges a draft. Projections hold voxel values and still
//! need a window. Volume rendering gives colours.
//!
//! Each picture is cut into areas with a submission of their own, because Windows resets a
//! graphics card that is busy with one of them for two seconds.

mod scene;
#[cfg(test)]
mod timing;
mod transfer;

pub use scene::{Camera, CropBox, Projection, Ray, ViewFrom};
pub use transfer::{Preset, Shading, TransferFunction, TransferPoint, VolumeLook};

use crate::device::{checked, create_texture, wait};
use crate::memory::Reservation;
use crate::reslice::{Pipeline, areas, brick_entry, brick_source, fits_half};
use crate::upload::{array_view, element_count, expect_len, extent};
use crate::volume::MAX_BRICKS;
use crate::{
    GpuImage, GpuVolume, PASS_SAMPLES, RenderError, SOFTWARE_PASS_SAMPLES, ScalarFormat, SlabMode,
    support,
};
use scene::{combine, inverse, minus};
use std::sync::OnceLock;
use transfer::TABLE;
use viewer_types::{Vec3, Volume, dot};

/// Samples along the longest ray. A finer [`RaycastJob::gap`] is refused.
pub const MAX_RAY_SAMPLES: u32 = 16384;

/// [`Raycaster::pick`] takes the first point where a volume rendering reaches this opacity:
/// from there on, less than half of the light comes from behind.
pub const VISIBLE_OPACITY: f32 = 0.5;

/// Picking takes so many samples for one of the picture. Odd, so that those are among them.
const PICK_REFINE: u32 = 5;

/// How much to save while a view is moving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    /// Distance between samples as a part of the smallest distance between voxels.
    pub gap: f64,
    /// Screen pixels per side for one pixel of the picture.
    pub pixels: u32,
}

/// Two samples for each voxel.
pub const FULL: Quality = Quality {
    gap: 0.5,
    pixels: 1,
};

/// About an eighth of the work. Structures thinner than a voxel or two pixels can be missing or
/// too dark, so the full picture has to follow when the movement stops.
pub const DRAFT: Quality = Quality {
    gap: 1.0,
    pixels: 2,
};

impl Quality {
    /// The size of the target for a view of this size.
    pub fn size(&self, view: [u32; 2]) -> [u32; 2] {
        view.map(|n| n.div_ceil(self.pixels.max(1)))
    }
}

/// What the picture shows of each ray.
#[derive(Clone, Debug, PartialEq)]
pub enum RayMode {
    /// The mean, largest or smallest value; `outside` where a ray meets nothing.
    Projection { mode: SlabMode, outside: f32 },
    /// Colour and opacity.
    Volume(VolumeLook),
}

/// What to compute.
#[derive(Clone, Debug)]
pub struct RaycastJob<'a> {
    pub volume: &'a GpuVolume,
    pub camera: Camera,
    pub mode: RayMode,
    pub crop: Option<CropBox>,
    pub mask: Option<&'a VolumeMask>,
    /// The longest distance in mm between samples; see [`Quality::gap`].
    pub gap: f64,
}

impl<'a> RaycastJob<'a> {
    /// The whole volume.
    pub fn new(volume: &'a GpuVolume, camera: Camera, mode: RayMode, quality: Quality) -> Self {
        Self {
            volume,
            camera,
            mode,
            crop: None,
            mask: None,
            gap: quality.gap * voxel_distance(volume),
        }
    }
}

/// Between the closest neighbours, in mm.
fn voxel_distance(volume: &GpuVolume) -> f64 {
    let shape = &volume.shape;
    let g = &shape.first_slice;
    let slices = dot(shape.slice_step, shape.slice_step).sqrt();
    let used = [g.col_spacing, g.row_spacing, slices];
    used.into_iter().fold(f64::INFINITY, f64::min)
}

/// The difference between neighbours from which on shading has its full strength: a thousandth
/// of all values, 4 HU in a CT. Below it fades, as even material has no surface to light.
fn steep([min, max]: [f32; 2]) -> f64 {
    let largest = f64::from(min.abs().max(max.abs()));
    ((f64::from(max) - f64::from(min)) * 1e-3)
        .max(largest * 1e-5)
        .max(1e-30)
}

/// What [`Raycaster::pick`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    /// In patient space, on the ray of the pixel. Along the ray it is exact to a tenth of
    /// [`RaycastJob::gap`] for a maximum.
    pub position: Vec3,
    /// Interpolated between voxels.
    pub value: f32,
}

/// Which voxels are shown, one bit each. The rest is left out as if it were not there.
///
/// A sample belongs to its nearest voxel, but its value is interpolated with neighbours, also
/// with hidden ones. A mask that removes something bright should reach one voxel beyond it.
#[derive(Clone, Debug)]
pub struct VolumeMask {
    view: wgpu::TextureView,
    dims: [u32; 3],
    bytes: u64,
    _memory: Reservation,
}

/// Voxels of one texel per axis; also in the shader.
const MASK_BLOCK: [u32; 3] = [4, 4, 2];

impl VolumeMask {
    /// One byte per voxel in the order of [`Volume::voxels`]; 0 hides it.
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        dims: [u32; 3],
        visible: &[u8],
    ) -> Result<Self, RenderError> {
        expect_len(visible.len(), element_count(dims)?)?;
        let size: [u32; 3] = std::array::from_fn(|i| dims[i].div_ceil(MASK_BLOCK[i]));
        let max = device.limits().max_texture_dimension_3d;
        if size.iter().any(|&n| n > max) {
            return Err(RenderError::TooLarge {
                what: "mask",
                dims,
                limit: format!("{MASK_BLOCK:?} times {max} voxels"),
            });
        }
        let descriptor = wgpu::TextureDescriptor {
            label: Some("mask"),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::R32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        };
        let bytes = crate::device::texture_bytes(&descriptor);
        let (texture, memory) = create_texture(device, "a mask", &descriptor)?;
        let [nx, ny, _] = dims.map(|n| n as usize);
        let [w, h, _] = size.map(|n| n as usize);
        for (z, pair) in visible.chunks(2 * nx * ny).enumerate() {
            let mut layer = vec![0u32; w * h];
            for (i, _) in pair.iter().enumerate().filter(|(_, v)| **v != 0) {
                let (x, y, half) = (i % nx, i / nx % ny, i / (nx * ny));
                layer[x / 4 + w * (y / 4)] |= 1 << (x % 4 + 4 * (y % 4) + 16 * half);
            }
            checked(device, "a mask", || {
                let layout = wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size[0] * 4),
                    rows_per_image: Some(size[1]),
                };
                let texels = bytemuck::cast_slice(&layer);
                crate::upload::write(
                    queue,
                    &texture,
                    z as u32,
                    texels,
                    layout,
                    [size[0], size[1], 1],
                );
            })?;
        }
        let view = checked(device, "a mask", || {
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        })?;
        Ok(Self {
            view,
            dims,
            bytes,
            _memory: memory,
        })
    }

    /// For a volume in main memory, by value and index.
    pub fn from_volume(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &Volume,
        shown: impl Fn(usize, f32) -> bool,
    ) -> Result<Self, RenderError> {
        let voxels = volume.voxels.iter().enumerate();
        let visible: Vec<u8> = voxels.map(|(i, &v)| u8::from(shown(i, v))).collect();
        Self::upload(device, queue, volume.dims, &visible)
    }

    /// Graphics memory taken: an eighth of a byte per voxel.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    origin: [[f32; 4]; 3],
    ray: [[f32; 4]; 3],
    inverse: [[f32; 4]; 3],
    crop: [[f32; 4]; 3],
    dims: [i32; 3],
    max_count: i32,
    grid: [i32; 3],
    refine: i32,
    step: [i32; 3],
    mode: u32,
    light: [f32; 4],
    background: [f32; 3],
    shaded: u32,
    gap: f32,
    near: f32,
    outside: f32,
    threshold: f32,
    first: f32,
    scale: f32,
    steep: f32,
    pad: u32,
}

/// The `mode` of the shader for volume rendering; projections have 0 to 2.
const VOLUME: u32 = 3;

fn mode_number(mode: &RayMode) -> u32 {
    match mode {
        RayMode::Projection { mode, .. } => match mode {
            SlabMode::Mean => 0,
            SlabMode::Max => 1,
            SlabMode::Min => 2,
        },
        RayMode::Volume(_) => VOLUME,
    }
}

impl RaycastJob<'_> {
    /// Checks everything. `pixel` leaves only the ray of that one.
    fn params(
        &self,
        size: [u32; 2],
        pixel: Option<[f64; 2]>,
    ) -> Result<(Params, Vec<[f32; 4]>), RenderError> {
        let shape = &self.volume.shape;
        if self.mask.is_some_and(|m| m.dims != shape.dims) {
            return Err(RenderError::InvalidRaycast(
                "the mask is for another volume",
            ));
        }
        if !(self.gap.is_finite() && self.gap > 0.0) {
            return Err(RenderError::InvalidRaycast(
                "the distance between samples must be positive",
            ));
        }
        let g = &shape.first_slice;
        let to_voxel = inverse([
            g.row_dir.map(|v| v * g.col_spacing),
            g.col_dir.map(|v| v * g.row_spacing),
            shape.slice_step,
        ])?;
        let turned = |v: Vec3| to_voxel.map(|row| dot(row, v));

        let whole = CropBox::whole(shape);
        let mut longest = whole.longest();
        // Without a crop box every point is in the middle of it.
        let mut crop = [[0.0; 4]; 3];
        if let Some(cut) = &self.crop {
            let rows = inverse(cut.half_axes)?;
            longest = longest.min(cut.longest());
            let first = minus(g.origin, cut.center);
            let axes = [
                g.row_dir.map(|v| v * g.col_spacing),
                g.col_dir.map(|v| v * g.row_spacing),
                shape.slice_step,
            ];
            crop = rows.map(|row| {
                let [x, y, z] = axes.map(|axis| dot(row, axis));
                [x, y, z, dot(row, first)]
            });
        }
        let max_count = (longest / self.gap).ceil() + 1.0;
        if max_count.is_nan() || max_count > f64::from(MAX_RAY_SAMPLES) {
            return Err(RenderError::InvalidRaycast(
                "too many samples; choose a larger distance between them",
            ));
        }

        let mut rays = self.camera.rays(size)?;
        if let Some([x, y]) = pixel {
            for part in [&mut rays.origin, &mut rays.direction] {
                *part = [
                    combine(part[0], [(x, part[1]), (y, part[2])]),
                    [0.0; 3],
                    [0.0; 3],
                ];
            }
        }
        rays.origin[0] = minus(rays.origin[0], g.origin);

        let mut light = [0.0; 4];
        let mut background = [0.0; 3];
        let (mut shaded, mut outside) = (0, 0.0);
        let (mut table, mut first, mut scale) = (vec![[0.0; 4]; TABLE], 0.0, 0.0);
        match &self.mode {
            RayMode::Projection { outside: o, .. } => outside = *o,
            RayMode::Volume(look) => {
                (table, first, scale) = look.transfer.table();
                background = look.background;
                let mut fractions = background.to_vec();
                if let Some(s) = look.shading {
                    light = [s.ambient, s.diffuse, s.specular, s.power];
                    shaded = 1;
                    fractions.extend(&light[..3]);
                    if !(1.0..=1000.0).contains(&s.power) {
                        return Err(RenderError::InvalidRaycast(
                            "the power of the gloss must be from 1 to 1000",
                        ));
                    }
                }
                if !fractions.iter().all(|v| (0.0..=1.0).contains(v)) {
                    return Err(RenderError::InvalidRaycast(
                        "light and background must be from 0 to 1",
                    ));
                }
            }
        }
        let pack = |v: Vec3| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
        let params = Params {
            origin: rays.origin.map(|v| pack(turned(v))),
            ray: rays.direction.map(pack),
            inverse: to_voxel.map(pack),
            crop: crop.map(|row| row.map(|v| v as f32)),
            dims: shape.dims.map(|n| n as i32),
            max_count: max_count as i32,
            grid: self.volume.bricks.grid.map(|n| n as i32),
            refine: if pixel.is_some() {
                PICK_REFINE as i32
            } else {
                1
            },
            step: self.volume.bricks.step.map(|n| n as i32),
            mode: mode_number(&self.mode),
            light,
            background,
            shaded,
            gap: self.gap as f32,
            near: match self.camera.projection {
                Projection::Orthographic => -1e9,
                Projection::Perspective { .. } => 0.0,
            },
            outside,
            threshold: VISIBLE_OPACITY,
            first,
            scale,
            steep: (steep(self.volume.range) / voxel_distance(self.volume)) as f32,
            pad: 0,
        };
        let mut numbers = params.origin.iter().chain(&params.crop).flatten();
        if !numbers.all(|v| v.is_finite()) {
            return Err(RenderError::DegenerateGeometry);
        }
        Ok((params, table))
    }

    /// Of one sample, compared with one of a reslice.
    fn cost(&self) -> u32 {
        let shaded = matches!(&self.mode, RayMode::Volume(look) if look.shading.is_some());
        let base = match &self.mode {
            RayMode::Projection { .. } => 1,
            RayMode::Volume(_) => 2,
        };
        // Six more samples for the slope.
        base + 6 * u32::from(shaded) + u32::from(self.mask.is_some())
    }
}

/// Output of a [`Raycaster`], for one size and kind of [`RayMode`].
pub struct RaycastTarget {
    image: GpuImage,
    texture: wgpu::Texture,
    attachment: wgpu::TextureView,
}

impl RaycastTarget {
    fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> Result<Self, RenderError> {
        if size.contains(&0) {
            return Err(RenderError::Empty([size[0], size[1], 1]));
        }
        let max = device.limits().max_texture_dimension_2d;
        if size.iter().any(|&n| n > max) {
            return Err(RenderError::TooLarge {
                what: "3D view",
                dims: [size[0], size[1], 1],
                limit: format!("{max} pixels per side"),
            });
        }
        let layers = support::array_layers(device.adapter_info().backend, 1);
        let (texture, memory) = create_texture(
            device,
            "a 3D view",
            &wgpu::TextureDescriptor {
                label: Some("3D view"),
                size: extent([size[0], size[1], layers]),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        )?;
        let (view, attachment) = checked(device, "a 3D view", || {
            let attachment = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                array_layer_count: Some(1),
                ..Default::default()
            });
            (array_view(&texture), attachment)
        })?;
        Ok(Self {
            image: GpuImage {
                view,
                size,
                tile: size,
                tiles_x: 1,
                color: format == wgpu::TextureFormat::Rgba8Unorm,
                inverted: false,
                voi_lut: None,
                _memory: memory,
            },
            attachment,
            texture,
        })
    }

    /// The picture, ready to be a display layer.
    pub fn image(&self) -> &GpuImage {
        &self.image
    }

    /// Rgba8Unorm for volume rendering, opaque; else R32Float or R16Float. See
    /// [`crate::headless::read_texture`] and [`crate::headless::read_values`]. Only the first
    /// layer has a meaning.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Project,
    Render,
    Pick,
}

/// The shader for volumes of `bricks` textures at most, which start at binding 2, with the mask
/// after them.
fn shader(kind: Kind, bricks: u32, masked: bool) -> String {
    let mut source = String::from(include_str!("raycast.wgsl")) + &brick_source(bricks, 2);
    source += &if masked {
        let binding = bricks + 2;
        format!(
            "
            @group(0) @binding({binding}) var mask: texture_3d<u32>;
            fn hidden(v: vec3f) -> bool {{
                let i = clamp(vec3i(floor(v + 0.5)), vec3i(0), params.dims - 1);
                let bits = textureLoad(mask, i / vec3i(4, 4, 2), 0).r;
                let bit = (i.x & 3) | ((i.y & 3) << 2u) | ((i.z & 1) << 4u);
                return ((bits >> u32(bit)) & 1u) == 0u;
            }}"
        )
    } else {
        "\nfn hidden(v: vec3f) -> bool { return false; }".into()
    };
    let call = match kind {
        Kind::Project => "project(position.xy - 0.5)",
        Kind::Render => "render(position.xy - 0.5)",
        Kind::Pick => "pick(i32(position.x))",
    };
    source
        + &format!(
            "
            @fragment
            fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {{
                return {call};
            }}"
        )
}

/// Bricks that the shader for divided volumes can read. Every adapter allows 16 textures, and
/// the mask is one.
fn brick_places(divided: bool, masked: bool) -> u32 {
    match (divided, masked) {
        (false, _) => 1,
        (true, false) => MAX_BRICKS,
        (true, true) => MAX_BRICKS - 1,
    }
}

/// Casts rays through volumes. Shaders are made when they are first needed, which can take
/// some seconds with Direct3D for volumes in bricks.
pub struct Raycaster {
    /// Of projections, if the adapter can do them.
    format: Result<ScalarFormat, RenderError>,
    pass_samples: u64,
    /// By kind, then divided, then masked.
    pipelines: [OnceLock<Pipeline>; 12],
}

impl Raycaster {
    /// Works on every adapter. Where none of the float formats can be drawn to, projections are
    /// refused with [`RenderError::Unsupported`]; where only R16Float can, those of volumes
    /// that would lose more than [`crate::HALF_TOLERANCE`].
    pub fn new(device: &wgpu::Device) -> Result<Self, RenderError> {
        match support::reslice_format(device) {
            Err(RenderError::DeviceLost) => Err(RenderError::DeviceLost),
            format => Ok(Self::with(device, format)),
        }
    }

    /// With another format for projections.
    pub fn with_format(device: &wgpu::Device, format: ScalarFormat) -> Self {
        Self::with(device, Ok(format))
    }

    fn with(device: &wgpu::Device, format: Result<ScalarFormat, RenderError>) -> Self {
        Self {
            format,
            pass_samples: match device.adapter_info().device_type {
                wgpu::DeviceType::Cpu => SOFTWARE_PASS_SAMPLES,
                _ => PASS_SAMPLES,
            },
            pipelines: Default::default(),
        }
    }

    /// Changes how much one submission may do; see [`PASS_SAMPLES`]. The result is the same.
    pub fn with_pass_limit(self, samples: u64) -> Self {
        Self {
            pass_samples: samples,
            ..self
        }
    }

    fn format_of(&self, mode: &RayMode) -> Result<wgpu::TextureFormat, RenderError> {
        match mode {
            RayMode::Projection { .. } => Ok(self.format.clone()?.texture_format()),
            RayMode::Volume(_) => Ok(wgpu::TextureFormat::Rgba8Unorm),
        }
    }

    /// Of `size` pixels, for pictures of this kind of mode; keep it for the next ones.
    pub fn target(
        &self,
        device: &wgpu::Device,
        mode: &RayMode,
        size: [u32; 2],
    ) -> Result<RaycastTarget, RenderError> {
        RaycastTarget::new(device, size, self.format_of(mode)?)
    }

    /// Prepares a picture without drawing any of it. The number of pixels is that of `target`.
    ///
    /// For a window: call [`RaycastPasses::submit_next`] once or a few times per screen frame
    /// and drop the passes when the view changes. The target holds a mixture of both pictures
    /// until the last pass, so show the one before, from another target, until then.
    pub fn start(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        job: &RaycastJob,
        target: &RaycastTarget,
    ) -> Result<RaycastPasses, RenderError> {
        if target.texture.format() != self.format_of(&job.mode)? {
            return Err(RenderError::Unsupported {
                what: "a target for another kind of picture",
            });
        }
        if let RayMode::Projection { outside, .. } = job.mode
            && self.format == Ok(ScalarFormat::R16Float)
            && !fits_half(job.volume.range, outside)
        {
            return Err(RenderError::Unsupported {
                what: "projecting this volume, whose values need R32Float",
            });
        }
        let size = target.image.size;
        let (params, table) = job.params(size, None)?;
        let kind = match job.mode {
            RayMode::Projection { .. } => Kind::Project,
            RayMode::Volume(_) => Kind::Render,
        };
        let (pipeline, group) = self.bind(device, queue, kind, job, &params, &table)?;
        let samples = params.max_count as u32 * job.cost();
        let areas: Vec<_> = areas(size, samples, self.pass_samples).collect();
        Ok(RaycastPasses {
            attachment: target.attachment.clone(),
            pipeline,
            group,
            areas,
            next: 0,
        })
    }

    /// Draws a whole picture. Waits for the GPU so that no more than two passes are waiting in
    /// it: that keeps the rest of the system usable, but takes as long as the picture does.
    pub fn submit_job(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        job: &RaycastJob,
        target: &RaycastTarget,
    ) -> Result<(), RenderError> {
        let mut passes = self.start(device, queue, job, target)?;
        let mut before: Option<wgpu::SubmissionIndex> = None;
        while let Some(submitted) = passes.submit_next(device, queue)? {
            if let Some(index) = before.replace(submitted) {
                wait(device, Some(index))?;
            }
        }
        Ok(())
    }

    /// The point under a pixel of a picture of `size` pixels, whose first pixel has its centre
    /// at `[0.0, 0.0]`: for volume rendering the first one where the opacity from the viewer on
    /// reaches [`VISIBLE_OPACITY`], for a maximum or minimum where it is, or the nearest to the
    /// viewer of several. `None` where there is none. A mean has no such point and is refused
    /// with [`RenderError::Unsupported`].
    ///
    /// Give the job of the full picture, not of a draft. Waits for the GPU.
    pub fn pick(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        job: &RaycastJob,
        size: [u32; 2],
        pixel: [f64; 2],
    ) -> Result<Option<Pick>, RenderError> {
        if matches!(
            job.mode,
            RayMode::Projection {
                mode: SlabMode::Mean,
                ..
            }
        ) {
            return Err(RenderError::Unsupported {
                what: "a position in a mean, which belongs to no single point",
            });
        }
        let ray = job.camera.ray(size, pixel)?;
        let (params, table) = job.params(size, Some(pixel))?;
        let (pipeline, group) = self.bind(device, queue, Kind::Pick, job, &params, &table)?;
        let target = RaycastTarget::new(device, [3, 1], wgpu::TextureFormat::Rgba8Unorm)?;
        RaycastPasses {
            attachment: target.attachment.clone(),
            pipeline,
            group,
            areas: vec![[0, 0, 3, 1]],
            next: 0,
        }
        .submit_next(device, queue)?;
        let bytes = crate::headless::read_texture(device, queue, &target.texture)?;
        let [found, distance, value] = [0, 4, 8]
            .map(|i| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]));
        Ok((found != 0).then(|| Pick {
            position: combine(
                ray.origin,
                [(f64::from(f32::from_bits(distance)), ray.direction)],
            ),
            value: f32::from_bits(value),
        }))
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        kind: Kind,
        divided: bool,
        masked: bool,
    ) -> Result<&Pipeline, RenderError> {
        let slot =
            &self.pipelines[kind as usize * 4 + usize::from(divided) * 2 + usize::from(masked)];
        if let Some(made) = slot.get() {
            return Ok(made);
        }
        let bricks = brick_places(divided, masked);
        let mut entries = vec![
            crate::display::uniform_entry(0),
            crate::display::uniform_entry(1),
        ];
        entries.extend((2..bricks + 2).map(brick_entry));
        if masked {
            entries.push(wgpu::BindGroupLayoutEntry {
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                ..brick_entry(bricks + 2)
            });
        }
        let format = match kind {
            Kind::Project => self.format.clone()?.texture_format(),
            Kind::Render | Kind::Pick => wgpu::TextureFormat::Rgba8Unorm,
        };
        let source = shader(kind, bricks, masked);
        let made =
            crate::display::fullscreen_pipeline(device, "a 3D view", &source, &entries, format)?;
        Ok(slot.get_or_init(|| made))
    }

    /// The buffers belong to this one picture, so that it can be drawn over several frames
    /// while others start.
    fn bind(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kind: Kind,
        job: &RaycastJob,
        params: &Params,
        table: &[[f32; 4]],
    ) -> Result<(wgpu::RenderPipeline, wgpu::BindGroup), RenderError> {
        let divided = job.volume.brick_count() > 1;
        let places = brick_places(divided, job.mask.is_some());
        if job.volume.brick_count() > places as usize {
            return Err(RenderError::Unsupported {
                what: "a mask for a volume in 16 bricks",
            });
        }
        let (layout, pipeline) = self.pipeline(device, kind, divided, job.mask.is_some())?;
        let group = checked(device, "a 3D view", || {
            let buffer = |bytes: &[u8]| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("3D view"),
                    size: bytes.len() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                queue.write_buffer(&buffer, 0, bytes);
                buffer
            };
            let params = buffer(bytemuck::bytes_of(params));
            let table = buffer(bytemuck::cast_slice(table));
            // Unused places need some texture. The shader never picks them.
            let views = job.volume.views.iter().cycle().take(places as usize);
            let textures = views.chain(job.mask.map(|m| &m.view));
            let resources = [params.as_entire_binding(), table.as_entire_binding()]
                .into_iter()
                .chain(textures.map(wgpu::BindingResource::TextureView));
            let entries: Vec<_> = (0..)
                .zip(resources)
                .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("3D view"),
                layout,
                entries: &entries,
            })
        })?;
        Ok((pipeline.clone(), group))
    }
}

/// A picture on its way, from [`Raycaster::start`]. It keeps what it needs, also when the
/// volume or the target are dropped.
pub struct RaycastPasses {
    attachment: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    areas: Vec<[u32; 4]>,
    next: usize,
}

impl RaycastPasses {
    /// How many are done, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        (self.next, self.areas.len())
    }

    /// Hands the next area to the GPU and does not wait. `None` when all have been.
    pub fn submit_next(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Option<wgpu::SubmissionIndex>, RenderError> {
        let Some(&[x, y, width, height]) = self.areas.get(self.next) else {
            return Ok(None);
        };
        let load = if self.next == 0 {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        } else {
            wgpu::LoadOp::Load
        };
        let submitted = checked(device, "a 3D view", || {
            let mut encoder = device.create_command_encoder(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("3D view"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.attachment,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.set_scissor_rect(x, y, width, height);
            pass.draw(0..3, 0..1);
            drop(pass);
            queue.submit([encoder.finish()])
        })?;
        self.next += 1;
        Ok(Some(submitted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use naga::back::{glsl, hlsl};

    /// Every shader, translated for Direct3D 12 and for OpenGL as wgpu does it. Whether a driver
    /// accepts the result needs one.
    #[test]
    fn shaders_translate_for_direct3d_and_opengl() {
        for kind in [Kind::Project, Kind::Render, Kind::Pick] {
            for (divided, masked) in [(false, false), (false, true), (true, false), (true, true)] {
                let source = shader(kind, brick_places(divided, masked), masked);
                let name = format!("{kind:?} {divided} {masked}");
                let module = naga::front::wgsl::parse_str(&source)
                    .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
                // Nothing optional.
                let info = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::empty(),
                )
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));

                let options = hlsl::Options {
                    shader_model: hlsl::ShaderModel::V5_1,
                    fake_missing_bindings: true,
                    ..Default::default()
                };
                let pipeline = Default::default();
                let mut text = String::new();
                hlsl::Writer::new(&mut text, &options, &pipeline)
                    .write(&module, &info, None)
                    .unwrap_or_else(|e| panic!("{name}: {e:?}"));
                assert!(text.contains("fs_main"), "{name}");

                for version in [
                    glsl::Version::Desktop(330),
                    glsl::Version::new_gles(300),
                    glsl::Version::new_gles(310),
                ] {
                    let options = glsl::Options {
                        version,
                        ..Default::default()
                    };
                    let entry = glsl::PipelineOptions {
                        shader_stage: naga::ShaderStage::Fragment,
                        entry_point: "fs_main".into(),
                        multiview: None,
                    };
                    let mut text = String::new();
                    glsl::Writer::new(
                        &mut text,
                        &module,
                        &info,
                        &options,
                        &entry,
                        Default::default(),
                    )
                    .and_then(|mut w| w.write())
                    .unwrap_or_else(|e| panic!("{name} {version:?}: {e:?}"));
                    assert!(text.contains("void main"), "{name}");
                }
            }
        }
    }

    /// The textures and buffers fit the smallest limits that this crate asks of an adapter.
    #[test]
    fn bindings_fit_every_adapter() {
        for (divided, masked) in [(true, false), (true, true), (false, true)] {
            assert!(brick_places(divided, masked) + u32::from(masked) <= 16);
        }
        assert_eq!(TABLE * size_of::<[f32; 4]>(), 16 << 10);
        assert_eq!(size_of::<Params>() % 16, 0);
    }
}
