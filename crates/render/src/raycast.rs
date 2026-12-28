//! Three-dimensional views of a whole volume: projections, volume rendering and picking.
//!
//! A picture is an image like a reslice: draw [`RaycastTarget::image`] with
//! [`crate::Renderer`], which also enlarges a draft. Projections hold voxel values and still
//! need a window. Volume rendering gives colours.
//!
//! Each picture is cut into areas with a submission of their own, because Windows resets a
//! graphics card that is busy with one of them for two seconds. How large they may be is measured
//! with the heaviest rays when a shader is made: see [`Preparation`].

#[cfg(test)]
mod counting;
mod effort;
pub(crate) mod scene;
mod solid;
#[cfg(test)]
mod timing;
mod transfer;

pub use effort::Effort;
use effort::Most;
pub use scene::{Camera, CropBox, Projection, Ray, ViewFrom};
pub use solid::{Bodies, Isosurface, MOST_BODIES, MOST_SURFACES, Paint, Solids};
pub use transfer::{Preset, Shading, TransferFunction, TransferPoint, VolumeLook};

use crate::blocks::{WORDS, everything, without_bounds};
use crate::device::{checked, create_texture, wait};
use crate::memory::Reservation;
use crate::reslice::{
    PLACES, Pipeline, brick_entry, brick_places, brick_source, fragment, target_format,
};
use crate::upload::{CHUNK_BYTES, array_view, element_count, expect_len, extent};
use crate::volume::MAX_BRICKS;
use crate::{
    GpuImage, GpuVolume, PASS_SAMPLES, RenderError, SOFTWARE_PASS_SAMPLES, ScalarFormat, SlabMode,
    VolumeShape, support,
};
use scene::{combine, inverse, minus};
use solid::SolidParams;
use std::ops::Range;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use transfer::TABLE;
use viewer_types::{Vec3, Volume, dot};

/// Samples along the longest ray. A finer [`RaycastJob::gap`] is refused.
pub const MAX_RAY_SAMPLES: u32 = 16384;

/// [`Raycaster::pick`] takes the first point where a volume rendering reaches this opacity:
/// from there on, less than half of the light comes from behind.
pub const VISIBLE_OPACITY: f32 = 0.5;

/// How long one submission should take. Windows allows two seconds.
const PASS_TIME: Duration = Duration::from_millis(250);

/// The first ones of a picture take this part of it, by the speed of the trial. So they end in
/// time even if the adapter has become fifty times slower since then.
const CAREFUL: f64 = 8.0;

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

/// Another volume in a volume rendering, for example PET in CT. Both are where their own
/// geometry says, in the same patient space. It is not shaded, and neither the mask of the first
/// one nor [`Raycaster::pick`] knows it.
///
/// Where both have something, they are mixed as the materials they are: their densities add up,
/// and each gives as much of the colour as it takes of the light. So the order does not matter.
#[derive(Clone, Debug)]
pub struct Top<'a> {
    pub volume: &'a GpuVolume,
    pub transfer: TransferFunction,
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
    /// Not every sample of what is faint gets a light of its own.
    pub draft: bool,
    /// What [`Self::effort`] said of the same job, so that it is not asked again.
    pub effort: Option<Effort>,
    /// For volume rendering only: two projections are two pictures, one laid over the other.
    pub top: Option<Top<'a>>,
    /// For volume rendering without another volume on top.
    pub solids: Option<Solids<'a>>,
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
            draft: quality.gap > FULL.gap,
            effort: None,
            top: None,
            solids: None,
        }
    }

    /// Lays another volume into it, with samples close enough for both. Only volumes that are
    /// metres apart get fewer samples, because a ray has [`MAX_RAY_SAMPLES`].
    pub fn with_top(mut self, top: Top<'a>, quality: Quality) -> Self {
        let longest = reach(self.volume, top.volume);
        self.gap = (quality.gap * voxel_distance(top.volume))
            .min(self.gap)
            .max(longest / f64::from(MAX_RAY_SAMPLES - 2));
        self.top = Some(top);
        self
    }

    /// The longest way of a ray through all of it, mm.
    pub fn longest(&self) -> f64 {
        let all = match &self.top {
            Some(top) => reach(self.volume, top.volume),
            None => CropBox::whole(&self.volume.shape).longest(),
        };
        // The crop box cuts both.
        self.crop.as_ref().map_or(all, |c| all.min(c.longest()))
    }
}

/// The longest way of a ray from one of the volumes to the end of the other, mm.
fn reach(a: &GpuVolume, b: &GpuVolume) -> f64 {
    let corners = [a, b].map(|volume| {
        let CropBox { center, half_axes } = CropBox::whole(&volume.shape);
        (0..8).map(move |i: usize| {
            let side = |bit: usize| if i >> bit & 1 == 0 { -1.0 } else { 1.0 };
            combine(center, [0, 1, 2].map(|k| (side(k), half_axes[k])))
        })
    });
    let corners: Vec<Vec3> = corners.into_iter().flatten().collect();
    let far = |a: &Vec3, b: &Vec3| dot(minus(*a, *b), minus(*a, *b));
    let pairs = corners
        .iter()
        .flat_map(|a| corners.iter().map(move |b| far(a, b)));
    pairs.fold(0.0, f64::max).sqrt()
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
///
/// Sets of voxels come as rows of words. Every row starts with a new word and takes
/// `dims[0].div_ceil(64)` of them; the lowest bit is the first column, and 1 shows the voxel.
/// `viewer-volume-edit` holds them like that.
#[derive(Clone, Debug)]
pub struct VolumeMask {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    dims: [u32; 3],
    bytes: u64,
    _memory: Reservation,
}

/// Voxels of one texel per axis; also in the shader.
const MASK_BLOCK: [u32; 3] = [4, 4, 2];

impl VolumeMask {
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        dims: [u32; 3],
        shown: &[u64],
    ) -> Result<Self, RenderError> {
        expect_len(shown.len(), mask_words(dims)?)?;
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
        let view = checked(device, "a mask", || {
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        })?;
        let mut mask = Self {
            texture,
            view,
            dims,
            bytes,
            _memory: memory,
        };
        mask.update(device, queue, shown, &dims.map(|n| 0..n))?;
        Ok(mask)
    }

    /// Brings a box of columns, rows and slices up to date. `shown` is the whole set, which must
    /// not differ from the mask elsewhere.
    ///
    /// Work submitted before still uses the old mask, and clones show the new one. So a picture
    /// that is drawn in several passes has to start again. After an error the mask may be partly
    /// updated.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shown: &[u64],
        part: &[Range<u32>; 3],
    ) -> Result<(), RenderError> {
        expect_len(shown.len(), mask_words(self.dims)?)?;
        if (0..3).any(|i| part[i].start > part[i].end || part[i].end > self.dims[i]) {
            return Err(RenderError::InvalidRaycast(
                "the box is not inside the mask",
            ));
        }
        if part.iter().any(Range::is_empty) {
            return Ok(());
        }
        let [xs, ys, zs]: [Range<u32>; 3] = std::array::from_fn(|i| {
            part[i].start / MASK_BLOCK[i]..part[i].end.div_ceil(MASK_BLOCK[i])
        });
        let (width, height) = (xs.len(), ys.len());
        let layers = (CHUNK_BYTES / (4 * width * height)).max(1);
        let mut texels = Vec::new();
        for first in zs.clone().step_by(layers) {
            let depth = (zs.end - first).min(layers as u32);
            texels.clear();
            texels.resize(width * height * depth as usize, 0u32);
            let rows = texels.chunks_exact_mut(width);
            for (i, row) in rows.enumerate() {
                let (y, z) = (ys.start + (i % height) as u32, first + (i / height) as u32);
                self.pack(shown, [xs.start, y, z], row);
            }
            checked(device, "a mask", || {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: xs.start,
                            y: ys.start,
                            z: first,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytemuck::cast_slice(&texels),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * width as u32),
                        rows_per_image: Some(height as u32),
                    },
                    extent([width as u32, height as u32, depth]),
                );
                if first + depth < zs.end {
                    queue.submit([]);
                }
            })?;
        }
        Ok(())
    }

    /// A row of texels from the one at `start` on: four bits from each of eight rows of voxels.
    fn pack(&self, shown: &[u64], start: [u32; 3], texels: &mut [u32]) {
        let words = self.dims[0].div_ceil(64) as usize;
        let [_, height, depth] = self.dims;
        for i in 0..MASK_BLOCK[1] * MASK_BLOCK[2] {
            let y = start[1] * MASK_BLOCK[1] + i % MASK_BLOCK[1];
            let z = start[2] * MASK_BLOCK[2] + i / MASK_BLOCK[1];
            if y >= height || z >= depth {
                continue;
            }
            let row = &shown[words * (y as usize + height as usize * z as usize)..][..words];
            for (x, texel) in (start[0] as usize..).zip(&mut *texels) {
                let four = (row[x / 16] >> (x % 16 * 4)) as u32 & 0xF;
                *texel |= four << (4 * i);
            }
        }
    }

    /// For a volume in main memory, by value and index.
    pub fn from_volume(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &Volume,
        shown: impl Fn(usize, f32) -> bool,
    ) -> Result<Self, RenderError> {
        expect_len(volume.voxels.len(), element_count(volume.dims)?)?;
        let mut words = Vec::new();
        for (row, values) in volume.voxels.chunks(volume.dims[0] as usize).enumerate() {
            let first = row * volume.dims[0] as usize;
            words.extend(values.chunks(64).enumerate().map(|(part, values)| {
                let bits = values.iter().enumerate();
                bits.fold(0, |word, (i, &v)| {
                    word | u64::from(shown(first + part * 64 + i, v)) << i
                })
            }));
        }
        Self::upload(device, queue, volume.dims, &words)
    }

    /// Graphics memory taken: an eighth of a byte per voxel.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

fn mask_words(dims: [u32; 3]) -> Result<u64, RenderError> {
    element_count(dims)?;
    element_count([dims[0].div_ceil(64), dims[1], dims[2]])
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
    unmasked: u32,
    blocks: [i32; 3],
    block_shift: u32,
}

/// `Top` in raycast_top.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct TopParams {
    from_base: [[f32; 4]; 3],
    dims: [i32; 3],
    first: f32,
    grid: [i32; 3],
    scale: f32,
    step: [i32; 3],
    unused: f32,
}

/// Of colours and opacity.
type Table = Vec<[f32; 4]>;
/// Of the volume on top.
type Above = (TopParams, Table);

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
        if self.top.is_some() && !matches!(self.mode, RayMode::Volume(_)) {
            return Err(RenderError::InvalidRaycast(
                "a projection has one volume; lay the picture of the other over it",
            ));
        }
        if self.solids.is_some() && !matches!(self.mode, RayMode::Volume(_)) {
            return Err(RenderError::InvalidRaycast(
                "bodies and surfaces are for volume rendering only",
            ));
        }
        if self.solids.is_some() && self.top.is_some() {
            return Err(RenderError::InvalidRaycast(
                "bodies and surfaces need a picture of one volume",
            ));
        }
        let g = &shape.first_slice;
        let to_voxel = inverse(steps(shape))?;
        let turned = |v: Vec3| to_voxel.map(|row| dot(row, v));

        // Without a crop box every point is in the middle of it.
        let mut crop = [[0.0; 4]; 3];
        if let Some(cut) = &self.crop {
            let rows = inverse(cut.half_axes)?;
            let first = minus(g.origin, cut.center);
            let axes = steps(shape);
            crop = rows.map(|row| {
                let [x, y, z] = axes.map(|axis| dot(row, axis));
                [x, y, z, dot(row, first)]
            });
        }
        let max_count = (self.longest() / self.gap).ceil() + 1.0;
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
                if let Some(shading) = look.shading {
                    light = shading.checked()?;
                    shaded = 1 + u32::from(self.draft);
                }
                if !background.iter().all(|v| (0.0..=1.0).contains(v)) {
                    return Err(RenderError::InvalidRaycast(
                        "the background must be from 0 to 1",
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
            near: match self.camera.projection.eye() {
                None => -1e9,
                Some(_) => 0.0,
            },
            outside,
            threshold: VISIBLE_OPACITY,
            first,
            scale,
            steep: (steep(self.volume.range) / voxel_distance(self.volume)) as f32,
            unmasked: 0,
            blocks: self.volume.blocks.grid.map(|n| n as i32),
            block_shift: self.volume.blocks.shift,
        };
        let mut numbers = params.origin.iter().chain(&params.crop).flatten();
        if !numbers.all(|v| v.is_finite()) {
            return Err(RenderError::DegenerateGeometry);
        }
        Ok((params, table))
    }

    /// The blocks of the volume that a picture shows something of. All in a projection, where also
    /// what is dark has a value.
    fn seen(&self, params: &Params, table: &[[f32; 4]]) -> Arc<Vec<u32>> {
        #[cfg(test)]
        if counting::reads_all() {
            return Arc::new(everything());
        }
        match self.mode {
            RayMode::Projection { .. } => Arc::new(everything()),
            RayMode::Volume(_) => self.volume.blocks.seen(table, params.first, params.scale),
        }
    }

    /// What the shader needs to leave out blocks. For a maximum or minimum they are larger ones,
    /// with a bound in place of a bit; see [`crate::blocks::Bounds`].
    fn blocks(&self, kind: Kind, params: &Params, table: &[[f32; 4]]) -> (Params, Arc<Vec<u32>>) {
        let (RayMode::Projection { mode, .. }, Kind::Project | Kind::ProjectBits) =
            (&self.mode, kind)
        else {
            return (*params, self.seen(params, table));
        };
        let bounds = self.volume.blocks.bounds(*mode == SlabMode::Min);
        let words = Arc::clone(&bounds.words);
        #[cfg(test)]
        let words = match counting::reads_all() {
            true => Arc::new(without_bounds()),
            false => words,
        };
        let params = Params {
            blocks: bounds.grid.map(|n| n as i32),
            block_shift: bounds.shift,
            ..*params
        };
        (params, words)
    }

    /// Of one sample, compared with one of a reslice.
    fn cost(&self) -> u32 {
        let shaded = matches!(&self.mode, RayMode::Volume(look) if look.shading.is_some());
        let base = match &self.mode {
            RayMode::Projection { .. } => 1,
            RayMode::Volume(_) => 2,
        };
        // Six more samples for the slope.
        let first = base + 6 * u32::from(shaded) + u32::from(self.mask.is_some());
        first + 2 * u32::from(self.top.is_some()) + 2 * u32::from(self.solids.is_some())
    }

    /// The parameters and the table of the volume on top.
    fn top_params(&self) -> Result<Option<Above>, RenderError> {
        let Some(top) = &self.top else {
            return Ok(None);
        };
        let shape = &top.volume.shape;
        let to_voxel = inverse(steps(shape))?;
        let first = minus(
            self.volume.shape.first_slice.origin,
            shape.first_slice.origin,
        );
        let axes = steps(&self.volume.shape);
        let from_base = to_voxel.map(|row| {
            let [x, y, z] = axes.map(|axis| dot(row, axis));
            [x, y, z, dot(row, first)].map(|v| v as f32)
        });
        if !from_base.iter().flatten().all(|v| v.is_finite()) {
            return Err(RenderError::DegenerateGeometry);
        }
        let (table, first, scale) = top.transfer.table();
        let params = TopParams {
            from_base,
            dims: shape.dims.map(|n| n as i32),
            first,
            grid: top.volume.bricks.grid.map(|n| n as i32),
            scale,
            step: top.volume.bricks.step.map(|n| n as i32),
            unused: 0.0,
        };
        Ok(Some((params, table)))
    }
}

/// From a voxel to its neighbours, in patient space.
fn steps(shape: &VolumeShape) -> [Vec3; 3] {
    let g = &shape.first_slice;
    [
        g.row_dir.map(|v| v * g.col_spacing),
        g.col_dir.map(|v| v * g.row_spacing),
        shape.slice_step,
    ]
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
                bits: format == wgpu::TextureFormat::R32Uint,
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

    /// Rgba8Unorm for volume rendering, opaque; else as [`crate::ResliceTarget::texture`]. See
    /// [`crate::headless::read_texture`] and [`crate::headless::read_values`]. Only the first
    /// layer has a meaning.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Project,
    /// To [`ScalarFormat::R32Uint`].
    ProjectBits,
    Render,
    Pick,
}

impl Kind {
    /// Of its target.
    fn format(self) -> wgpu::TextureFormat {
        match self {
            Kind::Project => wgpu::TextureFormat::R32Float,
            Kind::ProjectBits => wgpu::TextureFormat::R32Uint,
            Kind::Render | Kind::Pick => wgpu::TextureFormat::Rgba8Unorm,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Project | Kind::ProjectBits => "projection",
            Kind::Render => "volume rendering",
            Kind::Pick => "picking",
        }
    }
}

/// The shader for volumes of `bricks` textures at most, which start at binding 2, with the mask
/// after them.
fn shader(kind: Kind, bricks: u32, masked: bool) -> String {
    let mut source = String::from(include_str!("raycast.wgsl")) + &brick_source(bricks, 2);
    source += match bricks {
        1 => include_str!("raycast_slope.wgsl"),
        // The voxels around a place can be in another brick. One loop, because Direct3D copies the
        // sampling of 16 bricks to every place that calls it.
        _ => {
            "
            fn slope_at(v: vec3f) -> vec3f {
                var slope = vec3f(0.0);
                for (var i = 0; i < 6; i++) {
                    let axis = i >> 1u;
                    let side = f32(i & 1) * 2.0 - 1.0;
                    let along = vec3f(f32(axis == 0), f32(axis == 1), f32(axis == 2));
                    slope += side * sample_volume(v + side * along) * along;
                }
                return slope;
            }"
        }
    };
    source += &if masked {
        let binding = bricks + 2;
        format!(
            "
            @group(0) @binding({binding}) var mask: texture_3d<u32>;
            fn hidden(v: vec3f) -> bool {{
                let i = clamp(vec3i(floor(v + 0.5)), vec3i(0), params.dims - 1);
                let bits = textureLoad(mask, i / vec3i(4, 4, 2), 0).r;
                let bit = (i.x & 3) | ((i.y & 3) << 2u) | ((i.z & 1) << 4u);
                return ((bits >> u32(bit)) & 1u) == 0u && params.unmasked == 0u;
            }}"
        )
    } else {
        "\nfn hidden(v: vec3f) -> bool { return false; }".into()
    };
    let call = match kind {
        Kind::Project | Kind::ProjectBits => "project(position.xy - 0.5)",
        Kind::Render => "render(position.xy - 0.5)",
        Kind::Pick => "pick(i32(position.x))",
    };
    source + &fragment(call, kind == Kind::ProjectBits)
}

/// The same for a volume rendering with another volume in it, whose parameters, table and
/// textures come after everything else.
fn shader_with_top(places: Places) -> String {
    let first = places.beside_top();
    let mut source = shader(Kind::Render, places.bricks, places.masked);
    source += include_str!("raycast_top.wgsl");
    source += &format!(
        "
        @group(0) @binding({first}) var<uniform> top: Top;
        @group(0) @binding({}) var<uniform> top_transfer: array<vec4f, 1024>;\n",
        first + 1
    );
    source += &brick_source(places.top, first + 2)
        .replace("interpolate", "interpolate_top")
        .replace("params.", "top.")
        .replace("brick", "top_brick");
    source.replace("render(position", "render_with_top(position")
}

/// The same with bodies and surfaces, also for picking.
fn shader_with_solids(kind: Kind, places: Places) -> String {
    let first = places.beside_top();
    let mut source = shader(kind, places.bricks, places.masked);
    source += include_str!("raycast_solid.wgsl");
    source += &format!(
        "
        @group(0) @binding({first}) var<uniform> solids: Solids;
        @group(0) @binding({}) var bodies: texture_3d<f32>;\n",
        first + 1
    );
    source
        .replace("render(position", "render_solids(position")
        .replace("pick(i32(position", "pick_solids(i32(position")
}

/// The textures that a shader has: every adapter allows 16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Places {
    /// For the bricks of the volume.
    bricks: u32,
    masked: bool,
    /// For those of the one on top, or 0.
    top: u32,
    /// For bodies, and never beside a volume on top.
    solids: bool,
}

impl Places {
    fn of(bricks: usize, masked: bool, top: Option<usize>) -> Result<Self, RenderError> {
        Self::with(bricks, masked, top, false)
    }

    fn with_solids(bricks: usize, masked: bool) -> Result<Self, RenderError> {
        Self::with(bricks, masked, None, true)
    }

    fn with(
        bricks: usize,
        masked: bool,
        top: Option<usize>,
        solids: bool,
    ) -> Result<Self, RenderError> {
        let top = top.map_or(0, brick_places);
        let left = MAX_BRICKS.saturating_sub(u32::from(masked) + top + u32::from(solids));
        let places = brick_places(bricks).min(left);
        if bricks > places as usize {
            return Err(RenderError::Unsupported {
                what: match top {
                    _ if solids => "bodies or surfaces in a volume that is so large",
                    0 => "a mask for a volume in 16 bricks",
                    _ => "a series on top of a volume that is so large",
                },
            });
        }
        Ok(Self {
            bricks: places,
            masked,
            top,
            solids,
        })
    }

    /// Picking does without the volume on top.
    fn for_job(job: &RaycastJob, kind: Kind) -> Result<Self, RenderError> {
        let top = job.top.as_ref().filter(|_| kind == Kind::Render);
        let top = top.map(|t| t.volume.brick_count());
        let (bricks, masked) = (job.volume.brick_count(), job.mask.is_some());
        Self::with(bricks, masked, top, job.solids.is_some())
    }

    /// The first binding of the volume on top, or of the bodies.
    fn beside_top(self) -> u32 {
        self.bricks + 2 + u32::from(self.masked)
    }

    /// The binding of the blocks that are seen.
    fn after_all(self) -> u32 {
        let top = if self.top > 0 { 2 + self.top } else { 0 };
        self.beside_top() + top + 2 * u32::from(self.solids)
    }

    fn source(self, kind: Kind) -> String {
        let source = match self.top {
            _ if self.solids => shader_with_solids(kind, self),
            0 => shader(kind, self.bricks, self.masked),
            _ => shader_with_top(self),
        };
        let source = source
            + &format!(
                "\n@group(0) @binding({}) var<uniform> seen: array<vec4u, {}>;\n",
                self.after_all(),
                WORDS / 4
            );
        #[cfg(test)]
        let source = counting::counted(source);
        source
    }
}

/// What it took to get a shader ready, and how much of its work fits into one submission.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preparation {
    /// "projection", "volume rendering" or "picking".
    pub what: &'static str,
    /// The number of bricks it can read.
    pub bricks: u32,
    /// Translating and compiling.
    pub shader: Duration,
    /// Drawing one pixel, when some drivers finish compiling.
    pub first_use: Duration,
    /// Samples that the adapter did in a second, each counted as in a reslice, along rays that
    /// miss nothing and end nowhere. `None` for picking, which is small.
    pub speed: Option<f64>,
    /// How many samples a submission has at most.
    pub pass_samples: u64,
}

struct Made {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    preparation: Preparation,
    places: Places,
    limit: Arc<Mutex<Limit>>,
}

/// What is known about the speed of a shader. A trial can only be too slow, because something
/// else needed the adapter or the processor. So the best one counts, and there is another one
/// when real passes are much faster.
#[derive(Clone, Copy, Debug)]
struct Limit {
    /// As in [`Preparation`]: zero for picking.
    speed: f64,
    pass_samples: u64,
    /// Not before this, and never two at once.
    again: Option<Instant>,
    /// Until the one after that.
    pause: Duration,
}

impl Limit {
    const PAUSE: Duration = Duration::from_secs(1);

    fn new(speed: f64, most: u64) -> Self {
        Self {
            speed,
            pass_samples: fitting(speed, most),
            again: Some(Instant::now()),
            pause: Self::PAUSE,
        }
    }

    /// After another trial. Where they say the same again and again, they become rare.
    fn learn(&mut self, speed: Option<f64>, most: u64, now: Instant) {
        let better = speed.is_some_and(|s| s > self.speed * 1.25);
        self.pause = if better { Self::PAUSE } else { self.pause * 2 };
        self.again = Some(now + self.pause);
        if let Some(speed) = speed.filter(|s| *s > self.speed) {
            (self.speed, self.pass_samples) = (speed, fitting(speed, most));
        }
    }

    /// Whether a trial may begin. Then no other one may before [`Self::learn`].
    fn take(&mut self, now: Instant) -> bool {
        self.again.take_if(|again| *again <= now).is_some()
    }
}

/// Samples of the first submissions of a picture, with `most` in any. Nothing is known of the
/// speed for picking, which is small.
fn careful(speed: f64, most: u64) -> u64 {
    match speed > 0.0 {
        true => fitting(speed / CAREFUL, most),
        false => most,
    }
}

/// Samples that take [`PASS_TIME`].
fn fitting(speed: f64, most: u64) -> u64 {
    ((speed * PASS_TIME.as_secs_f64()) as u64).clamp(1, most.max(1))
}

/// Everything for another trial, while a picture is on its way.
struct Retrial {
    volume: GpuVolume,
    top: Option<GpuVolume>,
    kind: Kind,
    places: Places,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    most: u64,
    limit: Arc<Mutex<Limit>>,
    trials: Arc<Mutex<Vec<Tried>>>,
}

/// So many trials are remembered, the last ones.
const TRIALS: usize = 32;

fn note(trials: &Mutex<Vec<Tried>>, tried: Tried) {
    let mut trials = lock(trials);
    if trials.len() == TRIALS {
        trials.remove(0);
    }
    trials.push(tried);
}

impl Retrial {
    fn run(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<f64, RenderError> {
        let bindings = (&self.layout, self.places);
        let (kind, format) = (self.kind, self.kind.format());
        let volumes = (&self.volume, self.top.as_ref());
        let trial = Trial::new(device, queue, kind, volumes, bindings, format)?;
        let tried = trial.speed(device, queue, &self.pipeline, self.most, kind)?;
        note(&self.trials, tried);
        Ok(tried.speed)
    }

    /// On a thread, as it waits for the adapter. Nothing when it is too soon for another one.
    fn start(self: &Arc<Self>, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !lock(&self.limit).take(Instant::now()) {
            return;
        }
        let (ours, device, queue) = (Arc::clone(self), device.clone(), queue.clone());
        let thread = std::thread::Builder::new().name("3d-trial".into());
        let started = thread.spawn(move || {
            // An error also comes to the picture, which reports it.
            let speed = ours.run(&device, &queue).ok();
            lock(&ours.limit).learn(speed, ours.most, Instant::now());
        });
        if started.is_err() {
            lock(&self.limit).learn(None, self.most, Instant::now());
        }
    }
}

/// A second thread that needs the same shader waits for it.
#[derive(Default)]
struct Slot {
    made: OnceLock<Made>,
    making: Mutex<()>,
}

/// Casts rays through volumes.
///
/// The shader for a kind of picture and a number of bricks is made when it is first needed,
/// which can take a second or two with Direct3D. So that no picture waits for that, call
/// [`Self::prepare_in_background`] after a volume was uploaded.
pub struct Raycaster {
    /// Of projections, if the adapter can do them.
    format: Result<ScalarFormat, RenderError>,
    pass_samples: u64,
    /// For [`RaycastPasses::submit_part`].
    part_samples: u64,
    /// By kind, then masked, then the logarithm of the places for bricks.
    slots: [Slot; 4 * 2 * PLACES],
    /// Of volume rendering with another volume: by its places, then as those.
    with_top: [Slot; PLACES * 2 * PLACES],
    /// Of volume rendering and of picking with bodies: as `slots`.
    with_solids: [Slot; 2 * 2 * PLACES],
    trials: Arc<Mutex<Vec<Tried>>>,
}

impl Raycaster {
    /// Works on every adapter. Where neither format can be drawn to, projections are
    /// refused with [`RenderError::Unsupported`].
    pub fn new(device: &wgpu::Device) -> Result<Self, RenderError> {
        match support::format(device) {
            Err(RenderError::DeviceLost) => Err(RenderError::DeviceLost),
            format => Ok(Self::with(device, format)),
        }
    }

    /// With R32Float or R32Uint for projections, whatever is best on the adapter.
    pub fn with_format(device: &wgpu::Device, format: ScalarFormat) -> Self {
        Self::with(device, target_format(format))
    }

    fn with(device: &wgpu::Device, format: Result<ScalarFormat, RenderError>) -> Self {
        let most = match device.adapter_info().device_type {
            wgpu::DeviceType::Cpu => SOFTWARE_PASS_SAMPLES,
            _ => PASS_SAMPLES,
        };
        Self {
            format,
            pass_samples: most,
            part_samples: most,
            slots: std::array::from_fn(|_| Slot::default()),
            with_top: std::array::from_fn(|_| Slot::default()),
            with_solids: std::array::from_fn(|_| Slot::default()),
            trials: Arc::default(),
        }
    }

    /// Lowers how much one submission may do, which is otherwise at most [`PASS_SAMPLES`] or
    /// [`SOFTWARE_PASS_SAMPLES`] and as measured. The result is the same.
    pub fn with_pass_limit(self, samples: u64) -> Self {
        Self {
            pass_samples: samples,
            ..self
        }
    }

    /// Of the target for this kind of picture.
    pub fn format_of(&self, mode: &RayMode) -> Result<wgpu::TextureFormat, RenderError> {
        match mode {
            RayMode::Projection { .. } => Ok(self.format.clone()?.texture_format()),
            RayMode::Volume(_) => Ok(wgpu::TextureFormat::Rgba8Unorm),
        }
    }

    /// Of `size` pixels, for pictures of this kind; keep it for the next ones.
    pub fn target(
        &self,
        device: &wgpu::Device,
        mode: &RayMode,
        size: [u32; 2],
    ) -> Result<RaycastTarget, RenderError> {
        RaycastTarget::new(device, size, self.format_of(mode)?)
    }

    fn kind_of(&self, mode: &RayMode) -> Result<Kind, RenderError> {
        Ok(match (mode, self.format_of(mode)?) {
            (RayMode::Volume(_), _) => Kind::Render,
            (_, wgpu::TextureFormat::R32Uint) => Kind::ProjectBits,
            _ => Kind::Project,
        })
    }

    /// Prepares a picture without drawing any of it. The number of pixels is that of `target`.
    ///
    /// For a window: call [`RaycastPasses::submit_next`] once or a few times per screen frame
    /// and drop the passes when the view changes. The target holds a mixture of both pictures
    /// until the last pass, so show the one before, from another target, until then.
    ///
    /// Waits while the shader is made, unless [`Self::is_ready`].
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
        let size = target.image.size;
        let (params, table) = job.params(size, None)?;
        let kind = self.kind_of(&job.mode)?;
        let (made, group) = self.bind(device, queue, kind, job, &params, &table)?;
        let effort = match &job.effort {
            Some(effort) => effort.clone(),
            None => job.effort()?,
        };
        let limit = *lock(&made.limit);
        let pass_samples = limit.pass_samples;
        Ok(RaycastPasses {
            attachment: target.attachment.clone(),
            pipeline: made.pipeline.clone(),
            group,
            _memory: Reservation::new("a 3D view", 4 * WORDS as u64)?,
            size,
            next: [0, 0],
            pixel_samples: job.heaviest(),
            effort,
            now: careful(limit.speed, pass_samples),
            part: careful(limit.speed, self.part_samples),
            part_samples: self.part_samples,
            limit: Arc::clone(&made.limit),
            early: 0,
            // Not beside drafts: somebody turns the volume, and the next one would wait for it.
            retrial: (pass_samples < self.pass_samples && !job.draft).then(|| {
                Arc::new(Retrial {
                    volume: job.volume.clone(),
                    top: job.top.as_ref().map(|t| t.volume.clone()),
                    kind,
                    places: made.places,
                    layout: made.layout.clone(),
                    pipeline: made.pipeline.clone(),
                    most: self.pass_samples,
                    limit: Arc::clone(&made.limit),
                    trials: Arc::clone(&self.trials),
                })
            }),
            clock: Default::default(),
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
        let (made, group) = self.bind(device, queue, Kind::Pick, job, &params, &table)?;
        let target = RaycastTarget::new(device, [3, 1], wgpu::TextureFormat::Rgba8Unorm)?;
        checked(device, "a 3D view", || {
            let area = [0, 0, 3, 1];
            draw(
                device,
                queue,
                &target.attachment,
                &made.pipeline,
                &group,
                area,
                None,
            );
        })?;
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

    /// Makes the shaders for all pictures of a volume, and for picking, and measures how fast
    /// they are. Waits for the GPU; what is ready already costs nothing. `masked` is for jobs
    /// with a mask.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &GpuVolume,
        masked: bool,
    ) -> Result<Vec<Preparation>, RenderError> {
        let mut made = self.prepare_projection(device, queue, volume, masked)?;
        made.extend(self.prepare_rendering(device, queue, volume, masked)?);
        Ok(made)
    }

    /// The part of [`Self::prepare`] for projections. Nothing where the adapter has none.
    pub fn prepare_projection(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &GpuVolume,
        masked: bool,
    ) -> Result<Vec<Preparation>, RenderError> {
        let projection = RayMode::Projection {
            mode: SlabMode::Max,
            outside: 0.0,
        };
        let projection = self.kind_of(&projection).ok();
        let places = Places::of(volume.brick_count(), masked, None)?;
        let volumes = (volume, None);
        self.prepare_kinds(device, queue, volumes, places, projection.as_slice())
    }

    /// The other part of it, for volume rendering and for picking.
    pub fn prepare_rendering(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &GpuVolume,
        masked: bool,
    ) -> Result<Vec<Preparation>, RenderError> {
        let places = Places::of(volume.brick_count(), masked, None)?;
        let kinds = [Kind::Render, Kind::Pick];
        self.prepare_kinds(device, queue, (volume, None), places, &kinds)
    }

    /// For volume rendering with another volume in it, see [`Top`].
    pub fn prepare_with_top(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &GpuVolume,
        top: &GpuVolume,
        masked: bool,
    ) -> Result<Vec<Preparation>, RenderError> {
        let places = Places::of(volume.brick_count(), masked, Some(top.brick_count()))?;
        let volumes = (volume, Some(top));
        self.prepare_kinds(device, queue, volumes, places, &[Kind::Render])
    }

    /// For volume rendering with bodies or surfaces and for picking in it, see [`Solids`].
    pub fn prepare_with_solids(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &GpuVolume,
        masked: bool,
    ) -> Result<Vec<Preparation>, RenderError> {
        let places = Places::with_solids(volume.brick_count(), masked)?;
        let kinds = [Kind::Render, Kind::Pick];
        self.prepare_kinds(device, queue, (volume, None), places, &kinds)
    }

    /// The last measurements of the speed.
    pub fn trials(&self) -> Vec<Tried> {
        lock(&self.trials).clone()
    }

    fn prepare_kinds(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volumes: Volumes,
        places: Places,
        kinds: &[Kind],
    ) -> Result<Vec<Preparation>, RenderError> {
        kinds
            .iter()
            .map(|&kind| {
                let made = self.made(device, queue, kind, volumes, places)?;
                let mut preparation = made.preparation;
                if let Some(speed) = &mut preparation.speed {
                    let limit = *lock(&made.limit);
                    (*speed, preparation.pass_samples) = (limit.speed, limit.pass_samples);
                }
                Ok(preparation)
            })
            .collect()
    }

    /// [`Self::prepare`] on a thread of its own.
    pub fn prepare_in_background(
        self: &Arc<Self>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &GpuVolume,
        masked: bool,
    ) -> JoinHandle<Result<Vec<Preparation>, RenderError>> {
        let caster = self.clone();
        let (device, queue, volume) = (device.clone(), queue.clone(), volume.clone());
        std::thread::spawn(move || caster.prepare(&device, &queue, &volume, masked))
    }

    /// Whether a picture of this kind can start without waiting for its shader.
    pub fn is_ready(&self, volume: &GpuVolume, mode: &RayMode, masked: bool) -> bool {
        Places::of(volume.brick_count(), masked, None).is_ok_and(|places| {
            self.kind_of(mode)
                .is_ok_and(|kind| self.slot(kind, places).made.get().is_some())
        })
    }

    /// The same for a volume rendering with another volume in it. A combination that has no
    /// shader is ready, too: [`Self::start`] says why.
    pub fn is_ready_with_top(&self, volume: &GpuVolume, top: &GpuVolume, masked: bool) -> bool {
        Places::of(volume.brick_count(), masked, Some(top.brick_count()))
            .map_or(true, |p| self.slot(Kind::Render, p).made.get().is_some())
    }

    /// The same for a volume rendering with bodies or surfaces.
    pub fn is_ready_with_solids(&self, volume: &GpuVolume, masked: bool) -> bool {
        Places::with_solids(volume.brick_count(), masked)
            .map_or(true, |p| self.slot(Kind::Render, p).made.get().is_some())
    }

    fn slot(&self, kind: Kind, places: Places) -> &Slot {
        // 15 beside a mask counts as 16, and so on: what is beside it is always the same.
        let size = |places: u32| places.next_power_of_two().ilog2() as usize;
        let masked = usize::from(places.masked);
        match places.top {
            _ if places.solids => {
                let kind = usize::from(kind == Kind::Pick);
                &self.with_solids[(kind * 2 + masked) * PLACES + size(places.bricks)]
            }
            0 => &self.slots[(kind as usize * 2 + masked) * PLACES + size(places.bricks)],
            n => &self.with_top[(size(n) * 2 + masked) * PLACES + size(places.bricks)],
        }
    }

    fn made(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kind: Kind,
        volumes: Volumes,
        places: Places,
    ) -> Result<&Made, RenderError> {
        let slot = self.slot(kind, places);
        if let Some(made) = slot.made.get() {
            return Ok(made);
        }
        let _making = slot.making.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(made) = slot.made.get() {
            return Ok(made);
        }
        let format = kind.format();
        let started = Instant::now();
        let (layout, pipeline) = pipeline(device, &places.source(kind), places, format)?;
        let shader = started.elapsed();
        let trial = Trial::new(device, queue, kind, volumes, (&layout, places), format)?;
        let first_use = trial.first_use(device, queue, &pipeline)?;
        let speed = match kind {
            Kind::Pick => None,
            _ => {
                let most = self.pass_samples;
                let tried = trial.speed(device, queue, &pipeline, most, kind)?;
                note(&self.trials, tried);
                Some(tried.speed)
            }
        };
        let pass_samples = speed.map_or(self.pass_samples, |s| fitting(s, self.pass_samples));
        let preparation = Preparation {
            what: kind.name(),
            bricks: places.bricks,
            shader,
            first_use,
            speed,
            pass_samples,
        };
        Ok(slot.made.get_or_init(|| Made {
            layout,
            pipeline,
            preparation,
            places,
            limit: Arc::new(Mutex::new(Limit::new(
                speed.unwrap_or(0.0),
                self.pass_samples,
            ))),
        }))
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
    ) -> Result<(&Made, wgpu::BindGroup), RenderError> {
        let places = Places::for_job(job, kind)?;
        let top = job.top.as_ref().filter(|_| places.top > 0);
        let volumes = (job.volume, top.map(|t| t.volume));
        let made = self.made(device, queue, kind, volumes, places)?;
        let mask = job.mask.map(|m| &m.view);
        let over = match places.top {
            0 => None,
            _ => job.top_params()?,
        };
        let solids = match &job.solids {
            Some(solids) => Some(solids.params(&job.volume.shape)?),
            None => None,
        };
        let (params, seen) = &job.blocks(kind, params, table);
        let group = checked(device, "a 3D view", || {
            let uniforms = (params, table, over.as_ref(), &seen[..]);
            let bodies = job.solids.as_ref().map(|s| match s.bodies {
                Some(bodies) => bodies.view.clone(),
                None => small(device, wgpu::TextureFormat::Rgba8Unorm, [1; 3]),
            });
            let others = (mask, solids.as_ref().zip(bodies.as_ref()));
            group(
                device,
                queue,
                &made.layout,
                volumes,
                places,
                others,
                uniforms,
            )
        })?;
        Ok((made, group))
    }
}

fn pipeline(
    device: &wgpu::Device,
    source: &str,
    places: Places,
    format: wgpu::TextureFormat,
) -> Result<Pipeline, RenderError> {
    let mut entries = vec![
        crate::display::uniform_entry(0),
        crate::display::uniform_entry(1),
    ];
    entries.extend((2..places.bricks + 2).map(brick_entry));
    if places.masked {
        entries.push(wgpu::BindGroupLayoutEntry {
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Uint,
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            ..brick_entry(places.bricks + 2)
        });
    }
    if places.top > 0 {
        let first = places.beside_top();
        entries.extend([first, first + 1].map(crate::display::uniform_entry));
        entries.extend((first + 2..first + 2 + places.top).map(brick_entry));
    }
    if places.solids {
        let first = places.beside_top();
        entries.push(crate::display::uniform_entry(first));
        entries.push(brick_entry(first + 1));
    }
    entries.push(crate::display::uniform_entry(places.after_all()));
    crate::display::fullscreen_pipeline(
        device,
        "a 3D view",
        source,
        &entries,
        ("fs_main", format.into()),
    )
}

/// The one that a picture is of, and the one on top.
type Volumes<'a> = (&'a GpuVolume, Option<&'a GpuVolume>);
/// A mask, and bodies with their parameters.
type Others<'a> = (
    Option<&'a wgpu::TextureView>,
    Option<(&'a SolidParams, &'a wgpu::TextureView)>,
);

/// The parameters, the table, those of the volume on top, and the blocks that are seen.
type Uniforms<'a> = (&'a Params, &'a [[f32; 4]], Option<&'a Above>, &'a [u32]);

/// An empty texture in place of one that is not there. Outside the memory budget.
fn small(device: &wgpu::Device, format: wgpu::TextureFormat, size: [u32; 3]) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("nothing"),
        size: extent(size),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    (volume, top): Volumes,
    places: Places,
    (mask, solids): Others,
    (params, table, over, seen): Uniforms,
) -> wgpu::BindGroup {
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
    let over = over.map(|(params, table)| {
        [
            buffer(bytemuck::bytes_of(params)),
            buffer(bytemuck::cast_slice(table)),
        ]
    });
    let seen = buffer(bytemuck::cast_slice(seen));
    let solid = solids.map(|(params, _)| buffer(bytemuck::bytes_of(params)));
    // Unused places need some texture. The shader never picks them.
    let views = volume.views.iter().cycle().take(places.bricks as usize);
    let above = top.map(|t| t.views.iter().cycle().take(places.top as usize));
    let resources = [params.as_entire_binding(), table.as_entire_binding()]
        .into_iter()
        .chain(views.chain(mask).map(wgpu::BindingResource::TextureView))
        .chain(over.iter().flatten().map(wgpu::Buffer::as_entire_binding))
        .chain(
            above
                .into_iter()
                .flatten()
                .map(wgpu::BindingResource::TextureView),
        )
        .chain(solid.iter().map(wgpu::Buffer::as_entire_binding))
        .chain(solids.map(|(_, view)| wgpu::BindingResource::TextureView(view)))
        .chain([seen.as_entire_binding()]);
    let entries: Vec<_> = (0..)
        .zip(resources)
        .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("3D view"),
        layout,
        entries: &entries,
    })
}

/// One submission for one area. The first area of a picture clears the rest.
fn draw(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    attachment: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
    [x, y, width, height]: [u32; 4],
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
) -> wgpu::SubmissionIndex {
    let load = if [x, y] == [0, 0] {
        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
    } else {
        wgpu::LoadOp::Load
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("3D view"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: attachment,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        timestamp_writes,
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.set_scissor_rect(x, y, width, height);
    pass.draw(0..3, 0..1);
    drop(pass);
    queue.submit([encoder.finish()])
}

/// A small picture of the heaviest kind: every ray goes through all slices, shaded and too faint
/// to end early, and no mask hides anything. So no real pass of as many samples takes longer,
/// whatever the first ones of a picture look like.
struct Trial {
    attachment: wgpu::TextureView,
    group: wgpu::BindGroup,
    /// Of one pixel.
    samples: u64,
    clock: Option<AdapterClock>,
}

/// What a portion of a trial took.
#[derive(Clone, Copy, Debug)]
struct Took {
    /// With everything that it waited for, for example frames of a window.
    whole: Duration,
    /// By the clock of the adapter, from its begin to its end.
    work: Option<Duration>,
}

/// Tells how long the adapter worked, without the time in its queue.
struct AdapterClock {
    set: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    read: wgpu::Buffer,
    /// Of a tick, in nanoseconds.
    period: f64,
}

impl AdapterClock {
    const BYTES: u64 = 16;

    /// When the device was made with it.
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        // Only software adapters need it, and with OpenGL there is none of interest.
        let there = device.features().contains(wgpu::Features::TIMESTAMP_QUERY)
            && device.adapter_info().backend != wgpu::Backend::Gl;
        if !there {
            return None;
        }
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trial"),
                size: Self::BYTES,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("trial"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            read: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            period: f64::from(queue.get_timestamp_period()),
        })
    }

    fn writes(&self, first: bool, last: bool) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        (first || last).then(|| wgpu::RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: first.then_some(0),
            end_of_pass_write_index: last.then_some(1),
        })
    }

    /// Submits the reading of it.
    fn fetch(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> (wgpu::SubmissionIndex, Receiver<bool>) {
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.resolve_query_set(&self.set, 0..2, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.read, 0, Self::BYTES);
        let index = queue.submit([encoder.finish()]);
        let (say, answer) = channel();
        self.read
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = say.send(r.is_ok());
            });
        (index, answer)
    }

    /// After waiting for that submission. Another thread may be the one that is told.
    fn read(&self, answer: &Receiver<bool>) -> Option<Duration> {
        if !answer.recv_timeout(Duration::from_secs(1)).ok()? {
            return None;
        }
        let ticks = {
            let bytes = self.read.slice(..).get_mapped_range().ok()?;
            let tick = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
            tick(8).checked_sub(tick(0))
        };
        self.read.unmap();
        let nanoseconds = ticks.filter(|t| *t > 0)? as f64 * self.period;
        Some(Duration::from_nanos(nanoseconds as u64))
    }
}

impl Trial {
    const SIZE: u32 = 128;
    /// Voxels per side of the bodies.
    const BODY: u32 = 4;
    /// Of the first measurement. A tenth of a second at 300 000 samples per second, a hundredth
    /// of what the software adapter of Windows does.
    const FIRST: u64 = 32 << 10;
    /// Long enough to measure.
    const ENOUGH: Duration = Duration::from_millis(10);
    /// The work of a portion, at most. The next one is submitted when it is finished, so a
    /// frame of a window waits for no more than one.
    const PORTION: Duration = Duration::from_millis(60);
    /// Between two of them, so that such a frame gets in.
    const ROOM: Duration = Duration::from_millis(3);
    /// Two speeds are the same when neither is more than so many times the other.
    const SAME: f64 = 1.25;
    /// So many submissions of the largest size in a portion.
    const PARTS: u64 = 32;
    /// Then the best one counts, as well as after ...
    const PORTIONS: u32 = 12;
    /// ... so long in all, since somebody may be waiting for the first picture. There can be
    /// another trial beside that.
    const LONGEST: Duration = Duration::from_millis(500);

    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kind: Kind,
        (volume, top): Volumes,
        (layout, places): (&wgpu::BindGroupLayout, Places),
        format: wgpu::TextureFormat,
    ) -> Result<Self, RenderError> {
        let shape = &volume.shape;
        let whole = CropBox::whole(shape);
        let sides = whole.half_axes.map(|v| 2.0 * dot(v, v).sqrt());
        let mode = match kind {
            Kind::Render => RayMode::Volume(VolumeLook {
                transfer: TransferFunction::faint(),
                shading: Some(Shading::default()),
                background: [0.0; 3],
            }),
            _ => RayMode::Projection {
                mode: SlabMode::Max,
                outside: 0.0,
            },
        };
        let mut job = RaycastJob::new(
            volume,
            Camera {
                focus: whole.center,
                direction: shape.slice_step,
                up: shape.first_slice.col_dir,
                field: [sides[0] * 0.8, sides[1] * 0.8],
                projection: Projection::Orthographic,
            },
            mode,
            FULL,
        );
        // Few samples per pixel allow small steps.
        job.gap = job.gap.max(whole.longest() / 2048.0);
        let (mut params, table) = job.params([Self::SIZE; 2], None)?;
        params.unmasked = 1;
        // Its own place does not matter, nor the distance between its voxels.
        job.top = top.map(|volume| Top {
            volume,
            transfer: TransferFunction::faint(),
        });
        let mut over = job.top_params()?;
        if let Some((over, _)) = &mut over {
            // As if both were in the same place, so that every sample needs both.
            over.from_base = std::array::from_fn(|i| {
                let scale = over.dims[i] as f32 / params.dims[i] as f32;
                let mut row = [0.0; 4];
                (row[i], row[3]) = (scale, 0.5 * scale - 0.5);
                row
            });
        }
        let mut solids = None;
        if places.solids {
            let [low, high] = volume.range;
            let faint = Solids::faint(low + (high - low) / 2.0);
            solids = Some(faint.params(shape)?.everywhere(Self::BODY, params.dims));
            job.solids = Some(faint);
        }
        let masked = places.masked;
        let samples =
            (sides[2] / job.gap).ceil() as u64 * u64::from(job.cost() + u32::from(masked));
        let (attachment, group, clock, index) = checked(device, "a 3D view", || {
            // Outside the memory budget, as all of it is small and soon gone.
            let picture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("trial"),
                size: extent([Self::SIZE, Self::SIZE, 1]),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let attachment = picture.create_view(&wgpu::TextureViewDescriptor::default());
            let mask = masked.then(|| small(device, wgpu::TextureFormat::R32Uint, [1; 3]));
            let body = || small(device, wgpu::TextureFormat::Rgba8Unorm, [Self::BODY; 3]);
            let bodies = places.solids.then(body);
            let volumes = (volume, top);
            // As if there was something everywhere.
            let (params, _) = job.blocks(kind, &params, &table);
            let seen = match kind {
                Kind::Project | Kind::ProjectBits => without_bounds(),
                Kind::Render | Kind::Pick => everything(),
            };
            let uniforms = (&params, &table[..], over.as_ref(), &seen[..]);
            let others = (mask.as_ref(), solids.as_ref().zip(bodies.as_ref()));
            let group = group(device, queue, layout, volumes, places, others, uniforms);
            // What waits in the queue must not be counted.
            let index = queue.submit([]);
            (attachment, group, AdapterClock::new(device, queue), index)
        })?;
        wait(device, Some(index))?;
        Ok(Self {
            attachment,
            group,
            samples: samples.max(1),
            clock,
        })
    }

    /// Of one pixel, with everything that it waits for.
    fn first_use(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &wgpu::RenderPipeline,
    ) -> Result<Duration, RenderError> {
        let started = Instant::now();
        let index = checked(device, "a 3D view", || {
            let area = [0, 0, 1, 1];
            let group = &self.group;
            draw(device, queue, &self.attachment, pipeline, group, area, None)
        })?;
        wait(device, Some(index))?;
        Ok(started.elapsed())
    }

    /// Of so many pixels in all, with at most `part` in a submission. When something else uses
    /// the adapter, a thread can learn very late that one submission is finished, so only the
    /// last one is looked at.
    fn time(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &wgpu::RenderPipeline,
        pixels: u64,
        part: u64,
    ) -> Result<Took, RenderError> {
        let started = Instant::now();
        let mut left = pixels.max(1);
        let mut last = None;
        while left > 0 {
            let area = next_area([Self::SIZE; 2], [0, 0], left.min(part));
            let rest = left.saturating_sub(u64::from(area[2] * area[3]));
            let clock = self.clock.as_ref();
            let writes = clock.and_then(|c| c.writes(last.is_none(), rest == 0));
            last = Some(checked(device, "a 3D view", || {
                let group = &self.group;
                draw(
                    device,
                    queue,
                    &self.attachment,
                    pipeline,
                    group,
                    area,
                    writes,
                )
            })?);
            left = rest;
        }
        let Some(clock) = &self.clock else {
            wait(device, last)?;
            let whole = started.elapsed();
            return Ok(Took { whole, work: None });
        };
        let (index, answer) = checked(device, "a 3D view", || clock.fetch(device, queue))?;
        wait(device, Some(index))?;
        let whole = started.elapsed();
        Ok(Took {
            whole,
            work: clock.read(&answer),
        })
    }

    fn speed(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &wgpu::RenderPipeline,
        most: u64,
        kind: Kind,
    ) -> Result<Tried, RenderError> {
        let all = u64::from(Self::SIZE).pow(2);
        let pixels = |samples: u64| (samples / self.samples).clamp(1, all);
        let first = pixels(Self::FIRST.min(most));
        let part = pixels(most);
        let started = Instant::now();
        let (mut portions, mut longest) = (0, Duration::ZERO);
        let speed = best_speed(first, part * Self::PARTS, |pixels| {
            if portions > 0 {
                std::thread::sleep(Self::ROOM);
            }
            let took = self.time(device, queue, pipeline, pixels, part)?;
            portions += 1;
            longest = longest.max(took.work.unwrap_or(took.whole));
            Ok(took)
        })?;
        Ok(Tried {
            what: kind.name(),
            speed: speed * self.samples as f64,
            portions,
            longest,
            all: started.elapsed(),
            by_adapter: self.clock.is_some(),
        })
    }
}

/// A measurement of the speed of a shader.
#[derive(Clone, Copy, Debug)]
pub struct Tried {
    pub what: &'static str,
    /// Samples in a second.
    pub speed: f64,
    pub portions: u32,
    /// Of the portions. Without the clock of the adapter, with what it waited for.
    pub longest: Duration,
    /// From the begin to the end, with all waiting.
    pub all: Duration,
    /// Whether the adapter has a clock.
    pub by_adapter: bool,
}

/// Pixels in a second, from larger and larger portions, until two in a row say the same as the
/// best one before. Each speed is too low or right and never too high: without a clock of the
/// adapter the time also has what the work waited for, and with one the processor or the adapter
/// can be shared. So the best one counts.
///
/// By that, no portion takes longer than [`Trial::PORTION`], except the first one on an adapter
/// that is slower than any seen.
fn best_speed<E>(
    first: u64,
    all: u64,
    mut time: impl FnMut(u64) -> Result<Took, E>,
) -> Result<f64, E> {
    let mut now = first.clamp(1, all);
    let (mut best, mut same, mut sum) = (0.0f64, 0, Duration::ZERO);
    for _ in 0..Trial::PORTIONS {
        let took = time(now)?;
        sum += took.whole;
        // A clock that says more than that is none.
        let work = took.work.filter(|w| *w <= took.whole).unwrap_or(took.whole);
        let speed = now as f64 / work.as_secs_f64().max(1e-6);
        if speed > best * Trial::SAME {
            same = 0;
        } else if speed * Trial::SAME >= best && (work >= Trial::ENOUGH || now == all) {
            same += 1;
        }
        best = best.max(speed);
        // Without a clock it can all have been waiting.
        let enough = took.work.is_some() && work >= Trial::ENOUGH;
        if same == 2 || (enough && sum >= Trial::LONGEST) {
            break;
        }
        // Should that clock say much too little, the time of all of it still tells before a
        // submission takes the two seconds that Windows allows. By that clock a portion that was
        // long enough says as much as a longer one, and somebody waits for the first picture.
        let factor = if took.whole < Duration::from_millis(400) && !enough {
            4
        } else {
            1
        };
        let fitting = (best * Trial::PORTION.as_secs_f64()) as u64;
        now = (now * factor).min(fitting).clamp(1, all);
    }
    Ok(best)
}

/// The next `[x, y, width, height]` of a picture from the pixel at `[x, y]` on, row by row, with
/// at most `pixels`, but at least one.
fn next_area([width, height]: [u32; 2], [x, y]: [u32; 2], pixels: u64) -> [u32; 4] {
    let pixels = u32::try_from(pixels).unwrap_or(u32::MAX).max(1);
    if x == 0 && pixels >= width {
        [0, y, width, (pixels / width).min(height - y)]
    } else {
        [x, y, pixels.min(width - x), 1]
    }
}

/// How long the last finished pass took.
#[derive(Default)]
struct Clock {
    finished: Option<Instant>,
    /// With its samples.
    last: Option<(u64, Duration)>,
}

/// A picture on its way, from [`Raycaster::start`]. It keeps what it needs, also when the
/// volume or the target are dropped.
pub struct RaycastPasses {
    attachment: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    /// Of the blocks that are seen.
    _memory: Reservation,
    size: [u32; 2],
    next: [u32; 2],
    /// Of the heaviest one.
    pixel_samples: u64,
    effort: Effort,
    /// Samples of a pass.
    now: u64,
    /// The same for [`Self::submit_part`], and at most.
    part: u64,
    part_samples: u64,
    /// At most, and with the heaviest rays.
    limit: Arc<Mutex<Limit>>,
    /// Passes in a row that took much less time than the limit allows.
    early: u32,
    /// While more than the limit is allowed.
    retrial: Option<Arc<Retrial>>,
    clock: Arc<Mutex<Clock>>,
}

impl RaycastPasses {
    /// How many pixels were handed to the GPU, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        let [width, height] = self.size.map(|n| n as usize);
        let [x, y] = self.next.map(|n| n as usize);
        (y * width + x, width * height)
    }

    /// How many samples were handed to the GPU, and how many there are. Unlike pixels they tell how
    /// much work it is.
    pub fn samples(&self) -> (u64, u64) {
        let rest = |row| self.effort.rest(row, self.size, self.pixel_samples);
        let [x, y] = self.next;
        let all = rest(0);
        let done = all - rest(y) + self.pixel(y) * f64::from(x);
        (done as u64, all as u64)
    }

    /// Of the row of pixels that is next. `None` when it needs more than one submission of `most`
    /// samples, as in [`Self::submit_part`].
    pub fn next_row(&self, most: u64) -> Option<u64> {
        let [width, height] = self.size;
        let [x, y] = self.next;
        let pixels = self.effort.pixels(self.pixel_samples, most.min(self.part));
        let is_whole = x == 0 && y < height && pixels >= width;
        is_whole.then(|| (self.pixel(y) * f64::from(width)) as u64)
    }

    fn pixel(&self, row: u32) -> f64 {
        self.effort.of_row(row, self.size[1], self.pixel_samples)
    }

    /// As in [`Preparation::speed`], but from the best trial until now: there can be another one
    /// during a picture.
    pub fn speed(&self) -> Option<f64> {
        Some(lock(&self.limit).speed).filter(|s| *s > 0.0)
    }

    /// Hands the next area to the GPU and does not wait. `None` when all have been.
    ///
    /// Areas get smaller when the ones before took much longer than expected, for example
    /// because a graphics card became slower, and then larger again. When they take much less
    /// than the speed measured before allows, it is measured again. That is only noticed when
    /// the device is polled or something else is submitted.
    pub fn submit_next(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Option<wgpu::SubmissionIndex>, RenderError> {
        self.submit(device, queue, None)
    }

    /// The same with as many samples as are `wanted`, by what is known of the picture, but never
    /// more than `most`, whatever its rays meet. That takes the place of
    /// [`Raycaster::with_pass_limit`]. It is less when the ones before took too long, and at least
    /// a pixel. A submission also costs time of its own, so a few large ones are faster than many.
    pub fn submit_part(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wanted: u64,
        most: u64,
    ) -> Result<Option<wgpu::SubmissionIndex>, RenderError> {
        self.submit(device, queue, Some([wanted, most]))
    }

    fn submit(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        part: Option<[u64; 2]>,
    ) -> Result<Option<wgpu::SubmissionIndex>, RenderError> {
        if self.next[1] == self.size[1] {
            return Ok(None);
        }
        let last = lock(&self.clock).last.take();
        if let Some(last) = last {
            let Limit {
                speed,
                pass_samples: most,
                ..
            } = *lock(&self.limit);
            self.now = adapted(self.now, most, last);
            self.part = adapted(self.part, fitting(speed, self.part_samples), last);
            self.early = if is_early(most, last) {
                self.early + 1
            } else {
                0
            };
            // Not from their time how much more there may be: these rays may have missed the
            // volume, and the next ones not.
            if self.early >= EARLY
                && let Some(retrial) = &self.retrial
            {
                retrial.start(device, queue);
            }
        }
        // After what the one before has taught.
        let may = match part {
            Some([likely, most]) => Most {
                likely,
                surely: most.min(self.part),
            },
            None => Most {
                likely: u64::MAX,
                surely: self.now,
            },
        };
        let (area, samples) = self
            .effort
            .next_area(self.size, self.next, self.pixel_samples, may);
        let [x, y, width, height] = area;
        let clock = self.clock.clone();
        let started = Instant::now();
        let submitted = checked(device, "a 3D view", || {
            let index = draw(
                device,
                queue,
                &self.attachment,
                &self.pipeline,
                &self.group,
                area,
                None,
            );
            queue.on_submitted_work_done(move || {
                let mut clock = lock(&clock);
                let now = Instant::now();
                // It may have waited for the pass before.
                let from = clock.finished.map_or(started, |f| f.max(started));
                clock.last = Some((samples, now - from));
                clock.finished = Some(now);
            });
            index
        })?;
        self.next = if x + width == self.size[0] {
            [0, y + height]
        } else {
            [x + width, y]
        };
        Ok(Some(submitted))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// So many early passes in a row are no accident.
const EARLY: u32 = 4;

/// Whether a pass took much less time than one with the most samples should. A small one says
/// nothing.
fn is_early(most: u64, (samples, time): (u64, Duration)) -> bool {
    samples >= most / 2 && time < PASS_TIME / 4
}

/// The samples of the next pass after one of `samples` took `time`.
fn adapted(now: u64, most: u64, (samples, time): (u64, Duration)) -> u64 {
    if time > PASS_TIME * 3 / 2 {
        let fitting = samples as f64 * PASS_TIME.as_secs_f64() / time.as_secs_f64();
        now.min(fitting as u64).max(1)
    } else if time < PASS_TIME / 2 {
        // Never beyond what is safe for the heaviest rays: these may have missed the volume.
        now.saturating_mul(2).min(most)
    } else {
        now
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
        for kind in [Kind::Project, Kind::ProjectBits, Kind::Render, Kind::Pick] {
            let sizes = [1, 2, 4, 8, 16].into_iter();
            let alone = sizes.flat_map(|n| [(n, false, None), (n.min(15), true, None)]);
            let both = [1, 2, 8].into_iter().flat_map(|n| {
                [(1, false, n), (4, true, n), (16 - n, false, n)].map(|(b, m, n)| (b, m, Some(n)))
            });
            let solids = [(1, false), (4, true), (15, false), (14, true)].into_iter();
            let solids = solids.filter(|_| matches!(kind, Kind::Render | Kind::Pick));
            let others = alone.chain(both.filter(|_| kind == Kind::Render));
            let others = others.map(|(b, m, t)| (b, m, t, false));
            for (bricks, masked, top, solids) in
                others.chain(solids.map(|(b, m)| (b, m, None, true)))
            {
                let places = Places::with(bricks, masked, top, solids).unwrap();
                let source = places.source(kind);
                let calls = ["render_solids(position", "pick_solids(i32(position"];
                assert_eq!(calls.iter().any(|c| source.contains(c)), solids);
                let name = format!("{kind:?} {bricks} {masked} {top:?} {solids}");
                let module = naga::front::wgsl::parse_str(&source)
                    .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
                // Nothing optional.
                let info = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::empty(),
                )
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
                assert_eq!(selects_of_truths(&module, &info), 0, "{name}");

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

    /// `select` between vectors of truths becomes a `mix` that OpenGL has only since 4.5. The
    /// translation goes through all the same, and drivers refuse it: that of Parallels did.
    fn selects_of_truths(module: &naga::Module, info: &naga::valid::ModuleInfo) -> usize {
        let is_one = |f: &naga::Function, info: &naga::valid::FunctionInfo| {
            let selects = f.expressions.iter().filter(|(at, e)| {
                let inner = info[*at].ty.inner_with(&module.types);
                let of_truths = matches!(inner, naga::TypeInner::Vector { scalar, .. }
                    if scalar.kind == naga::ScalarKind::Bool);
                of_truths && matches!(e, naga::Expression::Select { .. })
            });
            selects.count()
        };
        let functions = module.functions.iter().map(|(at, f)| is_one(f, &info[at]));
        let entries = module.entry_points.iter().enumerate();
        let entries = entries.map(|(i, e)| is_one(&e.function, info.get_entry_point(i)));
        functions.chain(entries).sum()
    }

    /// The textures and buffers fit the smallest limits that this crate asks of an adapter.
    #[test]
    fn bindings_fit_every_adapter() {
        for bricks in 1..=16 {
            for masked in [false, true] {
                match Places::of(bricks, masked, None) {
                    Ok(p) => {
                        assert!(p.bricks as usize >= bricks && p.bricks + u32::from(masked) <= 16);
                    }
                    Err(_) => assert!(masked && bricks == 16),
                }
                match Places::with_solids(bricks, masked) {
                    Ok(p) => {
                        assert!(p.bricks as usize >= bricks);
                        assert!(p.bricks + u32::from(masked) < 16);
                    }
                    Err(_) => assert!(bricks + usize::from(masked) > 15),
                }
                for top in 1..=16usize {
                    let all = bricks + usize::from(masked) + top.next_power_of_two();
                    match Places::of(bricks, masked, Some(top)) {
                        Ok(p) => {
                            assert!(p.bricks as usize >= bricks && p.top as usize >= top);
                            assert!(p.bricks + u32::from(masked) + p.top <= 16);
                        }
                        Err(_) => assert!(all > 16, "{bricks} {masked} {top}"),
                    }
                }
            }
        }
        assert_eq!(TABLE * size_of::<[f32; 4]>(), 16 << 10);
        assert_eq!(size_of::<Params>() % 16, 0);
        assert_eq!(size_of::<TopParams>(), 96);
        assert_eq!(size_of::<SolidParams>(), 240);
    }

    #[test]
    fn areas_cover_every_pixel_once_whatever_their_sizes() {
        for size in [[7, 5], [100, 3], [1, 9], [64, 64]] {
            let mut seen = vec![0; (size[0] * size[1]) as usize];
            let (mut next, mut pixels) = ([0, 0], 1u64);
            while next[1] < size[1] {
                let [x, y, w, h] = next_area(size, next, pixels);
                assert!(u64::from(w * h) <= pixels.max(1) && w * h > 0);
                for (row, col) in (y..y + h).flat_map(|r| (x..x + w).map(move |c| (r, c))) {
                    seen[(row * size[0] + col) as usize] += 1;
                }
                next = if x + w == size[0] {
                    [0, y + h]
                } else {
                    [x + w, y]
                };
                pixels = pixels * 7 % 151;
            }
            assert!(seen.iter().all(|&n| n == 1), "{size:?}");
        }
    }

    /// Adapters that do so many pixels in a second, beside a window: work waits for none, a part,
    /// or up to two of its frames, as it happens.
    #[test]
    fn the_trial_measures_work_and_not_waiting() {
        let ms = Duration::from_millis;
        for (clock, frame, speed, least) in [
            (true, ms(0), 2e4, 0.99),
            (true, ms(0), 1e7, 0.99),
            // The software adapter of Windows: small windows, and one that fills the screen. The
            // trial once said 1/190 of the truth there.
            (true, ms(60), 2e4, 0.99),
            (true, ms(250), 6e4, 0.99),
            // Much slower than anything seen.
            (true, ms(250), 1e3, 0.99),
            // Without a clock, on graphics cards.
            (false, ms(0), 6e4, 0.99),
            (false, ms(0), 1e7, 0.99),
            (false, ms(5), 1e7, 0.5),
            (false, ms(20), 1e7, 0.5),
            // There can be another trial during the picture for the rest.
            (false, ms(250), 6e4, 0.01),
        ] {
            let mut chance = 1u32;
            let mut chance = |n: u32| {
                chance = chance.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (chance >> 16) % n
            };
            let mut all: Vec<(f64, Duration)> = (0..2000)
                .map(|_| {
                    let (mut sum, mut before) = (Duration::ZERO, Duration::ZERO);
                    let found = best_speed(100, 32 << 14, |pixels| {
                        assert!((1..=32 << 14).contains(&pixels));
                        let work = Duration::from_secs_f64(pixels as f64 / speed);
                        // What a frame waits for. Only the first one is not known before.
                        let longest = Trial::PORTION + ms(1);
                        assert!(before.is_zero() || work <= longest, "{work:?}");
                        before = work;
                        let frames = [0, 0, 10, chance(100), 100 + chance(100), chance(200)];
                        let whole = frame * frames[chance(6) as usize] / 100 + work;
                        sum += work;
                        let work = clock.then_some(work);
                        Ok::<_, ()>(Took { whole, work })
                    });
                    (found.unwrap() / speed, sum)
                })
                .collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            let what = format!("{clock} {frame:?} {speed}: {:?} {:?}", all[20], all[1000]);
            // Never too fast, because passes that are too long lose the device.
            assert!(all[1999].0 <= 1.0001, "{what}");
            assert!(all[20].0 > least, "{what}");
            // In all, the work of some frames.
            all.sort_by_key(|a| a.1);
            assert!(all[1999].1 <= ms(600), "{what} {:?}", all[1999]);
        }
    }

    #[test]
    fn a_trial_ends_whatever_the_clock_says() {
        let ms = Duration::from_millis;
        let took = |whole, work| move |_| Ok::<_, ()>(Took { whole, work });
        assert!(best_speed(1, 1, took(ms(500), None)).is_ok());
        assert!(best_speed(9, 99, |_| Err::<Took, _>(())).is_err());
        // More than all of it: not believed.
        let speed = best_speed(10, 10, took(ms(10), Some(ms(9000)))).unwrap();
        assert!((speed - 1000.0).abs() < 1.0, "{speed}");
        // Always nearly nothing, on a slow adapter: no portion takes two seconds.
        let _ = best_speed(100, 1 << 20, |pixels| {
            let whole = Duration::from_secs_f64(pixels as f64 / 3e4);
            assert!(whole < ms(1900), "{whole:?}");
            let work = Some(Duration::from_nanos(100));
            Ok::<_, ()>(Took { whole, work })
        });
    }

    #[test]
    fn passes_follow_the_time_within_the_limit() {
        let ms = Duration::from_millis;
        // Four times too slow: a quarter at once.
        assert_eq!(adapted(8000, 8000, (8000, ms(1000))), 2000);
        // A short last pass that was slow says the same about the speed.
        assert_eq!(adapted(8000, 8000, (800, ms(1000))), 200);
        // On time, and slowly up again, not beyond the limit.
        assert_eq!(adapted(2000, 8000, (2000, ms(250))), 2000);
        assert_eq!(adapted(2000, 8000, (2000, ms(10))), 4000);
        assert_eq!(adapted(6000, 8000, (6000, ms(1))), 8000);
        assert_eq!(adapted(1, 8000, (1, ms(9000))), 1);
    }

    #[test]
    fn an_adapter_that_became_fifty_times_slower_is_not_reset() {
        // From one without a graphics card to the fastest ones.
        for speed in [1e5, 26e6, 1e8, 1.2e9, 1e11] {
            for most in [8 << 20, PASS_SAMPLES] {
                let seconds = |samples: u64| samples as f64 / (speed / 50.0);
                let first = careful(speed, most);
                assert!(seconds(first) < 1.6, "{speed}: {}", seconds(first));
                // What comes after the first one that was seen to be slow.
                let took = Duration::from_secs_f64(seconds(first));
                let next = adapted(first, fitting(speed, most), (first, took));
                assert!(seconds(next) < 0.4, "{speed}: {}", seconds(next));
                // One that is as fast as it was gets more, but never more than it may have.
                let took = Duration::from_secs_f64(first as f64 / speed);
                let next = adapted(first, fitting(speed, most), (first, took));
                assert_eq!(next, (2 * first).min(fitting(speed, most)), "{speed}");
            }
        }
    }

    #[test]
    fn a_spoiled_trial_does_not_decide_for_good() {
        let ms = Duration::from_millis;
        let (most, begin) = (1 << 20, Instant::now());
        let mut limit = Limit::new(0.13e6, most);
        assert_eq!(limit.pass_samples, 32_500);
        // Real passes that are done at once. One slow or small one is no reason.
        assert!(is_early(limit.pass_samples, (32_500, ms(2))));
        assert!(!is_early(limit.pass_samples, (32_500, ms(70))));
        assert!(!is_early(limit.pass_samples, (900, ms(1))));
        // One trial at a time.
        assert!(limit.take(begin) || limit.take(begin + ms(1)));
        assert!(!limit.take(begin + ms(60_000)));
        limit.learn(Some(2e6), most, begin);
        assert_eq!(limit.pass_samples, 500_000);
        // Slower is not believed, and the next ones come after longer and longer times.
        let mut now = begin;
        for seconds in [2, 4, 8] {
            now += ms(1000 * seconds / 2);
            assert!(limit.take(now) && !limit.take(now), "{seconds}");
            limit.learn(Some(1e5), most, now);
            assert_eq!(limit.pass_samples, 500_000);
            assert!(!limit.take(now + ms(1000 * seconds - 1)));
        }
        // Never beyond what is allowed, and an error changes nothing.
        now += ms(8000);
        assert!(limit.take(now));
        limit.learn(Some(1e9), most, now);
        assert_eq!(limit.pass_samples, most);
        limit.learn(None, most, now);
        assert_eq!((limit.pass_samples, limit.speed), (most, 1e9));
    }
}
