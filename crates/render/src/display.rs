use crate::device::{checked, deferred};
use crate::{Affine2, GpuImage, RenderError, ViewTransform, memory::Reservation, support};
use std::sync::OnceLock;
use viewer_types::{VoiFunction, Window};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interpolation {
    Nearest,
    /// Bilinear on modality values, before windowing.
    #[default]
    Linear,
}

/// 256 straight-alpha RGBA entries. The windowed fraction picks the nearest one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clut(pub [[u8; 4]; 256]);

impl Clut {
    /// Black, red, yellow, white.
    pub fn hot() -> Self {
        Self(std::array::from_fn(|i| {
            let ramp = |start: usize| (i.saturating_sub(start) * 3).min(255) as u8;
            [ramp(0), ramp(85), ramp(170), 255]
        }))
    }
}

#[derive(Clone, Debug)]
pub struct GpuClut {
    view: wgpu::TextureView,
    _memory: Reservation,
}

impl GpuClut {
    /// Failures, such as a lost device, show up in [`Renderer::prepare`].
    pub fn upload(device: &wgpu::Device, queue: &wgpu::Queue, clut: &Clut) -> Self {
        let size = wgpu::Extent3d {
            width: 256,
            height: 1,
            depth_or_array_layers: 1,
        };
        let view = deferred(device, || {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("clut"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                texture.as_image_copy(),
                clut.0.as_flattened(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(1024),
                    rows_per_image: None,
                },
                size,
            );
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        });
        Self {
            view,
            _memory: Reservation::always(1024),
        }
    }
}

/// One image and how to colour it. The type parameters let the CPU reference take the same
/// description with a `Frame` and a `Clut`.
///
/// Colour images ignore `window`, `voi` and `clut`. [`VoiFunction::Lut`] ignores `window` and
/// is an error for an image that was uploaded without a VOI LUT.
pub struct Layer<'a, I = GpuImage, C = GpuClut> {
    pub image: &'a I,
    pub window: Window,
    pub voi: VoiFunction,
    /// Extra inversion, on top of the image's own MONOCHROME1 flag.
    pub invert: bool,
    /// Applied after inversion.
    pub clut: Option<&'a C>,
    pub interpolation: Interpolation,
}

/// A second layer mixed over the first.
pub struct Overlay<'a, I = GpuImage, C = GpuClut> {
    pub layer: Layer<'a, I, C>,
    /// From base pixel coordinates to this layer's; see [`crate::plane_pixel_map`].
    pub pixel_from_base: Affine2,
    /// 0..=1, multiplied by the alpha of the colour lookup.
    pub opacity: f32,
}

pub struct DisplayParams<'a, I = GpuImage, C = GpuClut> {
    pub base: Layer<'a, I, C>,
    pub overlay: Option<Overlay<'a, I, C>>,
    pub view: ViewTransform,
    pub background: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LayerUniform {
    rows: [[f32; 4]; 2],
    size: [i32; 2],
    tile: [i32; 2],
    window: [f32; 4],
    tiles_x: i32,
    flags: u32,
    opacity: f32,
    pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    layers: [LayerUniform; 2],
    background: [f32; 4],
    origin: [f32; 2],
    srgb_target: u32,
    has_overlay: u32,
}

/// `[lower edge, upper edge, centre, width]` such that all window functions share the shader's
/// `x <= lower ? 0 : x > upper ? 1 : f((x - centre) / width)`. A width of zero makes the
/// edges equal, so the division is never reached.
fn window_coefficients(window: &Window, voi: VoiFunction) -> Result<[f32; 4], RenderError> {
    let (c, w) = match voi {
        VoiFunction::Linear => (window.center - 0.5, window.width.max(1.0) - 1.0),
        _ => (window.center, window.width),
    };
    let half = match voi {
        // Twenty widths away the sigmoid is within 1e-34 of its limit, and closer by its
        // exponential cannot overflow.
        VoiFunction::Sigmoid => w.max(0.0) * 20.0,
        _ => w / 2.0,
    };
    let lower = c - half;
    let upper = if w > 0.0 { c + half } else { lower };
    let coefficients = [lower, upper, c, w].map(|v| v as f32);
    if coefficients.iter().all(|v| v.is_finite()) {
        Ok(coefficients)
    } else {
        Err(RenderError::InvalidWindow)
    }
}

fn layer_uniform(
    layer: &Layer,
    to_pixel: &Affine2,
    opacity: f32,
) -> Result<LayerUniform, RenderError> {
    let image = layer.image;
    let lut = layer.voi == VoiFunction::Lut && !image.color;
    let window = if lut {
        let lut = image.voi_lut.as_ref().ok_or(RenderError::MissingVoiLut)?;
        [lut.first, lut.last, 0.0, 0.0]
    } else {
        window_coefficients(&layer.window, layer.voi)?
    };
    let flags = [
        layer.interpolation == Interpolation::Linear,
        layer.invert ^ image.inverted,
        image.color,
        layer.clut.is_some(),
        layer.voi == VoiFunction::Sigmoid,
        lut,
    ];
    Ok(LayerUniform {
        rows: std::array::from_fn(|i| {
            [
                to_pixel.m[i][0] as f32,
                to_pixel.m[i][1] as f32,
                to_pixel.t[i] as f32,
                0.0,
            ]
        }),
        size: image.size.map(|n| n as i32),
        tile: image.tile.map(|n| n as i32),
        window,
        tiles_x: image.tiles_x as i32,
        flags: (0..).zip(flags).map(|(i, f)| u32::from(f) << i).sum(),
        opacity,
        pad: 0,
    })
}

/// Per-viewport GPU state: a small uniform buffer and the bindings last used.
pub struct ViewSlot {
    uniform: wgpu::Buffer,
    bound: Option<Bound>,
}

struct Bound {
    pipeline: wgpu::RenderPipeline,
    views: [wgpu::TextureView; 6],
    group: wgpu::BindGroup,
    /// The group keeps its textures, so they stay counted.
    _memory: Vec<Reservation>,
}

pub struct Renderer {
    /// By which of the two layers are [`crate::ScalarFormat::R32Uint`].
    pipelines: [OnceLock<(wgpu::BindGroupLayout, wgpu::RenderPipeline)>; 4],
    target: wgpu::TextureFormat,
    no_clut: GpuClut,
    srgb_target: bool,
    eye: Option<Glass>,
}

/// The glass before an eye, for two pictures over each other. Each picture is drawn in grey and
/// only into the colours that its eye sees; the others stay as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glass {
    Red,
    /// Green and blue.
    Cyan,
}

impl Renderer {
    /// `target` is the format of the render pass this will draw into. An adapter that cannot
    /// draw into it gives [`RenderError::Unsupported`].
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: wgpu::TextureFormat,
    ) -> Result<Self, RenderError> {
        Self::with(device, queue, target, None)
    }

    /// For one eye of a red and cyan picture.
    pub fn for_glass(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: wgpu::TextureFormat,
        glass: Glass,
    ) -> Result<Self, RenderError> {
        Self::with(device, queue, target, Some(glass))
    }

    fn with(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: wgpu::TextureFormat,
        eye: Option<Glass>,
    ) -> Result<Self, RenderError> {
        if !support::allows(device, target, wgpu::TextureUsages::RENDER_ATTACHMENT) {
            return Err(support::lost_or(
                device,
                RenderError::Unsupported {
                    what: "rendering to the format of the display",
                },
            ));
        }
        let made = Self {
            pipelines: Default::default(),
            target,
            no_clut: GpuClut::upload(device, queue, &Clut([[0; 4]; 256])),
            srgb_target: target.is_srgb(),
            eye,
        };
        made.pipeline(device, [false; 2])?;
        // Compiling takes time that the first reslice should not wait for.
        if support::format(device) == Ok(crate::ScalarFormat::R32Uint) {
            for bits in [[true, true], [false, true], [true, false]] {
                made.pipeline(device, bits)?;
            }
        }
        Ok(made)
    }

    /// `bits` says of the base and of the overlay whether they are R32Uint.
    fn pipeline(
        &self,
        device: &wgpu::Device,
        bits: [bool; 2],
    ) -> Result<&(wgpu::BindGroupLayout, wgpu::RenderPipeline), RenderError> {
        use wgpu::TextureViewDimension::{D2, D2Array};
        let slot = &self.pipelines[usize::from(bits[0]) + 2 * usize::from(bits[1])];
        if let Some(made) = slot.get() {
            return Ok(made);
        }
        let pixels = |binding, bits| wgpu::BindGroupLayoutEntry {
            ty: wgpu::BindingType::Texture {
                sample_type: match bits {
                    true => wgpu::TextureSampleType::Uint,
                    false => wgpu::TextureSampleType::Float { filterable: false },
                },
                view_dimension: D2Array,
                multisampled: false,
            },
            ..texture_entry(binding, D2Array)
        };
        let source = String::from(include_str!("display.wgsl"))
            + &layer_source("base", 1, bits[0])
            + &layer_source("overlay", 3, bits[1]);
        let made = fullscreen_pipeline(
            device,
            "display",
            &source,
            &[
                uniform_entry(0),
                pixels(1, bits[0]),
                texture_entry(2, D2),
                pixels(3, bits[1]),
                texture_entry(4, D2),
                texture_entry(5, D2),
                texture_entry(6, D2),
            ],
            match self.eye {
                None => ("fs_main", self.target.into()),
                Some(glass) => {
                    let colours = match glass {
                        Glass::Red => wgpu::ColorWrites::RED,
                        Glass::Cyan => wgpu::ColorWrites::GREEN | wgpu::ColorWrites::BLUE,
                    };
                    let target = wgpu::ColorTargetState {
                        write_mask: colours | wgpu::ColorWrites::ALPHA,
                        ..self.target.into()
                    };
                    ("fs_grey", target)
                }
            },
        )?;
        Ok(slot.get_or_init(|| made))
    }

    pub fn new_slot(&self, device: &wgpu::Device) -> ViewSlot {
        ViewSlot {
            uniform: deferred(device, || {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("display params"),
                    size: size_of::<Uniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            }),
            bound: None,
        }
    }

    /// Writes this frame's uniform. `origin` is the viewport's top-left corner within the
    /// render target and `viewport` its size, both in physical pixels.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: &mut ViewSlot,
        params: &DisplayParams,
        origin: [f32; 2],
        viewport: [f64; 2],
    ) -> Result<(), RenderError> {
        params.view.validate()?;
        let base = &params.base;
        let overlay = params.overlay.as_ref();
        let to_base = params.view.screen_to_pixel(viewport);
        let base_uniform = layer_uniform(base, &to_base, 1.0)?;
        let uniform = Uniform {
            layers: [
                base_uniform,
                match overlay {
                    Some(o) => layer_uniform(
                        &o.layer,
                        &o.pixel_from_base.after(&to_base),
                        o.opacity.clamp(0.0, 1.0),
                    )?,
                    None => base_uniform,
                },
            ],
            background: [
                params.background[0],
                params.background[1],
                params.background[2],
                1.0,
            ],
            origin,
            srgb_target: self.srgb_target.into(),
            has_overlay: overlay.is_some().into(),
        };

        let over = overlay.map_or(base, |o| &o.layer);
        let clut = |l: &Layer| l.clut.unwrap_or(&self.no_clut).view.clone();
        // Any texture will do where there is no LUT, as the shader does not read it.
        let lut = |l: &Layer| match &l.image.voi_lut {
            Some(lut) => lut.view.clone(),
            None => self.no_clut.view.clone(),
        };
        let views = [
            base.image.view.clone(),
            clut(base),
            over.image.view.clone(),
            clut(over),
            lut(base),
            lut(over),
        ];
        let bound = slot.bound.as_ref().is_some_and(|b| b.views == views);
        let (layout, pipeline) = self.pipeline(device, [base.image.bits, over.image.bits])?;
        let group = checked(device, "the display", || {
            queue.write_buffer(&slot.uniform, 0, bytemuck::bytes_of(&uniform));
            if bound {
                return None;
            }
            let mut entries = vec![wgpu::BindGroupEntry {
                binding: 0,
                resource: slot.uniform.as_entire_binding(),
            }];
            entries.extend(
                (1..)
                    .zip(&views)
                    .map(|(binding, view)| wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(view),
                    }),
            );
            Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("display"),
                layout,
                entries: &entries,
            }))
        })?;
        if let Some(group) = group {
            let mut held = Vec::new();
            for l in [base, over] {
                held.push(l.image._memory.clone());
                held.push(l.clut.unwrap_or(&self.no_clut)._memory.clone());
                held.extend(l.image.voi_lut.as_ref().map(|lut| lut._memory.clone()));
            }
            slot.bound = Some(Bound {
                pipeline: pipeline.clone(),
                views,
                group,
                _memory: held,
            });
        }
        Ok(())
    }

    /// Fills the current viewport. Draws nothing if the slot was never prepared.
    pub fn draw(&self, pass: &mut wgpu::RenderPass, slot: &ViewSlot) {
        if let Some(Bound {
            pipeline, group, ..
        }) = &slot.bound
        {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// Everything about the pixels of the layer `name`.
fn layer_source(name: &str, binding: u32, bits: bool) -> String {
    let (kind, load) = match bits {
        true => (
            "u32",
            "vec4f(bitcast<f32>(textureLoad(pixels, p, layer, 0).r), 0.0, 0.0, 1.0)",
        ),
        false => ("f32", "textureLoad(pixels, p, layer, 0)"),
    };
    let source = format!(
        "
        @group(0) @binding({binding}) var pixels_LAYER: texture_2d_array<{kind}>;
        fn load_LAYER(p: vec2i, layer: i32) -> vec4f {{ return {load}; }}
        "
    );
    (source.replace("(pixels,", "(pixels_LAYER,") + include_str!("display_layer.wgsl"))
        .replace("LAYER", name)
}

pub(crate) fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// Unfilterable, so R32Float binds without the optional `FLOAT32_FILTERABLE` feature.
pub(crate) fn texture_entry(
    binding: u32,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

/// A pipeline that covers the viewport, and the layout of its only bind group.
pub(crate) fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &'static str,
    source: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
    (entry, target): (&str, wgpu::ColorTargetState),
) -> Result<(wgpu::BindGroupLayout, wgpu::RenderPipeline), RenderError> {
    checked(device, label, || {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(target)],
            }),
            multiview_mask: None,
            cache: None,
        });
        (layout, pipeline)
    })
}
