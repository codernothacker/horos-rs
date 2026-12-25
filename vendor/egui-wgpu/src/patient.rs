//! Added for the viewer, see `vendor/README.md`.

use std::time::{Duration, Instant};

/// Longer than any work that the viewer gives to the graphics card at once.
const LIMIT: Duration = Duration::from_secs(60);

/// Sets up a surface. wgpu refuses that with an error when another thread submits work while it
/// waits for the graphics card, and an error that nobody takes ends the program.
pub fn configure(
    surface: &wgpu::Surface<'_>,
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
) {
    let error = until_idle(LIMIT, || {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        surface.configure(device, config);
        // It is there already, except in a browser.
        let mut error = std::pin::pin!(scope.pop());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match error.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(error) => error,
            std::task::Poll::Pending => None,
        }
    });
    if let Some(error) = error {
        // As wgpu does it.
        panic!("wgpu error: {error}");
    }
}

/// Again, as long as work of others is the only reason against it. Gives the last error.
pub fn until_idle(
    limit: Duration,
    mut configure: impl FnMut() -> Option<wgpu::Error>,
) -> Option<wgpu::Error> {
    let begun = Instant::now();
    loop {
        let error = configure()?;
        let busy = error
            .to_string()
            .contains("Failed to wait for GPU to come idle");
        if !busy || begun.elapsed() >= limit {
            return Some(error);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
