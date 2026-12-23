//! Which graphics adapter to use. wgpu's own choice may be one that cannot do what the
//! viewer needs.

use crate::gpu_info::{device_descriptor, is_software};
use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use std::sync::Arc;
use viewer_render::Support;
use viewer_render::wgpu::{self, Backend, Backends, DeviceType, Dx12UseFrameLatencyWaitableObject};

/// How a swap chain of DX12 paces itself. The environment variable
/// `WGPU_DX12_USE_FRAME_LATENCY_WAITABLE_OBJECT` changes it for a test.
const DX12_LATENCY: Dx12UseFrameLatencyWaitableObject = Dx12UseFrameLatencyWaitableObject::Wait;

/// The only place that says how eframe uses wgpu.
pub fn wgpu_options(backends: Backends, software_only: bool, vsync: bool) -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = backends;
    setup
        .instance_descriptor
        .backend_options
        .dx12
        .latency_waitable_object = DX12_LATENCY.with_env();
    setup.device_descriptor = Arc::new(device_descriptor);
    setup.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
        select(adapters, surface, software_only)
    }));
    let mut options = WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    };
    if !vsync {
        // All windows are drawn one after the other, and waiting for the display in each of
        // them would add up.
        options.surface.present_mode = wgpu::PresentMode::AutoNoVsync;
    }
    options
}

/// What the choice depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub backend: Backend,
    pub kind: DeviceType,
    /// Has the formats that `viewer-render` needs to show images.
    pub renders: bool,
    /// Can show pictures in the window.
    pub presents: bool,
}

impl Candidate {
    fn software(&self) -> bool {
        self.kind == DeviceType::Cpu
    }

    /// Smaller is better.
    fn rank(&self) -> u32 {
        let class = match (self.backend, self.software()) {
            (Backend::Dx12, false) => 0,
            (Backend::Metal, _) => 1,
            (Backend::Vulkan, false) => 2,
            (Backend::Dx12, true) => 3,
            (Backend::Gl, _) => 4,
            _ => 5,
        };
        let kind = match self.kind {
            DeviceType::DiscreteGpu => 0,
            DeviceType::IntegratedGpu => 1,
            _ => 2,
        };
        class * 10 + kind
    }
}

/// Index of the best usable adapter.
pub fn choose(candidates: &[Candidate], software_only: bool) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.renders && c.presents && (c.software() || !software_only))
        .min_by_key(|(i, c)| (c.rank(), *i))
        .map(|(i, _)| i)
}

/// For eframe, which hands over all adapters and the surface of the window.
pub fn select(
    adapters: &[wgpu::Adapter],
    surface: Option<&wgpu::Surface<'_>>,
    software_only: bool,
) -> Result<wgpu::Adapter, String> {
    let candidates: Vec<Candidate> = adapters
        .iter()
        .map(|a| Candidate {
            backend: a.get_info().backend,
            kind: a.get_info().device_type,
            // Without reslicing, images can still be read.
            renders: Support::of(a).display.is_ok(),
            presents: surface.is_none_or(|s| a.is_surface_supported(s)),
        })
        .collect();
    if let Some(i) = choose(&candidates, software_only) {
        return Ok(adapters[i].clone());
    }
    let mut message = if software_only {
        "No software graphics adapter can show images.".to_owned()
    } else {
        "No graphics adapter of this computer can show images. An update of the graphics \
         driver may help."
            .to_owned()
    };
    for (a, c) in adapters.iter().zip(&candidates) {
        let info = a.get_info();
        let reason = match c {
            _ if software_only && !is_software(a) => "not a software adapter",
            Candidate { renders: false, .. } => "lacks the texture formats of images",
            _ => "cannot draw in this window",
        };
        message += &format!("\n{} [{}]: {reason}", info.name, info.backend);
    }
    if adapters.is_empty() {
        message += "\nNone was found.";
    }
    Err(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(backend: Backend, kind: DeviceType) -> Candidate {
        Candidate {
            backend,
            kind,
            renders: true,
            presents: true,
        }
    }

    #[test]
    fn order_of_preference() {
        use DeviceType::*;
        let mut left = vec![
            adapter(Backend::Gl, Other),
            adapter(Backend::Dx12, Cpu),
            adapter(Backend::Vulkan, Cpu),
            adapter(Backend::Vulkan, DiscreteGpu),
            adapter(Backend::Dx12, IntegratedGpu),
            adapter(Backend::Dx12, DiscreteGpu),
        ];
        let mut order = Vec::new();
        while let Some(i) = choose(&left, false) {
            let c = left.remove(i);
            order.push((c.backend, c.kind));
        }
        assert_eq!(
            order,
            [
                (Backend::Dx12, DiscreteGpu),
                (Backend::Dx12, IntegratedGpu),
                (Backend::Vulkan, DiscreteGpu),
                (Backend::Dx12, Cpu),
                (Backend::Gl, Other),
                (Backend::Vulkan, Cpu),
            ]
        );
    }

    #[test]
    fn unusable_adapters_are_passed_over() {
        let hardware = adapter(Backend::Dx12, DeviceType::DiscreteGpu);
        let warp = adapter(Backend::Dx12, DeviceType::Cpu);
        let no_format = Candidate {
            renders: false,
            ..hardware
        };
        let no_window = Candidate {
            presents: false,
            ..hardware
        };
        assert_eq!(choose(&[no_format, no_window, warp], false), Some(2));
        assert_eq!(choose(&[hardware, warp], true), Some(1));
        assert_eq!(choose(&[no_format, no_window], false), None);
        assert_eq!(choose(&[hardware], true), None);
        assert_eq!(choose(&[], false), None);
    }
}
