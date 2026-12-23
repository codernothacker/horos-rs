//! Getting a device, for all test programs.

use viewer_render::wgpu;

/// A device of its own, or `None` without an adapter.
pub fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()?;
    let gpu = adapter.request_device(&wgpu::DeviceDescriptor {
        // Nothing optional: the crate must not depend on FLOAT32_FILTERABLE.
        required_features: wgpu::Features::empty(),
        ..Default::default()
    });
    eprintln!("adapter: {:?}", adapter.get_info());
    Some(pollster::block_on(gpu).unwrap())
}

/// Says that a test is skipped, or fails it with `VIEWER_REQUIRE_GPU=1`.
pub fn no_adapter() {
    assert!(
        std::env::var_os("VIEWER_REQUIRE_GPU").is_none_or(|v| v != "1"),
        "VIEWER_REQUIRE_GPU=1, but there is no wgpu adapter"
    );
    eprintln!("SKIPPED: no wgpu adapter on this machine");
}
