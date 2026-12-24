//! What eframe leaves to the program on Windows: windows that begin within the screen, title
//! bars that stay dark, and pictures of the windows as they are on the screen, with their title
//! bars. All of it is for the windows
//! of the calling thread, which has to be the one that made them.

#[cfg(not(windows))]
use crate::place::Place;

#[cfg(windows)]
pub use windows::{
    Title, announce_settings, check_places, main_window, owner, picture, place,
    prepare_new_windows, put, titles, undo_titles,
};

#[cfg(not(windows))]
pub fn prepare_new_windows() {}

#[cfg(not(windows))]
pub fn check_places() -> Result<(), String> {
    Ok(())
}

/// The main window.
#[cfg(windows)]
pub type Main = windows_sys::Win32::Foundation::HWND;
#[cfg(not(windows))]
pub type Main = isize;

#[cfg(not(windows))]
pub fn main_window() -> Option<Main> {
    None
}

#[cfg(not(windows))]
pub fn put(_: Main, _: &Place) {}

#[cfg(not(windows))]
pub fn place(_: Main) -> Option<Place> {
    None
}

#[cfg(windows)]
mod windows {
    use crate::place::{Monitor, Place, fitted};
    use crate::theme;
    use eframe::egui::{Color32, ColorImage};
    use std::io::Error;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DwmGetWindowAttribute, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW,
        MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
        MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, EnumThreadWindows, GA_ROOT, GetAncestor, GetForegroundWindow, GetPropW,
        GetSystemMetrics, GetWindowPlacement, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed,
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE,
        SW_SHOWMAXIMIZED, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SendMessageW, SetPropW, SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT,
        WM_NCACTIVATE, WM_SETTINGCHANGE, WPF_RESTORETOMAXIMIZED, WindowFromPoint,
    };
    use windows_sys::core::BOOL;

    const SUBCLASS: usize = 1;
    static MAIN: AtomicIsize = AtomicIsize::new(0);
    /// On windows that were prepared.
    const KNOWN: *const u16 = windows_sys::w!("viewer-prepared");

    /// Call when a window was made, best before it is shown. egui sets the theme only once, and
    /// after the window is on the screen. Windows leaves the place of a window to itself but not
    /// its size, so that a large one would reach out of the screen.
    pub fn prepare_new_windows() {
        for window in windows() {
            // GetWindowSubclass would tell it too, but the usual version of its library does not
            // export it by name.
            // SAFETY: a name that ends with 0, and a value that is no pointer to anything.
            let known = unsafe {
                let known = !GetPropW(window, KNOWN).is_null();
                SetPropW(window, KNOWN, std::ptr::without_provenance_mut(1));
                known
            };
            if !known {
                fit(window);
            }
            // SAFETY: a window of this thread. The procedure is a function of this program and
            // needs no data. Doing it again for the same window changes nothing.
            unsafe { SetWindowSubclass(window, Some(procedure), SUBCLASS, 0) };
            paint(window, true);
        }
    }

    /// The only one of the program while it starts. Without a size are those of winit itself.
    pub fn main_window() -> Option<HWND> {
        let found = windows().into_iter().find(|window| {
            let mut bounds = RECT::default();
            // SAFETY: the pointer is that of `bounds`.
            unsafe { GetWindowRect(*window, &raw mut bounds) != 0 && is_large(&bounds) }
        });
        MAIN.store(found.map_or(0, |w| w as isize), Relaxed);
        found
    }

    /// Of windows that Windows shows for the program, from any thread. Nothing when it is not
    /// known or gone.
    pub fn owner() -> HWND {
        MAIN.load(Relaxed) as HWND
    }

    /// From the coordinates of a [`WINDOWPLACEMENT`] to those of the desktop.
    fn offset(monitor: &MONITORINFO) -> [i32; 4] {
        let x = monitor.rcWork.left - monitor.rcMonitor.left;
        let y = monitor.rcWork.top - monitor.rcMonitor.top;
        [x, y, x, y]
    }

    /// Where a window is now, also while it is minimised.
    pub fn place(window: HWND) -> Option<Place> {
        let (monitor, placement) = (monitor(window)?, placement(window)?);
        // SAFETY: plain system calls, with a pointer to what lives here.
        unsafe {
            let (small, full) = (IsIconic(window) != 0, IsZoomed(window) != 0);
            let mut bounds = RECT::default();
            let normal = if small || full {
                let (normal, offset) = (array(placement.rcNormalPosition), offset(&monitor));
                [0, 1, 2, 3].map(|i| normal[i] + offset[i])
            } else if GetWindowRect(window, &raw mut bounds) != 0 {
                array(bounds)
            } else {
                return None;
            };
            Some(Place {
                normal,
                dpi: GetDpiForWindow(window),
                maximised: full || (small && placement.flags & WPF_RESTORETOMAXIMIZED != 0),
            })
        }
    }

    /// Puts a window that is not shown yet to where it was, if that is still on a screen.
    pub fn put(window: HWND, place: &Place) {
        let [left, top, right, bottom] = place.normal;
        let wanted = RECT {
            left,
            top,
            right,
            bottom,
        };
        // SAFETY: plain system calls, with pointers to what lives here.
        unsafe {
            let handle = MonitorFromRect(&raw const wanted, MONITOR_DEFAULTTONULL);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (mut dpi, mut same) = (0, 0);
            let there = !handle.is_null()
                && GetMonitorInfoW(handle, &raw mut info) != 0
                && GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut same) == 0;
            let monitor = there.then_some(Monitor {
                work: array(info.rcWork),
                dpi,
            });
            let Some(new) = place.on(monitor) else {
                return;
            };
            if IsZoomed(window) != 0 {
                let Some(mut placement) = placement(window) else {
                    return;
                };
                let offset = offset(&info);
                let [left, top, right, bottom] = [0, 1, 2, 3].map(|i| new[i] - offset[i]);
                placement.rcNormalPosition = RECT {
                    left,
                    top,
                    right,
                    bottom,
                };
                placement.showCmd = SW_SHOWMAXIMIZED as u32;
                let visible = IsWindowVisible(window) != 0;
                SetWindowPlacement(window, &raw const placement);
                if !visible {
                    ShowWindow(window, SW_HIDE);
                }
                return;
            }
            let [left, top, right, bottom] = new;
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            // Twice, as a monitor with another scale changes the size of what comes to it.
            for _ in 0..2 {
                let (w, h) = (right - left, bottom - top);
                SetWindowPos(window, null_mut(), left, top, w, h, flags);
            }
        }
    }

    /// The part of the monitor without the taskbar, and all of it.
    fn monitor(window: HWND) -> Option<MONITORINFO> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the pointer is that of `info`, which knows its size.
        let known = unsafe {
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &raw mut info)
        };
        (known != 0).then_some(info)
    }

    fn array(r: RECT) -> [i32; 4] {
        [r.left, r.top, r.right, r.bottom]
    }

    fn placement(window: HWND) -> Option<WINDOWPLACEMENT> {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: the pointer is that of `placement`, which knows its size.
        let known = unsafe { GetWindowPlacement(window, &raw mut placement) };
        (known != 0).then_some(placement)
    }

    /// Moves and shrinks a window until the taskbar covers nothing of it. One that fills the
    /// screen gets such a place for later.
    fn fit(window: HWND) {
        let (Some(monitor), Some(mut placement)) = (monitor(window), placement(window)) else {
            return;
        };
        // SAFETY: plain system calls, with pointers to what lives here.
        unsafe {
            if IsZoomed(window) != 0 {
                // These places count from the corner of the work area.
                let [left, top, right, bottom] = array(monitor.rcWork);
                let [x, y] = [monitor.rcMonitor.left, monitor.rcMonitor.top];
                let area = [x, y, x + right - left, y + bottom - top];
                let old = array(placement.rcNormalPosition);
                let new = fitted(old, area);
                if new != old {
                    let [left, top, right, bottom] = new;
                    placement.rcNormalPosition = RECT {
                        left,
                        top,
                        right,
                        bottom,
                    };
                    let visible = IsWindowVisible(window) != 0;
                    SetWindowPlacement(window, &raw const placement);
                    if !visible {
                        ShowWindow(window, SW_HIDE);
                    }
                }
                return;
            }
            let mut bounds = RECT::default();
            // winit has a window without a size.
            if GetWindowRect(window, &raw mut bounds) == 0 || !is_large(&bounds) {
                return;
            }
            let old = array(bounds);
            let new = fitted(old, array(monitor.rcWork));
            if new != old {
                let [left, top, right, bottom] = new;
                let (w, h) = (right - left, bottom - top);
                let flags = SWP_NOACTIVATE | SWP_NOZORDER;
                SetWindowPos(window, null_mut(), left, top, w, h, flags);
            }
        }
    }

    fn is_large(r: &RECT) -> bool {
        r.right - r.left > 100 && r.bottom - r.top > 100
    }

    /// Whether all windows on the screen are clear of the taskbar and of the edges.
    pub fn check_places() -> Result<(), String> {
        for (window, bounds) in shown() {
            let area = monitor(window).ok_or("a window is on no monitor")?.rcWork;
            let bounds = array(bounds);
            if fitted(bounds, array(area)) != bounds {
                let area = array(area);
                return Err(format!("a window is at {bounds:?}, outside of {area:?}"));
            }
        }
        Ok(())
    }

    /// winit gives a title bar the colours of the system again whenever a setting of Windows
    /// changes, for example the scale of the screen, and does nothing else with this message.
    /// So it does not get it: windows that are not active would keep the wrong colour.
    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        w: WPARAM,
        l: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        if message == WM_SETTINGCHANGE {
            // SAFETY: passes on what Windows gave.
            let result = unsafe { DefWindowProcW(window, message, w, l) };
            paint(window, true);
            return result;
        }
        // SAFETY: as above.
        unsafe { DefSubclassProc(window, message, w, l) }
    }

    /// Dark, or as Windows is set for programs that say nothing.
    fn paint(window: HWND, dark: bool) {
        let color = |c: Color32| u32::from_le_bytes([c.r(), c.g(), c.b(), 0]);
        let colors = if dark {
            [color(theme::PANEL), color(theme::TEXT)]
        } else {
            [DWMWA_COLOR_DEFAULT; 2]
        };
        // The colours exist since Windows 11. Before that, the first one has to do.
        for (attribute, value) in [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark)),
            (DWMWA_CAPTION_COLOR, colors[0]),
            (DWMWA_TEXT_COLOR, colors[1]),
        ] {
            // SAFETY: the pointer and the size are those of `value`. All three take 4 bytes.
            unsafe {
                DwmSetWindowAttribute(
                    window,
                    attribute as u32,
                    (&raw const value).cast(),
                    size_of::<u32>() as u32,
                );
            }
        }
        // Windows leaves a title bar as it is drawn until something happens to its frame.
        // SAFETY: plain system calls without pointers, for a window of this thread.
        unsafe {
            if IsWindowVisible(window) != 0 {
                let active = GetForegroundWindow() == window;
                SendMessageW(window, WM_NCACTIVATE, usize::from(!active), 0);
                SendMessageW(window, WM_NCACTIVATE, usize::from(active), 0);
                let only_frame =
                    SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
                SetWindowPos(window, null_mut(), 0, 0, 0, 0, only_frame);
            }
        }
    }

    /// Title bars as they are without this module.
    pub fn undo_titles() {
        for window in shown() {
            paint(window.0, false);
        }
    }

    /// As Windows does after a change of its settings, for these windows only.
    pub fn announce_settings() {
        for window in shown() {
            // SAFETY: the message may come without a text.
            unsafe { SendMessageW(window.0, WM_SETTINGCHANGE, 0, 0) };
        }
    }

    /// A title bar as it is on the screen.
    #[derive(Debug)]
    pub struct Title {
        /// From 0 to 255. None when another window covers the bar.
        pub brightness: Option<f32>,
        pub active: bool,
    }

    pub fn titles() -> Result<Vec<Title>, String> {
        let mut titles = Vec::new();
        for (window, bounds) in shown() {
            // Between the title and the buttons, below the border.
            let x = i32::midpoint(bounds.left, bounds.right);
            let area = RECT {
                left: x,
                top: bounds.top + 6,
                right: x + 8,
                bottom: bounds.top + 10,
            };
            let point = POINT { x, y: area.top };
            // SAFETY: plain system calls without pointers.
            let (active, covered) = unsafe {
                let on_top = GetAncestor(WindowFromPoint(point), GA_ROOT);
                (GetForegroundWindow() == window, on_top != window)
            };
            let mut title = Title {
                brightness: None,
                active,
            };
            if !covered {
                let picture = copy(area)?;
                let sum: f32 = picture.pixels().iter().map(brightness).sum();
                title.brightness = Some(sum / picture.pixels().len() as f32);
            }
            titles.push(title);
        }
        Ok(titles)
    }

    fn brightness(c: &Color32) -> f32 {
        (f32::from(c.r()) + f32::from(c.g()) + f32::from(c.b())) / 3.0
    }

    /// The part of the screen that these windows need, not more, because other programs may
    /// show what is nobody's business.
    pub fn picture() -> Result<ColorImage, String> {
        // SAFETY: plain system calls without pointers.
        let screen = unsafe {
            let [left, top] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN].map(|i| GetSystemMetrics(i));
            let [w, h] = [SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|i| GetSystemMetrics(i));
            RECT {
                left,
                top,
                right: left + w,
                bottom: top + h,
            }
        };
        let all = shown().into_iter().map(|w| w.1).reduce(|a, b| RECT {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        });
        let all = all.ok_or("no window is on the screen")?;
        let area = RECT {
            left: all.left.max(screen.left),
            top: all.top.max(screen.top),
            right: all.right.min(screen.right),
            bottom: all.bottom.min(screen.bottom),
        };
        let picture = copy(area)?;
        let first = picture.pixels().first();
        if picture.pixels().iter().all(|p| Some(p) == first) {
            return Err("Windows gave a picture of one colour only".into());
        }
        Ok(picture)
    }

    /// With their bounds in pixels of the screen, without the shadow.
    fn shown() -> Vec<(HWND, RECT)> {
        let mut shown = Vec::new();
        for window in windows() {
            let mut bounds = RECT::default();
            // SAFETY: the pointer and the size are those of `bounds`.
            let status = unsafe {
                if IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
                    continue;
                }
                DwmGetWindowAttribute(
                    window,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&raw mut bounds).cast(),
                    size_of::<RECT>() as u32,
                )
            };
            if status == 0 && is_large(&bounds) {
                shown.push((window, bounds));
            }
        }
        shown
    }

    fn windows() -> Vec<HWND> {
        unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
            // SAFETY: the list below, which nobody else uses during the call.
            unsafe { (*(list as *mut Vec<HWND>)).push(window) };
            1
        }
        let mut list: Vec<HWND> = Vec::new();
        // SAFETY: `add` runs only during this call, and `list` is alive for longer.
        unsafe {
            EnumThreadWindows(GetCurrentThreadId(), Some(add), (&raw mut list) as LPARAM);
        }
        list
    }

    fn copy(area: RECT) -> Result<ColorImage, String> {
        let [w, h] = [area.right - area.left, area.bottom - area.top];
        if w <= 0 || h <= 0 {
            return Err("the windows are outside of the screen".into());
        }
        let mut bytes = vec![0_u8; w as usize * h as usize * 4];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // The first row is the upper one.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `bytes` has room for all rows with 4 bytes per pixel, which need no padding.
        // Everything made here is given back, and the bitmap is not selected when it is read.
        let result = unsafe {
            let screen = GetDC(null_mut());
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(memory, bitmap);
            let copied = BitBlt(memory, 0, 0, w, h, screen, area.left, area.top, SRCCOPY);
            let copied = if copied == 0 {
                Err(format!(
                    "copying from the screen: {}",
                    Error::last_os_error()
                ))
            } else {
                Ok(())
            };
            SelectObject(memory, old);
            let rows = GetDIBits(
                memory,
                bitmap,
                0,
                h as u32,
                bytes.as_mut_ptr().cast(),
                &raw mut info,
                DIB_RGB_COLORS,
            );
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            copied.and(if rows == h {
                Ok(())
            } else {
                Err(format!("reading the picture gave {rows} of {h} rows"))
            })
        };
        result?;
        let pixel = |p: &[u8; 4]| Color32::from_rgb(p[2], p[1], p[0]);
        let pixels = bytes.as_chunks::<4>().0.iter().map(pixel).collect();
        Ok(ColorImage::new([w as usize, h as usize], pixels))
    }
}
