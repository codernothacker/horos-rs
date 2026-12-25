//! The printers of Windows: the dialog of the system, what the driver says about the paper, and
//! rows of dots for it. Nothing is decided here.

use super::printer::{Note, Output, PerSheet, Printer, Printing, per_sheet};
use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use viewer_film::{Band, Error, Paper, Rect, Result, Surface};
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateDCW, DEVMODEW, DIB_RGB_COLORS, DM_IN_BUFFER,
    DM_ORIENTATION, DM_OUT_BUFFER, DM_SCALE, DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DeleteDC,
    GetDeviceCaps, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX,
    PHYSICALOFFSETY, PHYSICALWIDTH, RASTERCAPS, RC_STRETCHDIB, SRCCOPY, StretchDIBits, VERTRES,
};
use windows_sys::Win32::Graphics::Printing::PrintTicket::{
    PTCloseProvider, PTConvertDevModeToPrintTicket, PTOpenProvider, kPTJobScope,
};
use windows_sys::Win32::Graphics::Printing::{
    ClosePrinter, DocumentPropertiesW, GetDefaultPrinterW, OpenPrinterW, PRINTER_HANDLE,
};
use windows_sys::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows_sys::Win32::System::Com::StructuredStorage::{
    CreateStreamOnHGlobal, GetHGlobalFromStream,
};
use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, DEVNAMES, PD_HIDEPRINTTOFILE, PD_NOPAGENUMS, PD_NOSELECTION,
    PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows_sys::core::IUnknown_Vtbl;

/// Finer printers get larger dots: nobody sees the difference, and a page needs four times the
/// time and room at twice the resolution.
const MOST_DPI: f64 = 720.0;
/// `IDOK` of the calls of a driver.
const OK: i32 = 1;

pub struct Windows;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Up to the zero.
fn narrow(text: &[u16]) -> String {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// The settings of a driver begin with a [`DEVMODEW`] and go on with something of its own, so
/// they are kept as they are, on addresses for the largest numbers in them.
fn settings(setup: &[u64]) -> Option<&DEVMODEW> {
    let fits = size_of_val(setup) >= size_of::<DEVMODEW>();
    // SAFETY: large enough and aligned, and any bytes make a DEVMODEW.
    fits.then(|| unsafe { &*setup.as_ptr().cast::<DEVMODEW>() })
}

fn settings_mut(setup: &mut [u64]) -> Option<&mut DEVMODEW> {
    let fits = size_of_val(setup) >= size_of::<DEVMODEW>();
    // SAFETY: as above, and nobody else has it.
    fits.then(|| unsafe { &mut *setup.as_mut_ptr().cast::<DEVMODEW>() })
}

struct Opened(PRINTER_HANDLE);

impl Opened {
    fn new(name: &str) -> Result<Self, String> {
        let name = wide(name);
        let mut handle = PRINTER_HANDLE::default();
        // SAFETY: the name ends with a zero.
        let done = unsafe { OpenPrinterW(name.as_ptr(), &mut handle, null()) };
        match done {
            0 => Err(format!(
                "The printer does not answer: {}",
                io::Error::last_os_error()
            )),
            _ => Ok(Self(handle)),
        }
    }

    /// The settings that the driver makes of `setup`, or its usual ones.
    fn setup(&self, name: &str, setup: Option<&[u64]>) -> Result<Vec<u64>, String> {
        let name = wide(name);
        let refused = || "The driver of the printer refuses its settings.".to_owned();
        // SAFETY: with no buffers it only tells the size.
        let bytes = unsafe {
            DocumentPropertiesW(null_mut(), self.0, name.as_ptr(), null_mut(), null(), 0)
        };
        let bytes = usize::try_from(bytes).map_err(|_| refused())?;
        let bytes = bytes.max(size_of::<DEVMODEW>());
        let mut out = vec![0_u64; bytes.div_ceil(8)];
        let (from, mode) = match setup {
            Some(setup) => (setup.as_ptr().cast(), DM_IN_BUFFER | DM_OUT_BUFFER),
            None => (null(), DM_OUT_BUFFER),
        };
        // SAFETY: `out` has the size that the driver wants, and `from` came from a driver.
        let done = unsafe {
            DocumentPropertiesW(
                null_mut(),
                self.0,
                name.as_ptr(),
                out.as_mut_ptr().cast(),
                from,
                mode,
            )
        };
        (done == OK).then_some(out).ok_or_else(refused)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: opened by `new`.
        unsafe { ClosePrinter(self.0) };
    }
}

/// A page of a printer to draw on.
struct Dc(HDC);

impl Dc {
    fn new(name: &str, setup: &[u64]) -> Result<Self, String> {
        let (driver, name) = (wide("WINSPOOL"), wide(name));
        let setup = settings(setup).map_or(null(), |_| setup.as_ptr().cast());
        // SAFETY: both end with a zero, and the settings came from the driver.
        let dc = unsafe { CreateDCW(driver.as_ptr(), name.as_ptr(), null(), setup) };
        if dc.is_null() {
            let why = io::Error::last_os_error();
            return Err(format!("The printer does not answer: {why}"));
        }
        let dc = Self(dc);
        if dc.number(RASTERCAPS) & RC_STRETCHDIB as i32 == 0 {
            return Err("This printer cannot print images.".into());
        }
        Ok(dc)
    }

    fn number(&self, of: u32) -> i32 {
        // SAFETY: the handle is open.
        unsafe { GetDeviceCaps(self.0, of as i32) }
    }

    /// The paper, its dots, and how many dots of the printer make one of them.
    fn paper(&self) -> Result<(Paper, Surface, [u32; 2]), String> {
        let pair = |x, y| [self.number(x), self.number(y)].map(f64::from);
        let real = pair(LOGPIXELSX, LOGPIXELSY);
        let reach = pair(HORZRES, VERTRES);
        if real.iter().chain(&reach).any(|v| *v < 1.0) {
            return Err("The printer does not say how large its paper is.".into());
        }
        let mm = |dots: [f64; 2]| [dots[0] / real[0] * 25.4, dots[1] / real[1] * 25.4];
        let origin = mm(pair(PHYSICALOFFSETX, PHYSICALOFFSETY));
        let [width, height] = mm(reach);
        let coarse = real.map(|dpi| (dpi / MOST_DPI).ceil().max(1.0));
        let surface = Surface {
            origin,
            dpi: [real[0] / coarse[0], real[1] / coarse[1]],
            size: std::array::from_fn(|i| (reach[i] / coarse[i]).ceil() as u32),
        };
        let paper = Paper {
            size: mm(pair(PHYSICALWIDTH, PHYSICALHEIGHT)),
            printable: Rect {
                x: origin[0],
                y: origin[1],
                width,
                height,
            },
        };
        Ok((paper, surface, coarse.map(|n| n as u32)))
    }
}

impl Drop for Dc {
    fn drop(&mut self) {
        // SAFETY: made by `new`.
        unsafe { DeleteDC(self.0) };
    }
}

/// The settings as the print system describes them for all drivers, in XML. None when it does
/// not: some drivers are too old for this.
fn ticket(name: &str, setup: &[u64]) -> Option<String> {
    let mode = settings(setup)?;
    let bytes = usize::from(mode.dmSize) + usize::from(mode.dmDriverExtra);
    let bytes = bytes.min(size_of_val(setup)) as u32;
    let name = wide(name);
    // SAFETY: each thing is used only after the call that makes it has succeeded, and all are
    // given back on this thread. The settings came from the driver, and `bytes` is their size.
    unsafe {
        let started = CoInitializeEx(null(), COINIT_MULTITHREADED as u32) >= 0;
        let mut provider = null_mut();
        let mut text = None;
        if PTOpenProvider(name.as_ptr(), 1, &mut provider) >= 0 {
            let mut stream = null_mut();
            if CreateStreamOnHGlobal(null_mut(), 0, &mut stream) >= 0 {
                let mode = setup.as_ptr().cast();
                let done =
                    PTConvertDevModeToPrintTicket(provider, bytes, mode, kPTJobScope, stream);
                let mut block = null_mut();
                if GetHGlobalFromStream(stream, &mut block) < 0 {
                    block = null_mut();
                }
                // The stream leaves the block to us.
                let calls = *stream.cast::<*const IUnknown_Vtbl>();
                ((*calls).Release)(stream);
                let data = Shared(block).read();
                if done >= 0 {
                    let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_ne_bytes()).collect();
                    text = Some(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
            PTCloseProvider(provider);
        }
        if started {
            CoUninitialize();
        }
        text
    }
}

fn describe(name: String, setup: Vec<u64>) -> Result<Printer, String> {
    let (paper, surface, _) = Dc::new(&name, &setup)?.paper()?;
    // SAFETY: printers use this part of the union, and any bits make a number.
    let scale = |m: &DEVMODEW| (m.dmFields, unsafe { m.Anonymous1.Anonymous1.dmScale });
    let percent = settings(&setup)
        .map(scale)
        .filter(|(fields, scale)| fields & DM_SCALE != 0 && !matches!(scale, 0 | 100))
        .map(|(_, scale)| scale.into());
    let ticket = ticket(&name, &setup);
    Ok(Printer {
        name,
        paper,
        surface,
        percent,
        per_sheet: ticket.map_or(PerSheet::Unknown, |t| per_sheet(&t)),
        setup,
        dicom: None,
    })
}

/// A block of memory that a dialog shares with the program.
struct Shared(HGLOBAL);

impl Shared {
    fn new(data: &[u64]) -> Self {
        // SAFETY: a new block, which is as large as what is copied into it.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, size_of_val(data));
            let at = GlobalLock(block);
            if !at.is_null() {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr().cast::<u8>(),
                    at.cast(),
                    size_of_val(data),
                );
                GlobalUnlock(block);
            }
            Self(block)
        }
    }

    /// A copy, with zeros at the end.
    fn read(&self) -> Vec<u64> {
        if self.0.is_null() {
            return Vec::new();
        }
        // SAFETY: the block is locked while it is read, up to its end.
        unsafe {
            let bytes = GlobalSize(self.0);
            let mut data = vec![0_u64; bytes.div_ceil(8)];
            let at = GlobalLock(self.0);
            if at.is_null() {
                return Vec::new();
            }
            std::ptr::copy_nonoverlapping(at.cast::<u8>(), data.as_mut_ptr().cast(), bytes);
            GlobalUnlock(self.0);
            data
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: whoever made it gave it to us.
            unsafe { GlobalFree(self.0) };
        }
    }
}

/// The name of the chosen printer.
fn device(names: &[u64]) -> Option<String> {
    let bytes = size_of_val(names);
    if bytes < size_of::<DEVNAMES>() {
        return None;
    }
    // SAFETY: large enough and aligned.
    let head = unsafe { &*names.as_ptr().cast::<DEVNAMES>() };
    // SAFETY: the whole block, seen as letters.
    let letters = unsafe { std::slice::from_raw_parts(names.as_ptr().cast::<u16>(), bytes / 2) };
    let name = narrow(letters.get(usize::from(head.wDeviceOffset)..)?);
    (!name.is_empty()).then_some(name)
}

/// The window of this program that is in front.
fn window() -> HWND {
    // SAFETY: only questions.
    unsafe {
        let window = GetForegroundWindow();
        let mut process = 0;
        GetWindowThreadProcessId(window, &mut process);
        match process == GetCurrentProcessId() {
            true => window,
            false => null_mut(),
        }
    }
}

impl Windows {
    pub fn named(name: &str) -> Result<Printer, String> {
        let setup = Opened::new(name)?.setup(name, None)?;
        describe(name.to_owned(), setup)
    }

    /// With a file, the driver writes there instead of asking for one.
    pub fn open_to(printer: &Printer, file: Option<&Path>) -> Result<Box<dyn Output>, String> {
        let dc = Dc::new(&printer.name, &printer.setup)?;
        let (_, surface, coarse) = dc.paper()?;
        // Everybody who may see the queue of the printer can read it.
        let name = wide("Images");
        let file: Option<Vec<u16>> = file.map(|f| f.as_os_str().encode_wide().chain([0]).collect());
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: name.as_ptr(),
            lpszOutput: file.as_ref().map_or(null(), |f| f.as_ptr()),
            lpszDatatype: null(),
            fwType: 0,
        };
        // SAFETY: all texts live longer than the call.
        if unsafe { StartDocW(dc.0, &info) } <= 0 {
            let why = io::Error::last_os_error();
            // A printer that writes files asks for a name now.
            return Err(match why.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                true => "Cancelled.".into(),
                false => format!("The printer does not take the pages: {why}"),
            });
        }
        Ok(Box::new(Job {
            dc,
            surface,
            coarse,
            line: Vec::new(),
            finished: false,
        }))
    }
}

impl Printing for Windows {
    fn usual(&self) -> Result<Option<Printer>, String> {
        let mut name = [0_u16; 1024];
        let mut length = name.len() as u32;
        // SAFETY: the length is that of the buffer.
        if unsafe { GetDefaultPrinterW(name.as_mut_ptr(), &mut length) } == 0 {
            return Ok(None);
        }
        Self::named(&narrow(&name)).map(Some)
    }

    fn choose(&self, now: Option<&Printer>) -> Result<Option<Printer>, String> {
        // The names are found from the settings, which have the name of the printer.
        let mut setup = now.map_or(Shared(null_mut()), |p| Shared::new(&p.setup));
        let mut names = Shared(null_mut());
        let mut dialog = PRINTDLGW {
            lStructSize: size_of::<PRINTDLGW>() as u32,
            hwndOwner: window(),
            hDevMode: setup.0,
            // Copies are left to the driver.
            Flags: PD_NOPAGENUMS
                | PD_NOSELECTION
                | PD_HIDEPRINTTOFILE
                | PD_USEDEVMODECOPIESANDCOLLATE,
            nCopies: 1,
            ..Default::default()
        };
        // SAFETY: all is set as the dialog wants it.
        let done = unsafe { PrintDlgW(&mut dialog) };
        // It may have put others in their place, and freed the old ones.
        setup.0 = dialog.hDevMode;
        names.0 = dialog.hDevNames;
        if done == 0 {
            // SAFETY: asks about the call before.
            return match unsafe { CommDlgExtendedError() } {
                0 => Ok(None),
                code => Err(format!("The dialog for printers does not open ({code}).")),
            };
        }
        let name = device(&names.read()).ok_or("The printer has no name.")?;
        describe(name, setup.read()).map(Some)
    }

    fn turned(&self, printer: &Printer, landscape: bool) -> Result<Printer, String> {
        let mut setup = printer.setup.clone();
        let mode = settings_mut(&mut setup).ok_or("The printer has no settings.")?;
        mode.dmFields |= DM_ORIENTATION;
        mode.Anonymous1.Anonymous1.dmOrientation = match landscape {
            true => DMORIENT_LANDSCAPE as i16,
            false => DMORIENT_PORTRAIT as i16,
        };
        let setup = Opened::new(&printer.name)?.setup(&printer.name, Some(&setup))?;
        describe(printer.name.clone(), setup)
    }

    fn open(&self, printer: &Printer) -> Result<Box<dyn Output>, String> {
        Self::open_to(printer, None)
    }
}

/// Without any dialog, neither for the printer nor for the file. For tests and `--flow`.
pub struct ToFile {
    pub printer: &'static str,
    pub file: std::path::PathBuf,
}

impl Printing for ToFile {
    fn usual(&self) -> Result<Option<Printer>, String> {
        Ok(None)
    }

    fn choose(&self, _: Option<&Printer>) -> Result<Option<Printer>, String> {
        Windows::named(self.printer).map(Some)
    }

    fn turned(&self, printer: &Printer, landscape: bool) -> Result<Printer, String> {
        Windows.turned(printer, landscape)
    }

    fn open(&self, printer: &Printer) -> Result<Box<dyn Output>, String> {
        Windows::open_to(printer, Some(&self.file))
    }
}

struct Job {
    dc: Dc,
    surface: Surface,
    coarse: [u32; 2],
    /// Rows as Windows wants them: blue first, and each filled up to four bytes.
    line: Vec<u8>,
    finished: bool,
}

fn check(result: i32) -> Result<()> {
    if result > 0 {
        return Ok(());
    }
    let why = io::Error::last_os_error();
    if why.raw_os_error() == Some(ERROR_CANCELLED as i32) {
        return Err(Error::Cancelled);
    }
    Err(Error::Output(format!("the printer has stopped: {why}")))
}

impl Output for Job {
    fn surface(&self) -> Surface {
        self.surface
    }

    fn begin_page(&mut self) -> Result<()> {
        // SAFETY: the handle is open and a job has begun.
        check(unsafe { StartPage(self.dc.0) })
    }

    fn band(&mut self, band: &Band) -> Result<()> {
        // The paper is white already.
        if band.rgb.iter().all(|v| *v == 255) {
            return Ok(());
        }
        let width = self.surface.size[0] as usize;
        let row = (width * 3).next_multiple_of(4);
        self.line.clear();
        self.line.resize(row * band.rows as usize, 0);
        let rows = self.line.chunks_exact_mut(row);
        for (to, from) in rows.zip(band.rgb.chunks_exact(width * 3)) {
            let dots = to.as_chunks_mut::<3>().0.iter_mut();
            for (to, [r, g, b]) in dots.zip(from.as_chunks::<3>().0) {
                *to = [*b, *g, *r];
            }
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // From top to bottom.
                biHeight: -(band.rows as i32),
                biPlanes: 1,
                biBitCount: 24,
                ..Default::default()
            },
            ..Default::default()
        };
        let [x, y] = self.coarse.map(|n| n as i32);
        // SAFETY: the buffer has the size that the header tells.
        let done = unsafe {
            StretchDIBits(
                self.dc.0,
                0,
                band.first_row as i32 * y,
                width as i32 * x,
                band.rows as i32 * y,
                0,
                0,
                width as i32,
                band.rows as i32,
                self.line.as_ptr().cast::<c_void>(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        };
        check(done)
    }

    fn end_page(&mut self) -> Result<()> {
        // SAFETY: the page has begun.
        check(unsafe { EndPage(self.dc.0) })
    }

    fn finish(mut self: Box<Self>) -> Result<Vec<Note>> {
        // SAFETY: the job has begun, and all its pages have ended.
        check(unsafe { EndDoc(self.dc.0) })?;
        self.finished = true;
        Ok(Vec::new())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if !self.finished {
            // SAFETY: the job has begun.
            unsafe { AbortDoc(self.dc.0) };
        }
    }
}
