use crate::blocks::Blocks;
use crate::device::{checked, texture_bytes, wait};
use crate::memory::Reservation;
use crate::upload::{CHUNK_BYTES, element_count, extent, scalar_bytes};
use crate::{RenderError, ScalarFormat, reslice};
use std::ops::ControlFlow;
use std::sync::Arc;
use viewer_types::{PlaneGeometry, Vec3, Volume};

/// Parts of a volume that one shader can read. Every adapter allows 16 textures.
pub(crate) const MAX_BRICKS: u32 = 16;

/// The largest single resource that Direct3D 12 promises on any graphics card.
const MAX_TEXTURE_BYTES: u64 = 2 << 30;

/// Size and place of a volume, without its voxels. The fields are those of [`Volume`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeShape {
    pub dims: [u32; 3],
    pub first_slice: PlaneGeometry,
    pub slice_step: Vec3,
}

impl From<&Volume> for VolumeShape {
    fn from(volume: &Volume) -> Self {
        Self {
            dims: volume.dims,
            first_slice: volume.first_slice,
            slice_step: volume.slice_step,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VolumeOptions {
    /// R16Float takes half the memory. It is refused with [`RenderError::Unsupported`] when it
    /// would lose more than [`crate::HALF_TOLERANCE`].
    pub format: ScalarFormat,
    /// Voxels per axis of one texture, below the adapter's own limit. At least 2.
    pub max_axis: Option<u32>,
    /// Bytes of one texture; 2 GiB if not given.
    pub max_texture_bytes: Option<u64>,
}

/// How far [`GpuVolume::from_slices`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadProgress {
    pub slices: u32,
    pub total: u32,
}

/// How a volume is cut. Brick `b` starts at voxel `b * step` on each axis and includes the
/// first voxel of its neighbour, so that the eight voxels around any sample are in one brick
/// and interpolation gives the same bits as in one texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bricks {
    pub(crate) step: [u32; 3],
    pub(crate) grid: [u32; 3],
}

impl Bricks {
    /// The fewest bricks for these limits, or `None` if that is more than [`MAX_BRICKS`].
    fn of(dims: [u32; 3], max_axis: u32, texel: u32, max_bytes: u64) -> Option<Self> {
        // Between the first and the last voxel.
        let gaps = dims.map(|n| (n - 1).max(1));
        let least = [0, 1, 2].map(|i| {
            if dims[i] <= max_axis {
                1
            } else {
                gaps[i].div_ceil(max_axis - 1)
            }
        });
        // With x and y whole first, as slices are uploaded in that shape.
        let grids = (least[0]..=MAX_BRICKS).flat_map(|x| {
            (least[1]..=MAX_BRICKS / x)
                .flat_map(move |y| (least[2]..=MAX_BRICKS / (x * y)).map(move |z| [x, y, z]))
        });
        grids
            .map(|parts| {
                let step: [u32; 3] = std::array::from_fn(|i| gaps[i].div_ceil(parts[i]));
                let grid = std::array::from_fn(|i| gaps[i].div_ceil(step[i]));
                Self { step, grid }
            })
            .filter(|bricks| {
                let size = bricks.extent(dims, [0; 3]).map(u64::from);
                let bytes = u64::from(texel) * size[0] * size[1];
                bytes.saturating_mul(size[2]) <= max_bytes
            })
            .min_by_key(|bricks| bricks.grid.iter().product::<u32>())
    }

    fn start(&self, at: [u32; 3]) -> [u32; 3] {
        std::array::from_fn(|i| at[i] * self.step[i])
    }

    fn extent(&self, dims: [u32; 3], at: [u32; 3]) -> [u32; 3] {
        let start = self.start(at);
        std::array::from_fn(|i| (self.step[i] + 1).min(dims[i] - start[i]))
    }

    /// In the order of the shader: x first.
    fn all(self) -> impl Iterator<Item = [u32; 3]> {
        let [nx, ny, nz] = self.grid;
        (0..nz).flat_map(move |z| (0..ny).flat_map(move |y| (0..nx).map(move |x| [x, y, z])))
    }
}

/// A scalar volume on the GPU, with the geometry needed to sample it in patient space.
///
/// It is one texture where possible. A volume beyond the adapter's limits is cut into up to 16
/// bricks, which gives the same values and somewhat slower reslices.
#[derive(Clone, Debug)]
pub struct GpuVolume {
    pub(crate) views: Arc<[wgpu::TextureView]>,
    pub(crate) bricks: Bricks,
    pub(crate) shape: VolumeShape,
    /// Smallest and largest voxel.
    pub(crate) range: [f32; 2],
    pub(crate) blocks: Arc<Blocks>,
    bytes: u64,
    _memory: Reservation,
}

impl GpuVolume {
    pub fn dims(&self) -> [u32; 3] {
        self.shape.dims
    }

    pub fn shape(&self) -> &VolumeShape {
        &self.shape
    }

    /// Smallest and largest voxel.
    pub fn range(&self) -> [f32; 2] {
        self.range
    }

    /// Graphics memory taken, as counted in [`crate::memory::used`].
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// One, unless the volume is beyond a limit.
    pub fn brick_count(&self) -> usize {
        self.views.len()
    }

    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: &Volume,
        format: ScalarFormat,
    ) -> Result<Self, RenderError> {
        let options = VolumeOptions {
            format,
            ..Default::default()
        };
        let shape = VolumeShape::from(volume);
        let voxels = [&volume.voxels[..]];
        Self::from_slices(device, queue, &shape, options, voxels, |_| {
            ControlFlow::Continue(())
        })
    }

    /// Uploads slices as they come, so that the whole volume need not be in main memory. Each
    /// item holds one or more complete slices, in order. All memory is taken at the start.
    ///
    /// `progress` is called after every item and after every 64 MiB of a longer one.
    /// `ControlFlow::Break` ends the upload with [`RenderError::Cancelled`] and frees the
    /// memory. If the slices run out, for example because one cannot be read, the result is
    /// [`RenderError::BufferSize`].
    pub fn from_slices<S: AsRef<[f32]>>(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shape: &VolumeShape,
        options: VolumeOptions,
        slices: impl IntoIterator<Item = S>,
        mut progress: impl FnMut(UploadProgress) -> ControlFlow<()>,
    ) -> Result<Self, RenderError> {
        let mut upload = Upload::new(device, queue, shape, options)?;
        for item in slices {
            upload.push(item.as_ref(), &mut progress)?;
        }
        upload.finish()
    }
}

struct Upload<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    shape: VolumeShape,
    format: ScalarFormat,
    bricks: Bricks,
    textures: Vec<wgpu::Texture>,
    bytes: u64,
    memory: Reservation,
    blocks: Blocks,
    done: u32,
    /// Bytes written since the last submission.
    pending: usize,
    submitted: Option<wgpu::SubmissionIndex>,
    halves: Vec<half::f16>,
}

impl<'a> Upload<'a> {
    fn new(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        shape: &VolumeShape,
        options: VolumeOptions,
    ) -> Result<Self, RenderError> {
        let dims = shape.dims;
        element_count(dims)?;
        let format = options.format;
        let max_axis = device
            .limits()
            .max_texture_dimension_3d
            .min(options.max_axis.unwrap_or(u32::MAX))
            .max(2);
        let max_bytes = options.max_texture_bytes.unwrap_or(MAX_TEXTURE_BYTES);
        let bricks = Bricks::of(dims, max_axis, format.texel(), max_bytes).ok_or_else(|| {
            RenderError::TooLarge {
                what: "volume",
                dims,
                limit: format!(
                    "{MAX_BRICKS} textures of {max_axis} voxels per axis and {max_bytes} bytes"
                ),
            }
        })?;
        let descriptors: Vec<_> = bricks
            .all()
            .map(|at| wgpu::TextureDescriptor {
                label: Some("volume"),
                size: extent(bricks.extent(dims, at)),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: format.texture_format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
            .collect();
        let bytes = descriptors.iter().map(texture_bytes).sum();
        let memory = Reservation::new("a volume", bytes)?;
        let textures = descriptors
            .iter()
            .map(|d| checked(device, "a volume", || device.create_texture(d)))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            device,
            queue,
            shape: *shape,
            format,
            bricks,
            textures,
            bytes,
            memory,
            blocks: Blocks::new(shape),
            done: 0,
            pending: 0,
            submitted: None,
            halves: Vec::new(),
        })
    }

    fn push(
        &mut self,
        voxels: &[f32],
        progress: &mut impl FnMut(UploadProgress) -> ControlFlow<()>,
    ) -> Result<(), RenderError> {
        let [nx, ny, nz] = self.shape.dims;
        let slice = nx as usize * ny as usize;
        let room = (nz - self.done) as usize * slice;
        if !voxels.len().is_multiple_of(slice) || voxels.len() > room {
            return Err(self.wrong_size(voxels.len()));
        }
        let texel = self.format.texel();
        let slices_per_chunk = (CHUNK_BYTES / (slice * texel as usize)).max(1);
        for chunk in voxels.chunks(slice * slices_per_chunk) {
            let first = self.done;
            let count = (chunk.len() / slice) as u32;
            let index = first as usize * slice;
            let bytes = scalar_bytes(chunk, index, self.format, &mut self.halves)?;
            self.blocks.add(first, chunk);
            checked(self.device, "a volume", || {
                for (at, texture) in self.bricks.all().zip(&self.textures) {
                    let [x, y, z] = self.bricks.start(at);
                    let [w, h, d] = self.bricks.extent(self.shape.dims, at);
                    let from = z.max(first);
                    let to = (z + d).min(first + count);
                    if from >= to {
                        continue;
                    }
                    let skipped = u64::from(from - first) * slice as u64
                        + u64::from(y) * u64::from(nx)
                        + u64::from(x);
                    crate::upload::write(
                        self.queue,
                        texture,
                        from - z,
                        bytes,
                        wgpu::TexelCopyBufferLayout {
                            offset: skipped * u64::from(texel),
                            bytes_per_row: Some(nx * texel),
                            rows_per_image: Some(ny),
                        },
                        [w, h, to - from],
                    );
                }
            })?;
            self.done += count;
            self.pending += bytes.len();
            if self.pending >= CHUNK_BYTES {
                self.flush()?;
            }
            let now = UploadProgress {
                slices: self.done,
                total: nz,
            };
            if progress(now).is_break() {
                return Err(RenderError::Cancelled);
            }
        }
        Ok(())
    }

    /// Hands the copies to the GPU and waits for the ones before, so that no more than two
    /// chunks are ever in flight.
    fn flush(&mut self) -> Result<(), RenderError> {
        self.pending = 0;
        let submitted = self.queue.submit([]);
        match self.submitted.replace(submitted) {
            Some(before) => wait(self.device, Some(before)),
            None => Ok(()),
        }
    }

    fn wrong_size(&self, extra: usize) -> RenderError {
        let [nx, ny, nz] = self.shape.dims.map(u64::from);
        RenderError::BufferSize {
            expected: nx * ny * nz,
            actual: nx * ny * u64::from(self.done) + extra as u64,
        }
    }

    fn finish(mut self) -> Result<GpuVolume, RenderError> {
        if self.done != self.shape.dims[2] {
            return Err(self.wrong_size(0));
        }
        let range = self.blocks.range();
        if self.format == ScalarFormat::R16Float && !reslice::fits_half(range) {
            return Err(RenderError::Unsupported {
                what: "storing this volume, whose values need R32Float, as R16Float",
            });
        }
        self.flush()?;
        let views = checked(self.device, "a volume", || {
            self.textures
                .iter()
                .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
                .collect()
        })?;
        Ok(GpuVolume {
            views,
            bricks: self.bricks,
            shape: self.shape,
            range,
            blocks: Arc::new(self.blocks.stored(self.format)),
            bytes: self.bytes,
            _memory: self.memory,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checked by listing: every pair of neighbouring voxels is together in the brick that the
    /// shader picks for it, and no brick is beyond the limits.
    #[test]
    fn bricks_cover_every_pair_of_neighbours() {
        for n in 1..60 {
            for max in 2..20 {
                let Some(bricks) = Bricks::of([1, n, 1], max, 4, u64::MAX) else {
                    assert!((n - 1).div_ceil(max - 1) > MAX_BRICKS, "{n} {max}");
                    continue;
                };
                let (step, count) = (bricks.step[1], bricks.grid[1]);
                assert_eq!(count == 1, n <= max, "{n} {max}");
                for lower in 0..n {
                    let brick = (lower / step).min(count - 1);
                    let start = bricks.start([0, brick, 0])[1];
                    let end = start + bricks.extent([1, n, 1], [0, brick, 0])[1];
                    assert!(end - start <= max && end <= n);
                    assert!(start <= lower && (lower + 1).min(n - 1) < end, "{n} {max}");
                }
            }
        }
    }

    #[test]
    fn real_sizes() {
        let of = |dims, axis| Bricks::of(dims, axis, 4, MAX_TEXTURE_BYTES).map(|b| b.grid);
        assert_eq!(of([512, 512, 2048], 2048), Some([1, 1, 1]));
        assert_eq!(of([512, 512, 2049], 2048), Some([1, 1, 2]));
        assert_eq!(of([512, 512, 2049], 16384), Some([1, 1, 2]));
        assert_eq!(of([1024, 1024, 1024], 2048), Some([1, 1, 3]));
        // Two halves of 513 slices would be 4 MiB too large. 32 GiB is too much for 16
        // textures of 2 GiB, because of the overlap.
        assert_eq!(of([2048, 2048, 2048], 2048), None);
        assert_eq!(of([64, 64, 32753], 2048), Some([1, 1, 16]));
        assert_eq!(of([64, 64, 32754], 2048), None);
        assert_eq!(Bricks::of([2, 2, 2], 2048, 4, 31), None);
    }
}
