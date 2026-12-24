use crate::device::{checked, create_texture};
use crate::upload::array_view;
use crate::volume::MAX_BRICKS;
use crate::{GpuImage, GpuVolume, RenderError, ScalarFormat, support};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use viewer_types::slab::{Projection, Samples, SlabLine, straight_axis};
use viewer_types::{PlaneGeometry, Vec3, Volume, cross, dot};

pub use viewer_types::slab::MAX_SLAB_SAMPLES;

/// Slab samples of all pixels in one pass, unless changed by [`Reslicer::with_pass_limit`].
/// Windows resets a graphics card that is busy with one piece of work for two seconds. For
/// this many, an integrated graphics chip of 2024 takes about 15 ms.
pub const PASS_SAMPLES: u64 = 64 << 20;

/// The same for software adapters. The one of a four-core Windows machine takes about 0.4 s. For
/// volumes in more than two bricks it is a quarter of this.
pub const SOFTWARE_PASS_SAMPLES: u64 = 8 << 20;

/// Where the adapter can only render to R16Float, the largest rounding error that is accepted,
/// as a part of the range of values in the volume. A quarter of a grey level with a window
/// over the whole range. For CT values from -1024 to 3071 the error is at most 2 HU, and at
/// most 0.5 HU between -1024 and 1024.
pub const HALF_TOLERANCE: f64 = 1e-3;

/// Whether a volume with these values may be resliced to R16Float.
pub(crate) fn fits_half([min, max]: [f32; 2], outside: f32) -> bool {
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

impl From<SlabMode> for Projection {
    fn from(mode: SlabMode) -> Self {
        match mode {
            SlabMode::Mean => Self::Mean,
            SlabMode::Max => Self::Max,
            SlabMode::Min => Self::Min,
        }
    }
}

/// Centred on the reslice plane, with the outermost samples `thickness` mm apart. A mean is the
/// integral over straight lines between the samples; see [`SlabLine`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slab {
    pub mode: SlabMode,
    pub thickness: f64,
    /// By [`Samples::of`], unless a test needs others.
    pub samples: Samples,
}

impl Slab {
    pub const THIN: Self = Self {
        mode: SlabMode::Mean,
        thickness: 0.0,
        samples: Samples::ONE,
    };
}

/// What to compute, for [`Reslicer::encode_job`] and [`Reslicer::submit_job`].
#[derive(Clone, Copy, Debug)]
pub struct ResliceJob<'a> {
    pub volume: &'a GpuVolume,
    pub plane: ReslicePlane,
    pub slab: Slab,
    /// The value of pixels whose whole slab lies outside the volume.
    pub outside: f32,
    /// 1 computes the slab as described. A larger number is a cheaper draft for a moving view
    /// on a slow adapter: only every n-th sample is used, at the positions of the full slab.
    /// Time falls almost n-fold. [`Slab::draft_gap`] tells how wrong it can be; the full
    /// result has to follow when the movement stops.
    pub every: u32,
}

impl<'a> ResliceJob<'a> {
    /// The full result, with 0 outside the volume.
    pub fn new(volume: &'a GpuVolume, plane: ReslicePlane, slab: Slab) -> Self {
        Self {
            volume,
            plane,
            slab,
            outside: 0.0,
            every: 1,
        }
    }
}

/// Which of `count` samples a draft uses. The shader repeats this.
pub(crate) fn chosen(count: u32, every: u32) -> impl ExactSizeIterator<Item = u32> {
    let last = count.max(1) - 1;
    // Centred, so that a mean does not lean to one side.
    let first = last % every / 2;
    (0..(last - first) / every + 1).map(move |j| first + j * every)
}

impl Slab {
    pub(crate) fn check(&self, every: u32) -> Result<(), RenderError> {
        let count = self.samples.count();
        if count == 0 || matches!(self.samples, Samples::Even(n) if n > MAX_SLAB_SAMPLES) {
            return Err(RenderError::InvalidSlab("sample count out of range"));
        }
        if every == 0 {
            return Err(RenderError::InvalidSlab("every must be at least 1"));
        }
        Ok(())
    }

    /// How far, in mm, a sample that a draft with this [`ResliceJob::every`] leaves out can be
    /// from one that it uses.
    ///
    /// Where the whole slab is inside the volume, a draft differs from the full result by at
    /// most this distance times the steepest change of the volume along the slab, in values
    /// per mm. A maximum is never too high and a minimum never too low, but either can miss a
    /// structure that is thinner than twice this distance.
    pub fn draft_gap(&self, every: u32) -> f64 {
        let (samples, gaps) = match self.samples {
            Samples::Even(n) => (n, n.saturating_sub(1)),
            // A pixel can have one slice less, and the gaps at the faces can be short.
            Samples::Slices(n) => (n, n.saturating_sub(3).max(1)),
        };
        if samples < 2 {
            return 0.0;
        }
        let gap = self.thickness / f64::from(gaps);
        f64::from((every / 2).min(samples / 2)) * gap
    }
}

/// From column and row to the line through the slab, in voxel coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VoxelMap {
    /// On the first face for even samples, else in the middle of the slab.
    origin: Vec3,
    dcol: Vec3,
    drow: Vec3,
    /// For one unit of a [`SlabLine`].
    dslab: Vec3,
    /// With samples on the slices: their axis, and half the thickness in slices.
    slices: Option<(usize, f64)>,
    even: u32,
    dims: [u32; 3],
}

impl VoxelMap {
    /// Weights and places of the samples that a pixel uses, also those out of the volume.
    pub(crate) fn line(&self, col: f64, row: f64, every: u32) -> Vec<(f64, Vec3)> {
        let mut start: Vec3 =
            std::array::from_fn(|i| self.origin[i] + col * self.dcol[i] + row * self.drow[i]);
        let line = match self.slices {
            None => Some(SlabLine::even(self.even)),
            Some((axis, half)) => {
                let middle = start[axis];
                start = std::array::from_fn(|i| start[i] - middle * self.dslab[i]);
                SlabLine::slices(middle, half, self.dims[axis])
            }
        };
        let Some(line) = line else {
            return Vec::new();
        };
        let samples = chosen(line.count(), every).map(|k| {
            let u = line.place(k);
            let at = std::array::from_fn(|i| start[i] + u * self.dslab[i]);
            (line.weight(k), at)
        });
        samples.collect()
    }
}

pub(crate) fn voxel_mapping(
    volume: &Volume,
    plane: &ReslicePlane,
    slab: &Slab,
) -> Result<VoxelMap, RenderError> {
    mapping(
        volume.dims,
        &volume.first_slice,
        volume.slice_step,
        plane,
        slab,
    )
}

fn mapping(
    dims: [u32; 3],
    first: &PlaneGeometry,
    step: Vec3,
    plane: &ReslicePlane,
    slab: &Slab,
) -> Result<VoxelMap, RenderError> {
    slab.check(1)?;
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
    let n = g.normal();
    let normal = to_voxel(n);
    // One unit of the line through the slab in mm, and how far back from the plane it begins.
    let (gap, back, slices) = match slab.samples {
        Samples::Even(count) => {
            let gap = slab.thickness / f64::from((count - 1).max(1));
            (gap, gap * f64::from(count - 1) / 2.0, None)
        }
        Samples::Slices(_) => {
            let axis = straight_axis(normal).ok_or(RenderError::InvalidSlab(
                "samples on slices need a normal along an axis of the volume",
            ))?;
            let half = slab.thickness * normal[axis].abs() / 2.0;
            (1.0 / normal[axis], 0.0, Some((axis, half)))
        }
    };
    let map = VoxelMap {
        origin: to_voxel(std::array::from_fn(|i| {
            g.origin[i] - n[i] * back - first.origin[i]
        })),
        dcol: to_voxel(g.row_dir.map(|v| v * g.col_spacing)),
        drow: to_voxel(g.col_dir.map(|v| v * g.row_spacing)),
        dslab: normal.map(|v| v * gap),
        slices,
        even: slab.samples.count(),
        dims,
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
    count: i32,
    grid: [i32; 3],
    /// -1 for even samples.
    axis: i32,
    step: [i32; 3],
    every: i32,
    outside: f32,
    mode: u32,
    half: f32,
    pad: u32,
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
    /// For every volume and the [`Reslicer::new`] of the same device. [`Reslicer::target`]
    /// takes less memory for some volumes.
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> Result<Self, RenderError> {
        let formats = support::formats(device)?;
        Self::with_format(device, size, formats[formats.len() - 1])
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
        let (texture, memory) = create_texture(
            device,
            "a reslice",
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
        let (view, attachment, params) = checked(device, "a reslice", || {
            (
                array_view(&texture),
                texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    array_layer_count: Some(1),
                    ..Default::default()
                }),
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("reslice params"),
                    size: size_of::<Params>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
            )
        })?;
        Ok(Self {
            format,
            image: GpuImage {
                view,
                size,
                tile: size,
                tiles_x: 1,
                color: false,
                bits: format == ScalarFormat::R32Uint,
                inverted: false,
                voi_lut: None,
                _memory: memory,
            },
            attachment,
            params,
            texture,
        })
    }

    /// The result, ready to be a display layer.
    pub fn image(&self) -> &GpuImage {
        &self.image
    }

    pub fn format(&self) -> ScalarFormat {
        self.format
    }

    /// R32Float, or R16Float or R32Uint on adapters that cannot render to it. See
    /// [`crate::headless::read_values`]. Only the first layer has a meaning.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

pub(crate) type Pipeline = (wgpu::BindGroupLayout, wgpu::RenderPipeline);

pub(crate) fn brick_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    crate::display::texture_entry(binding, wgpu::TextureViewDimension::D3)
}

/// How many bricks the shader for a volume of `count` can read. Every place costs time, so there
/// is a shader for each of these numbers.
pub(crate) fn brick_places(count: usize) -> u32 {
    (count as u32).next_power_of_two()
}

/// The number of different [`brick_places`].
pub(crate) const PLACES: usize = MAX_BRICKS.ilog2() as usize + 1;

/// The textures of up to `bricks` bricks from binding `first` on, and `interpolate`, for a
/// shader with `trilinear` and with `grid` and `step` in its `params`.
pub(crate) fn brick_source(bricks: u32, first: u32) -> String {
    let mut source = brick_textures(bricks, first);
    if bricks == 1 {
        source += "fn interpolate(a: vec3i, b: vec3i, f: vec3f) -> f32 {
            return trilinear(brick0, a, b, f);
        }";
    } else {
        // Every brick has the voxels at `a` and at `b`; see volume.rs. `a` is not negative, and
        // Direct3D divides unsigned numbers faster.
        source += "fn interpolate(a: vec3i, b: vec3i, f: vec3f) -> f32 {
            let brick = min(vec3i(vec3u(a) / vec3u(params.step)), params.grid - 1);
            let start = brick * params.step;
            let n = brick.x + params.grid.x * (brick.y + params.grid.y * brick.z);
            var x: f32;
            ";
        choose_brick(&mut source, 0, bricks);
        source += "return x; }";
    }
    source
}

pub(crate) fn brick_textures(bricks: u32, first: u32) -> String {
    (0..bricks)
        .map(|i| {
            let binding = first + i;
            format!("@group(0) @binding({binding}) var brick{i}: texture_3d<f32>;\n")
        })
        .collect()
}

/// Halves the bricks from `from` to before `to` until one is left. Not a `switch`: the software
/// adapter of Windows takes the time of all its cases, whichever is chosen.
fn choose_brick(source: &mut String, from: u32, to: u32) {
    if to - from == 1 {
        *source += &format!("x = trilinear(brick{from}, a - start, b - start, f);");
        return;
    }
    let middle = from + (to - from).div_ceil(2);
    *source += &format!("if n < {middle} {{ ");
    choose_brick(source, from, middle);
    *source += " } else { ";
    choose_brick(source, middle, to);
    *source += " }\n";
}

/// The entry point of a shader whose pixels have the numbers of `call`, or their `bits`.
pub(crate) fn fragment(call: &str, bits: bool) -> String {
    let (kind, call) = match bits {
        true => ("vec4u", format!("bitcast<vec4u>({call})")),
        false => ("vec4f", call.into()),
    };
    format!(
        "
        @fragment
        fn fs_main(@builtin(position) position: vec4f) -> @location(0) {kind} {{
            return {call};
        }}"
    )
}

/// For volumes of `bricks` textures at most, with the [`brick_source`] for them.
pub(crate) fn pipeline(
    device: &wgpu::Device,
    format: ScalarFormat,
    bricks: u32,
    brick_source: &str,
) -> Result<Pipeline, RenderError> {
    let source = String::from(include_str!("reslice.wgsl"))
        + brick_source
        + &fragment(
            "reslice(position.xy - 0.5)",
            format == ScalarFormat::R32Uint,
        );
    let mut entries = vec![crate::display::uniform_entry(0)];
    entries.extend((1..=bricks).map(brick_entry));
    crate::display::fullscreen_pipeline(
        device,
        "reslice",
        &source,
        &entries,
        format.texture_format(),
    )
}

/// `[x, y, width, height]` of the areas that together make up `size`, each with at most
/// `limit` samples, or one pixel.
fn areas(size: [u32; 2], samples: u32, limit: u64) -> impl Iterator<Item = [u32; 4]> {
    let pixels = (limit / u64::from(samples)).max(1);
    let clip = |n: u64, max: u32| n.clamp(1, u64::from(max)) as u32;
    let width = clip(pixels, size[0]);
    let height = clip(pixels / u64::from(width), size[1]);
    (0..size[1]).step_by(height as usize).flat_map(move |y| {
        (0..size[0])
            .step_by(width as usize)
            .map(move |x| [x, y, width.min(size[0] - x), height.min(size[1] - y)])
    })
}

pub struct Reslicer {
    pub(crate) formats: support::Formats,
    /// For each of the formats, by the logarithm of [`brick_places`]. All but the first are made
    /// when a volume needs them.
    pub(crate) pipelines: [[OnceLock<Pipeline>; PLACES]; 2],
    /// Unless the caller chose it, less for volumes in many bricks.
    pass_samples: Option<u64>,
    software: bool,
}

impl Reslicer {
    /// [`RenderError::Unsupported`] when the adapter can render to none of the formats.
    pub fn new(device: &wgpu::Device) -> Result<Self, RenderError> {
        Self::with_formats(device, support::formats(device)?)
    }

    /// With R16Float, [`Self::encode`] refuses volumes that would lose more than
    /// [`HALF_TOLERANCE`].
    pub fn with_format(device: &wgpu::Device, format: ScalarFormat) -> Result<Self, RenderError> {
        Self::with_formats(device, format.alone())
    }

    fn with_formats(device: &wgpu::Device, formats: support::Formats) -> Result<Self, RenderError> {
        let made = Self {
            formats,
            pipelines: Default::default(),
            pass_samples: None,
            software: device.adapter_info().device_type == wgpu::DeviceType::Cpu,
        };
        for &format in formats {
            made.pipeline(device, format, 1)?;
        }
        Ok(made)
    }

    /// Of the target that keeps the values of a volume.
    pub fn format_for(
        &self,
        volume: &GpuVolume,
        outside: f32,
    ) -> Result<ScalarFormat, RenderError> {
        support::format_for(self.formats, volume.range, outside).ok_or(RenderError::Unsupported {
            what: "reslicing this volume, whose values need R32Float",
        })
    }

    pub fn target(
        &self,
        device: &wgpu::Device,
        volume: &GpuVolume,
        outside: f32,
        size: [u32; 2],
    ) -> Result<ResliceTarget, RenderError> {
        ResliceTarget::with_format(device, size, self.format_for(volume, outside)?)
    }

    /// The `outside` that is black or white in every window. `range` is that of the volume.
    pub fn beyond(&self, range: [f32; 2], high: bool) -> f32 {
        support::beyond(self.formats, range, high)
    }

    /// Changes how much one pass may do; see [`PASS_SAMPLES`]. The result is the same.
    pub fn with_pass_limit(self, samples: u64) -> Self {
        Self {
            pass_samples: Some(samples),
            ..self
        }
    }

    /// Records passes that fill `target`. Its size must equal `plane.size`. Pixels whose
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
        let job = ResliceJob {
            outside,
            ..ResliceJob::new(volume, *plane, *slab)
        };
        self.encode_job(device, queue, encoder, &job, target)
    }

    /// Like [`Self::encode`]. A long slab takes several passes, limited by
    /// [`Self::with_pass_limit`], in the one submission of the caller.
    pub fn encode_job(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        job: &ResliceJob,
        target: &ResliceTarget,
    ) -> Result<(), RenderError> {
        let prepared = self.prepare(device, queue, job, target)?;
        let limit = self.pass_limit(job.volume);
        checked(device, "a reslice", || {
            for area in areas(target.image.size, prepared.samples, limit) {
                prepared.pass(encoder, target, area);
            }
        })
    }

    /// The same result with a submission for each pass. That is the safest way for long slabs
    /// on slow adapters, and lets other work of the system in between.
    pub fn submit_job(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        job: &ResliceJob,
        target: &ResliceTarget,
    ) -> Result<(), RenderError> {
        let prepared = self.prepare(device, queue, job, target)?;
        let limit = self.pass_limit(job.volume);
        checked(device, "a reslice", || {
            for area in areas(target.image.size, prepared.samples, limit) {
                let mut encoder = device.create_command_encoder(&Default::default());
                prepared.pass(&mut encoder, target, area);
                queue.submit([encoder.finish()]);
            }
        })
    }

    /// Makes the shader for a volume, so that its first reslice does not wait for it. Returns the
    /// time that took. For another thread, after the upload; one texture needs nothing.
    pub fn prepare_for(
        &self,
        device: &wgpu::Device,
        volume: &GpuVolume,
    ) -> Result<Duration, RenderError> {
        let started = Instant::now();
        for &format in self.formats {
            self.pipeline(device, format, volume.brick_count())?;
        }
        Ok(started.elapsed())
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        format: ScalarFormat,
        bricks: usize,
    ) -> Result<&Pipeline, RenderError> {
        let place = self.formats.iter().position(|f| *f == format);
        let place = place.ok_or(RenderError::Unsupported {
            what: "a reslice target of another format than the pipeline",
        })?;
        let places = brick_places(bricks);
        let slot = &self.pipelines[place][places.ilog2() as usize];
        if let Some(made) = slot.get() {
            return Ok(made);
        }
        let made = pipeline(device, format, places, &brick_source(places, 1))?;
        Ok(slot.get_or_init(|| made))
    }

    fn pass_limit(&self, volume: &GpuVolume) -> u64 {
        self.pass_samples.unwrap_or(match self.software {
            false => PASS_SAMPLES,
            // Choosing between many bricks takes time there.
            true if volume.brick_count() > 2 => SOFTWARE_PASS_SAMPLES / 4,
            true => SOFTWARE_PASS_SAMPLES,
        })
    }

    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        job: &ResliceJob,
        target: &ResliceTarget,
    ) -> Result<Prepared<'_>, RenderError> {
        let &ResliceJob {
            volume,
            ref plane,
            ref slab,
            outside,
            every,
        } = job;
        if plane.size != target.image.size {
            return Err(RenderError::BufferSize {
                expected: u64::from(plane.size[0]) * u64::from(plane.size[1]),
                actual: u64::from(target.image.size[0]) * u64::from(target.image.size[1]),
            });
        }
        let bricks = volume.brick_count();
        let (layout, pipeline) = self.pipeline(device, target.format, bricks)?;
        if target.format == ScalarFormat::R16Float && !fits_half(volume.range, outside) {
            return Err(RenderError::Unsupported {
                what: "reslicing this volume, whose values need R32Float",
            });
        }
        let map = mapping(
            volume.dims(),
            &volume.shape.first_slice,
            volume.shape.slice_step,
            plane,
            slab,
        )?;
        slab.check(every)?;
        let (axis, half) = map
            .slices
            .map_or((-1, 0.0), |(axis, half)| (axis as i32, half));
        let pack = |v: Vec3| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
        let params = Params {
            origin: pack(map.origin),
            dcol: pack(map.dcol),
            drow: pack(map.drow),
            dslab: pack(map.dslab),
            dims: volume.dims().map(|n| n as i32),
            count: slab.samples.count() as i32,
            grid: volume.bricks.grid.map(|n| n as i32),
            axis,
            step: volume.bricks.step.map(|n| n as i32),
            // With a single sample it has no meaning, but must fit.
            every: every.min(slab.samples.count()) as i32,
            outside,
            mode: match slab.mode {
                SlabMode::Mean => 0,
                SlabMode::Max => 1,
                SlabMode::Min => 2,
            },
            half: half as f32,
            pad: 0,
        };
        let places = brick_places(bricks) as usize;
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: target.params.as_entire_binding(),
        }];
        // Unused places need some texture. The shader never picks them.
        let views = volume.views.iter().cycle().take(places);
        entries.extend(
            (1..)
                .zip(views)
                .map(|(binding, view)| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                }),
        );
        let group = checked(device, "a reslice", || {
            queue.write_buffer(&target.params, 0, bytemuck::bytes_of(&params));
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("reslice"),
                layout,
                entries: &entries,
            })
        })?;
        Ok(Prepared {
            samples: chosen(slab.samples.count(), every).len() as u32,
            group,
            pipeline,
        })
    }
}

/// Everything that the passes of one reslice have in common.
struct Prepared<'a> {
    samples: u32,
    group: wgpu::BindGroup,
    pipeline: &'a wgpu::RenderPipeline,
}

impl Prepared<'_> {
    fn pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &ResliceTarget,
        [x, y, width, height]: [u32; 4],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("reslice"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.attachment,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if [x, y] == [0, 0] {
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_scissor_rect(x, y, width, height);
        pass.draw(0..3, 0..1);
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

    #[test]
    fn areas_cover_every_pixel_once() {
        for (size, samples, limit) in [
            ([512, 512], 64, SOFTWARE_PASS_SAMPLES),
            ([7, 5], 3, 10),
            ([7, 5], 1024, 1),
            ([100, 3], 4, 90),
        ] {
            let mut seen = vec![0; (size[0] * size[1]) as usize];
            for [x, y, w, h] in areas(size, samples, limit) {
                assert!(w * h == 1 || u64::from(w * h * samples) <= limit);
                for row in y..y + h {
                    for col in x..x + w {
                        seen[(row * size[0] + col) as usize] += 1;
                    }
                }
            }
            assert!(seen.iter().all(|&n| n == 1), "{size:?} {samples} {limit}");
        }
        assert_eq!(areas([512, 512], 64, PASS_SAMPLES).count(), 1);
        assert_eq!(areas([512, 512], 64, SOFTWARE_PASS_SAMPLES).count(), 2);
    }

    /// The promise of `draft_gap`, by trying every sample.
    #[test]
    fn drafts_are_centred_and_leave_no_wide_gap() {
        for samples in 1..70 {
            let slab = Slab {
                mode: SlabMode::Mean,
                thickness: f64::from(samples - 1),
                samples: Samples::Even(samples),
            };
            for every in 1..90 {
                let used: Vec<u32> = chosen(samples, every).collect();
                let last = used[used.len() - 1];
                assert!(last < samples && (samples - 1 - last).abs_diff(used[0]) <= 1);
                let far = (0..samples).map(|k| used.iter().map(|u| u.abs_diff(k)).min());
                let far = far.max().unwrap().unwrap();
                assert!(f64::from(far) <= slab.draft_gap(every), "{samples} {every}");
            }
            assert_eq!(chosen(samples, 1).len(), samples as usize);
        }
    }
}
