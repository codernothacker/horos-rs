//! Calls into wgpu that report failures, including a lost device, instead of panicking.

use crate::{RenderError, memory};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Whether the device is lost: the driver was reset or updated, the graphics card was removed,
/// or the device was destroyed. Nothing made with it is of any use then. See the crate's
/// documentation for how to go on.
///
/// Costs one small buffer, as wgpu has no question for it: calls on a lost device are ignored
/// in silence, and its only notice is a callback that belongs to the application.
pub fn is_lost(device: &wgpu::Device) -> bool {
    let (failed, errors) = scoped(device, || {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe"),
            size: 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            flag.fetch_or(r.is_err(), Ordering::Relaxed);
        });
        // Only failures are reported at once. Read before `unmap`, which counts as one.
        let failed = failed.load(Ordering::Relaxed);
        buffer.unmap();
        failed
    });
    failed && !errors.exhausted
}

struct Errors {
    exhausted: bool,
    other: Option<wgpu::Error>,
}

/// Without the scopes wgpu would report errors through its uncaptured-error handler, which
/// panics.
fn scoped<T>(device: &wgpu::Device, run: impl FnOnce() -> T) -> (T, Errors) {
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = run();
    // The futures are already resolved on native backends.
    let invalid = pollster::block_on(validation.pop());
    let failed = pollster::block_on(internal.pop());
    let exhausted = pollster::block_on(memory.pop()).is_some();
    let other = invalid.or(failed);
    (result, Errors { exhausted, other })
}

/// Runs `calls`, turning failures into errors.
pub(crate) fn checked<T>(
    device: &wgpu::Device,
    what: &'static str,
    calls: impl FnOnce() -> T,
) -> Result<T, RenderError> {
    let (result, errors) = scoped(device, calls);
    if errors.exhausted {
        Err(RenderError::OutOfMemory(what))
    } else if is_lost(device) {
        // First, because using what a lost device returned is also a validation error.
        Err(RenderError::DeviceLost)
    } else if let Some(e) = errors.other {
        Err(RenderError::Gpu(e.to_string()))
    } else {
        Ok(result)
    }
}

/// For functions that cannot fail. What `calls` returns may be unusable; using it later gives
/// the error.
pub(crate) fn deferred<T>(device: &wgpu::Device, calls: impl FnOnce() -> T) -> T {
    scoped(device, calls).0
}

/// With OpenGL, waiting in one go would keep every other thread from using the device, also the
/// one that draws the windows. So it is asked again and again.
const PIECE: Duration = Duration::from_millis(1);

/// Waits for a submission, or for everything submitted.
pub(crate) fn wait(
    device: &wgpu::Device,
    submission_index: Option<wgpu::SubmissionIndex>,
) -> Result<(), RenderError> {
    // Without an index the end would move on with everything that others submit.
    let in_pieces =
        submission_index.is_some() && device.adapter_info().backend == wgpu::Backend::Gl;
    for i in 1u64.. {
        let poll = wgpu::PollType::Wait {
            submission_index: submission_index.clone(),
            timeout: in_pieces.then_some(PIECE),
        };
        // wgpu panics here when the driver says that the device is lost.
        match catch_unwind(AssertUnwindSafe(|| device.poll(poll))) {
            Ok(Ok(_)) => return Ok(()),
            Err(_) => return Err(RenderError::DeviceLost),
            // Asking whether it is lost takes the device as well.
            Ok(Err(wgpu::PollError::Timeout)) if in_pieces && !i.is_multiple_of(100) => {
                std::thread::sleep(PIECE);
            }
            Ok(Err(_)) if is_lost(device) => return Err(RenderError::DeviceLost),
            Ok(Err(wgpu::PollError::Timeout)) if in_pieces => {}
            Ok(Err(e)) => return Err(RenderError::Gpu(e.to_string())),
        }
    }
    unreachable!()
}

/// Keeps every other thread from using a device of OpenGL for so long, like a slow call of the
/// driver. To try out what happens then. False with other devices.
#[doc(hidden)]
pub fn occupy(device: &wgpu::Device, time: Duration) -> bool {
    #[cfg(windows)]
    // SAFETY: Nothing is done with the context.
    if let Some(device) = unsafe { device.as_hal::<wgpu::hal::api::Gles>() } {
        let _context = device.context().lock();
        std::thread::sleep(time);
        return true;
    }
    let _ = (device, time);
    false
}

/// A texture that is counted in [`memory::used`].
pub(crate) fn create_texture(
    device: &wgpu::Device,
    what: &'static str,
    descriptor: &wgpu::TextureDescriptor,
) -> Result<(wgpu::Texture, memory::Reservation), RenderError> {
    let reservation = memory::Reservation::new(what, texture_bytes(descriptor))?;
    let texture = checked(device, what, || device.create_texture(descriptor))?;
    Ok((texture, reservation))
}

pub(crate) fn texture_bytes(descriptor: &wgpu::TextureDescriptor) -> u64 {
    let wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers,
    } = descriptor.size;
    let texel = descriptor.format.block_copy_size(None).unwrap_or(0);
    [width, height, depth_or_array_layers]
        .iter()
        .fold(u64::from(texel), |n, &d| n.saturating_mul(u64::from(d)))
}
