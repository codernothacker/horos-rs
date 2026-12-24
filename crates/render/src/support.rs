//! What an adapter or device can do, found out before anything is drawn.
//!
//! WebGPU guarantees everything this crate uses, but OpenGL adapters are allowed less. There
//! the 32-bit float formats can usually be sampled and not rendered to, so that reslices have
//! to go into other formats.

use crate::{
    RenderError, ScalarFormat,
    device::{checked, is_lost},
};
use wgpu::{TextureFormat, TextureUsages};

const UPLOAD: TextureUsages = TextureUsages::TEXTURE_BINDING.union(TextureUsages::COPY_DST);
const RESLICE_TARGET: TextureUsages = TextureUsages::RENDER_ATTACHMENT
    .union(TextureUsages::TEXTURE_BINDING)
    .union(TextureUsages::COPY_SRC);

/// What this crate can do on an adapter.
#[derive(Clone, Debug, PartialEq)]
pub struct Support {
    /// Showing images, windowed and fused, in a target of the caller's choice.
    pub display: Result<(), RenderError>,
    /// [`crate::Reslicer`] and projections, with the format of the results. Both that are
    /// possible keep every value.
    pub reslice: Result<ScalarFormat, RenderError>,
}

/// `VIEWER_RESLICE_TO=R32Uint` makes any adapter work like one that cannot render to R32Float,
/// for tests.
fn forced() -> Option<ScalarFormat> {
    let to = std::env::var("VIEWER_RESLICE_TO").ok()?;
    (to == "R32Uint").then_some(ScalarFormat::R32Uint)
}

impl Support {
    pub fn of(adapter: &wgpu::Adapter) -> Self {
        let mut support =
            Self::from_usages(|format| adapter.get_texture_format_features(format).allowed_usages);
        if let (Ok(format), Some(forced)) = (&mut support.reslice, forced()) {
            *format = forced;
        }
        support
    }

    /// The decision itself, for a given table of allowed usages.
    pub fn from_usages(allowed: impl Fn(TextureFormat) -> TextureUsages) -> Self {
        let sampled = |format, what| {
            if allowed(format).contains(UPLOAD) {
                Ok(())
            } else {
                Err(RenderError::Unsupported { what })
            }
        };
        let scalars = sampled(TextureFormat::R32Float, "sampling R32Float textures");
        let colours = sampled(TextureFormat::Rgba8Unorm, "sampling Rgba8Unorm textures");
        Self {
            display: scalars.clone().and(colours),
            reslice: scalars
                .and_then(|()| choose(|format| allowed(format).contains(RESLICE_TARGET))),
        }
    }
}

/// R32Float, or else its bits as integers, which every OpenGL ES 3 and desktop OpenGL 3 can render
/// to. Never R16Float: a colour table makes several grey levels of what it loses.
fn choose(can_render: impl Fn(TextureFormat) -> bool) -> Result<ScalarFormat, RenderError> {
    let mut formats = [ScalarFormat::R32Float, ScalarFormat::R32Uint].into_iter();
    let found = formats.find(|f| can_render(f.texture_format()));
    found.ok_or(RenderError::Unsupported {
        what: "rendering to R32Float or R32Uint textures",
    })
}

/// The same choice for a device, whose adapter is not known here.
pub(crate) fn format(device: &wgpu::Device) -> Result<ScalarFormat, RenderError> {
    match choose(|format| allows(device, format, RESLICE_TARGET)) {
        Ok(format) => Ok(forced().unwrap_or(format)),
        Err(e) => Err(lost_or(device, e)),
    }
}

/// A lost device supports nothing, but that is not the reason to give.
pub(crate) fn lost_or(device: &wgpu::Device, e: RenderError) -> RenderError {
    if is_lost(device) {
        RenderError::DeviceLost
    } else {
        e
    }
}

/// Asks by creating a texture of one pixel, which is outside the memory budget.
pub(crate) fn allows(device: &wgpu::Device, format: TextureFormat, usage: TextureUsages) -> bool {
    checked(device, "a texture", || {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("probe"),
            size: wgpu::Extent3d::default(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    })
    .is_ok()
}

/// How many layers to allocate for `needed` ones that are read as an array.
///
/// OpenGL has no texture views, so wgpu picks the kind of texture from the number of layers:
/// one layer is not an array, and a multiple of six can be a cube. Both would be read as
/// black. An unused layer avoids that.
pub(crate) fn array_layers(backend: wgpu::Backend, needed: u32) -> u32 {
    if backend == wgpu::Backend::Gl && (needed == 1 || needed.is_multiple_of(6)) {
        needed + 1
    } else {
        needed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: TextureUsages = TextureUsages::empty();

    fn support(r32: TextureUsages, r16: TextureUsages, bits: TextureUsages) -> Support {
        with_colours(r32, r16, bits, TextureUsages::all())
    }

    fn with_colours(
        r32: TextureUsages,
        r16: TextureUsages,
        bits: TextureUsages,
        rgba8: TextureUsages,
    ) -> Support {
        Support::from_usages(|format| match format {
            TextureFormat::R32Float => r32,
            TextureFormat::R16Float => r16,
            TextureFormat::R32Uint => bits,
            TextureFormat::Rgba8Unorm => rgba8,
            _ => NONE,
        })
    }

    #[test]
    fn decision_for_made_up_adapters() {
        use ScalarFormat::{R32Float, R32Uint};
        let all = TextureUsages::all();
        let full = support(all, all, all);
        assert_eq!((full.display, full.reslice), (Ok(()), Ok(R32Float)));

        // OpenGL with half-float targets, as in Parallels, and without any.
        let half = support(UPLOAD, all, all);
        assert_eq!(half.display, Ok(()));
        assert_eq!(half.reslice, Ok(R32Uint));
        let bits = support(UPLOAD, UPLOAD, all);
        assert_eq!(bits.reslice, Ok(R32Uint));
        // Half-float targets alone would lose something. Not known to exist.
        assert!(support(UPLOAD, all, UPLOAD).reslice.is_err());
        let flat = support(UPLOAD, UPLOAD, UPLOAD);
        assert_eq!(flat.display, Ok(()));
        assert!(matches!(flat.reslice, Err(RenderError::Unsupported { .. })));

        // A target that cannot be sampled or read back is of no use.
        let write_only = support(UPLOAD | TextureUsages::RENDER_ATTACHMENT, NONE, NONE);
        assert!(write_only.reslice.is_err());

        // Without R32Float nothing can be uploaded, whatever else there is.
        let none = support(NONE, all, all);
        assert!(none.display.is_err() && none.reslice.is_err());
        // Colour lookup tables are needed for display only.
        let grey = with_colours(all, all, all, NONE);
        assert!(grey.display.is_err() && grey.reslice.is_ok());
    }

    #[test]
    fn opengl_never_gets_one_or_six_layers() {
        use wgpu::Backend::{Dx12, Gl};
        let layers = [1, 2, 5, 6, 7, 12, 13];
        assert_eq!(layers.map(|n| array_layers(Dx12, n)), layers);
        assert_eq!(layers.map(|n| array_layers(Gl, n)), [2, 2, 5, 7, 7, 13, 13]);
    }
}
