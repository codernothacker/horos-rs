//! What eframe leaves to the program on Windows: title bars that stay dark, and pictures of
//! the windows as they are on the screen, with their title bars. All of it is for the windows
//! of the calling thread, which has to be the one that made them.

#[cfg(windows)]
pub use windows::{announce_settings, keep_titles_dark, picture, titles};

#[cfg(not(windows))]
pub fn keep_titles_dark() {}

#[cfg(windows)]
mod windows {
    use eframe::egui::{Color32, ColorImage};
    use std::io::Error;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmGetWindowAttribute,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GA_ROOT, GetAncestor, GetForegroundWindow, GetSystemMetrics, IsIconic,
        IsWindowVisible, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SendMessageW, WM_NCACTIVATE, WM_SETTINGCHANGE, WindowFromPoint,
    };
    use windows_sys::core::BOOL;

    const SUBCLASS: usize = 1;

    /// Call when a window was made, best before it is shown. winit gives a title bar the
    /// colours of the system again whenever a setting of Windows changes, for example the
    /// scale of the screen, and tells nobody. egui sets the theme only once, and after the
    /// window is on the screen.
    pub fn keep_titles_dark() {
        for window in windows() {
            // SAFETY: a window of this thread. The procedure is a function of this program and
            // needs no data. Doing it again for the same window changes nothing.
            unsafe { SetWindowSubclass(window, Some(procedure), SUBCLASS, 0) };
            darken(window);
        }
    }

    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        w: WPARAM,
        l: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        // SAFETY: passes on what Windows gave.
        let result = unsafe { DefSubclassProc(window, message, w, l) };
        if message == WM_SETTINGCHANGE {
            darken(window);
        }
        result
    }

    fn darken(window: HWND) {
        let dark: BOOL = 1;
        // SAFETY: the pointer and the size are those of `dark`.
        unsafe {
            DwmSetWindowAttribute(
                window,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&raw const dark).cast(),
                size_of::<BOOL>() as u32,
            );
            // Without a change of the activation, Windows leaves a title bar as it is drawn.
            if IsWindowVisible(window) != 0 {
                let active = GetForegroundWindow() == window;
                SendMessageW(window, WM_NCACTIVATE, usize::from(!active), 0);
                SendMessageW(window, WM_NCACTIVATE, usize::from(active), 0);
            }
        }
    }

    /// As Windows does after a change of its settings, for these windows only.
    pub fn announce_settings() {
        for window in shown() {
            // SAFETY: the message may come without a text.
            unsafe { SendMessageW(window.0, WM_SETTINGCHANGE, 0, 0) };
        }
    }

    /// Brightness from 0 to 255 of the title bars that no other window covers.
    pub fn titles() -> Result<Vec<f32>, String> {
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
            let covered = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) } != window;
            if !covered {
                let picture = copy(area)?;
                let sum: f32 = picture.pixels().iter().map(brightness).sum();
                titles.push(sum / picture.pixels().len() as f32);
            }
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
            // winit has one without a size.
            if status == 0 && bounds.right - bounds.left > 100 && bounds.bottom - bounds.top > 100 {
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
