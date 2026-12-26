//! Which graphics adapter to use. wgpu's own choice may be one that cannot do what the
//! viewer needs.

use crate::gpu_info::device_descriptor;
use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use std::sync::Arc;
use viewer_render::Support;
use viewer_render::wgpu::{self, Backend, Backends, DeviceType, Dx12UseFrameLatencyWaitableObject};

/// How a swap chain of DX12 paces itself. The environment variable
/// `WGPU_DX12_USE_FRAME_LATENCY_WAITABLE_OBJECT` changes it for a test.
///
/// `Wait` keeps the program from running ahead of the graphics adapter, so that input does
/// not lag behind more and more. Measured on 2026-12-23 with the software adapter of GitHub's
/// Windows machine, where one frame of the prototype takes about 0.9 s because it always
/// shows a slab MIP of 64 steps (GitHub run 51459873156), 60 frames:
///
/// | Setting  | median gap | longest gap | all 60 frames |
/// |----------|-----------:|------------:|--------------:|
/// | Wait     |     902 ms |     1935 ms |    about 60 s |
/// | None     |       4 ms |     1470 ms |    about 60 s |
/// | DontWait |       4 ms |     1529 ms |    about 60 s |
///
/// So the short gaps of the other two are no faster drawing: the frames wait in a queue, and
/// a picture appears long after the input it answers.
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
    // One frame waits for the adapter at most. A software adapter needs about 0.1 s for each,
    // and with two of them an input was in the picture only after three frames.
    options.surface.desired_maximum_frame_latency = Some(1);
    if !vsync {
        // All windows are drawn one after the other, and waiting for the display in each of
        // them would add up.
        options.surface.present_mode = present_mode();
    }
    options
}

/// The environment variable `VIEWER_PRESENT_MODE` changes it for a test.
fn present_mode() -> wgpu::PresentMode {
    present_mode_of(std::env::var("VIEWER_PRESENT_MODE").ok().as_deref())
}

pub fn present_mode_name() -> String {
    format!("{:?}", present_mode())
}

fn present_mode_of(name: Option<&str>) -> wgpu::PresentMode {
    match name {
        Some("wait") => wgpu::PresentMode::AutoVsync,
        Some("fifo") => wgpu::PresentMode::Fifo,
        Some("mailbox") => wgpu::PresentMode::Mailbox,
        _ => wgpu::PresentMode::AutoNoVsync,
    }
}

/// What the choice depends on.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub name: String,
    pub backend: Backend,
    pub kind: DeviceType,
    /// Has the formats that `viewer-render` needs to show images.
    pub renders: bool,
    /// Can show pictures in the window.
    pub presents: bool,
}

impl Candidate {
    fn new(info: &wgpu::AdapterInfo, renders: bool, presents: bool) -> Self {
        Self {
            name: info.name.clone(),
            backend: info.backend,
            kind: info.device_type,
            renders,
            presents,
        }
    }

    /// Drawn by the processor. OpenGL does not say so, only the name does.
    pub fn software(&self) -> bool {
        const NAMES: [&str; 5] = [
            "basic render",
            "gdi generic",
            "llvmpipe",
            "softpipe",
            "swiftshader",
        ];
        let name = self.name.to_lowercase();
        self.kind == DeviceType::Cpu
            || (self.backend == Backend::Gl && NAMES.iter().any(|n| name.contains(n)))
    }

    /// What the user should know about the adapter in use: a short text and an explanation.
    pub fn note(&self) -> Option<(String, String)> {
        let (short, why) = match (self.software(), self.backend) {
            (true, _) => (
                "Slow software graphics",
                "No usable graphics device was found, so the processor draws.",
            ),
            (false, Backend::Gl) => (
                "OpenGL graphics",
                "No device was found, or chosen, that works with DirectX 12 or Vulkan.",
            ),
            _ => return None,
        };
        let mut name: String = self.name.chars().take(40).collect();
        if name.len() < self.name.len() {
            name.push('…');
        }
        Some((
            format!("{short}: {name}"),
            format!("{why}\n{} [{}]", self.name, self.backend),
        ))
    }

    /// Smaller is better.
    fn rank(&self) -> u32 {
        let class = match (self.backend, self.software()) {
            (Backend::Dx12, false) => 0,
            (Backend::Metal, _) => 1,
            (Backend::Vulkan, false) => 2,
            // Even through OpenGL a device is much faster than the processor.
            (Backend::Gl, false) => 3,
            (Backend::Dx12, true) => 4,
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

/// Bytes for the images and volumes of `viewer-render` when the settings name none. wgpu does
/// not say how much memory a device has.
pub fn memory_budget(info: &wgpu::AdapterInfo) -> u64 {
    // These take it from the main memory, which all programs share.
    let shared = in_use(info).software() || info.device_type == DeviceType::IntegratedGpu;
    if shared { 1 << 30 } else { 2 << 30 }
}

/// The adapter that is in use.
pub fn in_use(info: &wgpu::AdapterInfo) -> Candidate {
    Candidate::new(info, true, true)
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
        .map(|a| {
            // Without reslicing, images can still be read.
            let renders = Support::of(a).display.is_ok();
            let presents = surface.is_none_or(|s| a.is_surface_supported(s));
            Candidate::new(&a.get_info(), renders, presents)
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
    for c in &candidates {
        let reason = match c {
            _ if software_only && !c.software() => "not a software adapter",
            Candidate { renders: false, .. } => "lacks the texture formats of images",
            _ => "cannot draw in this window",
        };
        message += &format!("\n{} [{}]: {reason}", c.name, c.backend);
    }
    if adapters.is_empty() {
        message += "\nNone was found.";
    }
    Err(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use DeviceType::*;

    fn adapter(backend: Backend, kind: DeviceType, name: &str) -> Candidate {
        Candidate {
            name: name.into(),
            backend,
            kind,
            renders: true,
            presents: true,
        }
    }

    #[test]
    fn order_of_preference() {
        let mut left = vec![
            adapter(Backend::Gl, Other, "GDI Generic"),
            adapter(Backend::Vulkan, Cpu, "llvmpipe"),
            adapter(Backend::Dx12, Cpu, "Microsoft Basic Render Driver"),
            adapter(Backend::Gl, Other, "A card"),
            adapter(Backend::Vulkan, DiscreteGpu, "A card"),
            adapter(Backend::Dx12, IntegratedGpu, "A chip"),
            adapter(Backend::Dx12, DiscreteGpu, "A card"),
        ];
        let mut order = Vec::new();
        while let Some(i) = choose(&left, false) {
            let c = left.remove(i);
            order.push((c.backend, c.kind, c.software()));
        }
        assert_eq!(
            order,
            [
                (Backend::Dx12, DiscreteGpu, false),
                (Backend::Dx12, IntegratedGpu, false),
                (Backend::Vulkan, DiscreteGpu, false),
                (Backend::Gl, Other, false),
                (Backend::Dx12, Cpu, true),
                (Backend::Gl, Other, true),
                (Backend::Vulkan, Cpu, true),
            ]
        );
    }

    /// As in a virtual machine of Parallels: DirectX 12 only in software.
    #[test]
    fn a_device_through_opengl_is_better_than_software() {
        let warp = adapter(Backend::Dx12, Cpu, "Microsoft Basic Render Driver");
        let gl = adapter(Backend::Gl, Other, "Parallels using Apple M4 (Compat)");
        assert_eq!(choose(&[warp.clone(), gl.clone()], false), Some(1));
        assert_eq!(choose(&[warp.clone(), gl.clone()], true), Some(0));
        let refused = Candidate {
            renders: false,
            ..gl
        };
        assert_eq!(choose(&[warp, refused], false), Some(0));
    }

    #[test]
    fn unusable_adapters_are_passed_over() {
        let hardware = adapter(Backend::Dx12, DiscreteGpu, "A card");
        let warp = adapter(Backend::Dx12, Cpu, "Microsoft Basic Render Driver");
        let no_format = Candidate {
            renders: false,
            ..hardware.clone()
        };
        let no_window = Candidate {
            presents: false,
            ..hardware.clone()
        };
        let all = [no_format.clone(), no_window.clone(), warp.clone()];
        assert_eq!(choose(&all, false), Some(2));
        assert_eq!(choose(&[hardware.clone(), warp], true), Some(1));
        assert_eq!(choose(&[no_format, no_window], false), None);
        assert_eq!(choose(&[hardware], true), None);
        assert_eq!(choose(&[], false), None);
    }

    #[test]
    fn only_software_and_opengl_are_worth_a_note() {
        let note = |b, k, n| adapter(b, k, n).note().map(|n| n.0);
        assert_eq!(note(Backend::Dx12, DiscreteGpu, "A card"), None);
        assert_eq!(note(Backend::Metal, IntegratedGpu, "Apple M4"), None);
        assert_eq!(
            note(Backend::Dx12, Cpu, "Microsoft Basic Render Driver").as_deref(),
            Some("Slow software graphics: Microsoft Basic Render Driver")
        );
        assert_eq!(
            note(Backend::Gl, Other, "A card").as_deref(),
            Some("OpenGL graphics: A card")
        );
        let long = note(Backend::Gl, Other, &"é".repeat(60)).unwrap();
        assert!(long.ends_with("é…") && long.chars().count() < 60, "{long}");
    }
}
