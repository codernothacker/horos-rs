//! The monitor that a window is on, and what it says about its size.

use eframe::egui;
#[cfg(not(windows))]
use viewer_engine::Reported;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    /// The name of the device, by which Windows knows this monitor at this socket again. Empty
    /// when there is none.
    pub id: String,
    /// Of the picture, across and down.
    pub pixels: [u32; 2],
    /// Monitors that show the same picture.
    pub copies: u32,
}

impl Monitor {
    /// Whether it will be recognised after the next start.
    pub fn is_known(&self) -> bool {
        !self.id.is_empty()
    }
}

/// The monitor below the middle of the window that `ctx` draws now.
pub fn below(ctx: &egui::Context) -> Monitor {
    let (inner, size) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size));
    let pixels = ctx.pixels_per_point();
    if let Some(found) = inner.and_then(|rect| {
        let at = rect.center() * pixels;
        at_pixel([at.x.round() as i32, at.y.round() as i32])
    }) {
        return found;
    }
    let size = size.unwrap_or_default() * pixels;
    Monitor {
        id: String::new(),
        pixels: [size.x.round() as u32, size.y.round() as u32],
        copies: 1,
    }
}

#[cfg(windows)]
use windows::at_pixel;
#[cfg(windows)]
pub use windows::report;

#[cfg(not(windows))]
fn at_pixel(_: [i32; 2]) -> Option<Monitor> {
    None
}

/// Not in the thread of the windows: it waits for the system.
#[cfg(not(windows))]
pub fn report(_: &Monitor) -> Option<Reported> {
    None
}

#[cfg(windows)]
mod windows {
    use super::Monitor;
    use viewer_engine::{Cable, Reported};
    use windows::Devices::Display::{
        DisplayMonitor, DisplayMonitorConnectionKind, DisplayMonitorUsageKind,
    };
    use windows::core::HSTRING;
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{
        DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EDD_GET_DEVICE_INTERFACE_NAME, GetSystemMetrics, SM_REMOTESESSION,
    };

    fn text(of: &[u16]) -> String {
        let end = of.iter().position(|c| *c == 0).unwrap_or(of.len());
        String::from_utf16_lossy(&of[..end])
    }

    /// In pixels of the whole desktop.
    pub fn at_pixel([x, y]: [i32; 2]) -> Option<Monitor> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: plain system calls. The pointer is that of `info`, which knows its size.
        let (there, remote) = unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let there = GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>());
            (there != 0, GetSystemMetrics(SM_REMOTESESSION) != 0)
        };
        if !there {
            return None;
        }
        let area = info.monitorInfo.rcMonitor;
        let mut ids = Vec::new();
        for number in 0.. {
            let mut device = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: the name ends with a zero, and `device` knows its size.
            let more = unsafe {
                EnumDisplayDevicesW(
                    info.szDevice.as_ptr(),
                    number,
                    &raw mut device,
                    EDD_GET_DEVICE_INTERFACE_NAME,
                )
            };
            if more == 0 {
                break;
            }
            if device.StateFlags & DISPLAY_DEVICE_ACTIVE != 0 {
                ids.push(text(&device.DeviceID));
            }
        }
        let copies = ids.len().max(1) as u32;
        // Behind a remote session is any screen, and a monitor without its own data has the
        // same name as every other one.
        let unknown = |id: &String| id.is_empty() || id.contains("Default_Monitor");
        let id = if remote || ids.iter().any(unknown) {
            String::new()
        } else {
            ids.join("|")
        };
        Some(Monitor {
            id,
            pixels: [
                (area.right - area.left).unsigned_abs(),
                (area.bottom - area.top).unsigned_abs(),
            ],
            copies,
        })
    }

    pub fn report(monitor: &Monitor) -> Option<Reported> {
        let id = monitor.id.split('|').next().filter(|id| !id.is_empty())?;
        ask(id, monitor.copies).ok()
    }

    fn ask(id: &str, copies: u32) -> windows::core::Result<Reported> {
        let monitor = DisplayMonitor::FromInterfaceIdAsync(&HSTRING::from(id))?.join()?;
        let native = monitor.NativeResolutionInRawPixels()?;
        let size = monitor.PhysicalSizeInInches()?.Value()?;
        let kind = monitor.ConnectionKind()?;
        let cable = if monitor.UsageKind()? == DisplayMonitorUsageKind::HeadMounted {
            Cable::Special
        } else if [
            DisplayMonitorConnectionKind::Internal,
            DisplayMonitorConnectionKind::Wired,
        ]
        .contains(&kind)
        {
            Cable::Direct
        } else {
            Cable::Indirect
        };
        Ok(Reported {
            mm: [size.Width, size.Height].map(|inches| f64::from(inches) * 25.4),
            native: [native.Width, native.Height].map(|v| v.max(0) as u32),
            cable,
            copies,
        })
    }
}
