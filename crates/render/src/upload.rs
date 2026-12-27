use crate::device::{checked, create_texture};
use crate::{RenderError, memory::Reservation, support};
use viewer_types::{Frame, Pixels, VoiLut};

/// Bytes handed to the queue before flushing, so staging memory does not double a volume.
pub(crate) const CHUNK_BYTES: usize = 64 << 20;

/// Storage of scalar pixels on the GPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScalarFormat {
    /// Bit-exact copy of the modality values.
    #[default]
    R32Float,
    /// Half the memory, for volumes and images only, but integers above 2048 in magnitude are rounded. Values beyond
    /// ±65504 are refused rather than turned into infinity.
    R16Float,
    /// The bits of R32Float, for targets only: every adapter can draw to it, also those of
    /// OpenGL that cannot draw to R32Float.
    R32Uint,
}

impl ScalarFormat {
    pub(crate) fn texture_format(self) -> wgpu::TextureFormat {
        match self {
            Self::R32Float => wgpu::TextureFormat::R32Float,
            Self::R16Float => wgpu::TextureFormat::R16Float,
            Self::R32Uint => wgpu::TextureFormat::R32Uint,
        }
    }

    /// Bytes per pixel.
    pub(crate) fn texel(self) -> u32 {
        match self {
            Self::R32Float | Self::R32Uint => 4,
            Self::R16Float => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct UploadOptions {
    pub format: ScalarFormat,
    /// Tile edge limit, below the adapter's own. Mainly for testing.
    pub max_tile: Option<u32>,
}

/// An image on the GPU: an array texture whose layers are row-major tiles.
#[derive(Clone, Debug)]
pub struct GpuImage {
    pub(crate) view: wgpu::TextureView,
    pub(crate) size: [u32; 2],
    pub(crate) tile: [u32; 2],
    pub(crate) tiles_x: u32,
    pub(crate) color: bool,
    /// The texture is [`ScalarFormat::R32Uint`].
    pub(crate) bits: bool,
    pub(crate) inverted: bool,
    pub(crate) voi_lut: Option<GpuVoiLut>,
    pub(crate) _memory: Reservation,
}

/// Entries of a VOI LUT as fractions of the output range, in rows of [`LUT_ROW`].
#[derive(Clone, Debug)]
pub(crate) struct GpuVoiLut {
    pub(crate) view: wgpu::TextureView,
    pub(crate) first: f32,
    /// Index of the last entry.
    pub(crate) last: f32,
    pub(crate) _memory: Reservation,
}

/// Also in display.wgsl. The largest table takes 256 rows.
const LUT_ROW: usize = 256;

impl GpuVoiLut {
    fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: &VoiLut,
    ) -> Result<Self, RenderError> {
        let entries = lut.entries();
        let mut fractions: Vec<f32> = entries
            .iter()
            .map(|&e| lut.entry_fraction(e) as f32)
            .collect();
        fractions.resize(entries.len().next_multiple_of(LUT_ROW), 0.0);
        let size = [LUT_ROW as u32, (fractions.len() / LUT_ROW) as u32, 1];
        let (texture, memory) = create_texture(
            device,
            "a VOI LUT",
            &wgpu::TextureDescriptor {
                label: Some("voi lut"),
                size: extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )?;
        let view = checked(device, "a VOI LUT", || {
            write(
                queue,
                &texture,
                0,
                bytemuck::cast_slice(&fractions),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size[0] * 4),
                    rows_per_image: None,
                },
                size,
            );
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        })?;
        Ok(Self {
            view,
            _memory: memory,
            first: lut.first() as f32,
            last: (entries.len() - 1) as f32,
        })
    }
}

impl GpuImage {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn tile_count(&self) -> u32 {
        self.tiles_x * self.size[1].div_ceil(self.tile[1])
    }

    /// The same pixels with another VOI LUT, for files that hold several.
    pub fn with_voi_lut(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: &VoiLut,
    ) -> Result<Self, RenderError> {
        Ok(Self {
            voi_lut: Some(GpuVoiLut::upload(device, queue, lut)?),
            ..self.clone()
        })
    }

    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame,
        options: UploadOptions,
    ) -> Result<Self, RenderError> {
        let size = [frame.width, frame.height];
        let dims = [size[0], size[1], 1];
        let count = element_count(dims)?;
        let limits = device.limits();
        let max = limits
            .max_texture_dimension_2d
            .min(options.max_tile.unwrap_or(u32::MAX))
            .max(1);
        let tiles = size.map(|n| n.div_ceil(max));
        let tile = [size[0].div_ceil(tiles[0]), size[1].div_ceil(tiles[1])];
        let layers = u64::from(tiles[0]) * u64::from(tiles[1]);
        let layers = match u32::try_from(layers) {
            Ok(n) => u64::from(support::array_layers(device.adapter_info().backend, n)),
            Err(_) => layers, // too many in any case
        };
        if layers > u64::from(limits.max_texture_array_layers) {
            return Err(RenderError::TooLarge {
                what: "image",
                dims,
                limit: format!("{} tiles of {max} x {max}", limits.max_texture_array_layers),
            });
        }

        let mut halves = Vec::new();
        let (format, texel, bytes): (_, _, &[u8]) = match &frame.pixels {
            Pixels::Gray(v) => {
                expect_len(v.len(), count)?;
                (
                    options.format.texture_format(),
                    options.format.texel(),
                    scalar_bytes(v, 0, options.format, &mut halves)?,
                )
            }
            Pixels::Rgba8(v) => {
                expect_len(v.len(), count * 4)?;
                (wgpu::TextureFormat::Rgba8Unorm, 4, v)
            }
        };
        let (texture, memory) = create_texture(
            device,
            "an image",
            &wgpu::TextureDescriptor {
                label: Some("frame"),
                size: extent([tile[0], tile[1], layers as u32]),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )?;
        let view = checked(device, "an image", || {
            let mut pending = 0;
            for ty in 0..tiles[1] {
                for tx in 0..tiles[0] {
                    let start = [tx * tile[0], ty * tile[1]];
                    let extent_px = [0, 1].map(|i| tile[i].min(size[i] - start[i]));
                    write(
                        queue,
                        &texture,
                        ty * tiles[0] + tx,
                        bytes,
                        wgpu::TexelCopyBufferLayout {
                            offset: (u64::from(start[1]) * u64::from(size[0])
                                + u64::from(start[0]))
                                * u64::from(texel),
                            bytes_per_row: Some(size[0] * texel),
                            rows_per_image: None,
                        },
                        [extent_px[0], extent_px[1], 1],
                    );
                    pending += (extent_px[0] * extent_px[1] * texel) as usize;
                    if pending >= CHUNK_BYTES {
                        queue.submit([]);
                        pending = 0;
                    }
                }
            }
            array_view(&texture)
        })?;
        Ok(Self {
            view,
            _memory: memory,
            size,
            tile,
            tiles_x: tiles[0],
            color: matches!(frame.pixels, Pixels::Rgba8(_)),
            bits: false,
            inverted: frame.inverted,
            voi_lut: frame
                .voi_lut
                .as_ref()
                .map(|lut| GpuVoiLut::upload(device, queue, lut))
                .transpose()?,
        })
    }
}

pub(crate) fn element_count(dims: [u32; 3]) -> Result<u64, RenderError> {
    if dims.contains(&0) {
        return Err(RenderError::Empty(dims));
    }
    dims.iter()
        .try_fold(1u64, |n, &d| n.checked_mul(u64::from(d)))
        .ok_or(RenderError::TooLarge {
            what: "buffer",
            dims,
            limit: "2^64 elements".into(),
        })
}

pub(crate) fn expect_len(actual: usize, expected: u64) -> Result<(), RenderError> {
    let actual = actual as u64;
    if actual == expected {
        Ok(())
    } else {
        Err(RenderError::BufferSize { expected, actual })
    }
}

/// `first` is the index of `values[0]` in the whole buffer, for error messages.
pub(crate) fn scalar_bytes<'a>(
    values: &'a [f32],
    first: usize,
    format: ScalarFormat,
    halves: &'a mut Vec<half::f16>,
) -> Result<&'a [u8], RenderError> {
    // NaN has no defined place in a window, and shaders may assume it never occurs.
    if let Some(i) = values.iter().position(|v| !v.is_finite()) {
        return Err(RenderError::NonFinite { index: first + i });
    }
    match format {
        ScalarFormat::R32Uint => Err(RenderError::Unsupported {
            what: "storing pixels as R32Uint",
        }),
        ScalarFormat::R32Float => Ok(bytemuck::cast_slice(values)),
        ScalarFormat::R16Float => {
            halves.clear();
            halves.extend(values.iter().map(|&v| half::f16::from_f32(v)));
            if let Some(i) = halves.iter().position(|h| !h.is_finite()) {
                return Err(RenderError::OutOfHalfRange {
                    index: first + i,
                    value: values[i],
                });
            }
            Ok(bytemuck::cast_slice(halves))
        }
    }
}

pub(crate) fn extent([width, height, depth_or_array_layers]: [u32; 3]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers,
    }
}

/// Writes at `(0, 0, z)`, where z is a slice or an array layer.
pub(crate) fn write(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    z: u32,
    bytes: &[u8],
    layout: wgpu::TexelCopyBufferLayout,
    [width, height, depth]: [u32; 3],
) {
    let one = |z, layout, depth| {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: 0, z },
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            layout,
            extent([width, height, depth]),
        );
    };
    // With Direct3D 12, wgpu 30 takes the slices of a 3D texture as if nothing were between them,
    // whatever `rows_per_image` says: `to_subresource_footprint` in wgpu-hal. So the slices of a
    // part of a volume are written one by one.
    match (layout.bytes_per_row, layout.rows_per_image) {
        (Some(row), Some(rows)) if depth > 1 && rows != height => {
            for i in 0..depth {
                let offset = layout.offset + u64::from(i) * u64::from(row) * u64::from(rows);
                one(z + i, wgpu::TexelCopyBufferLayout { offset, ..layout }, 1);
            }
        }
        _ => one(z, layout, depth),
    }
}

pub(crate) fn array_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}
