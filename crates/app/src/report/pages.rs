//! Pages of a PDF as pictures. Windows can draw them.

use eframe::egui::ColorImage;

pub struct Drawn {
    pub page: usize,
    pub pages: usize,
    pub picture: ColorImage,
}

#[cfg(not(windows))]
pub fn draw(_: &[u8], _: usize, _: u32) -> Result<Drawn, String> {
    Err("The pages can be shown here only on Windows.".into())
}

/// Not on the UI thread. `width` is in dots.
#[cfg(windows)]
pub fn draw(pdf: &[u8], page: usize, width: u32) -> Result<Drawn, String> {
    let failed = "Windows cannot show this PDF.";
    let out = child::ask(pdf, page, width).ok_or(failed)?;
    let (pages, png) = out.split_first_chunk().ok_or(failed)?;
    let picture = decode(png).ok_or(failed)?;
    Ok(Drawn {
        page,
        pages: u32::from_le_bytes(*pages) as usize,
        picture,
    })
}

/// Draws a page if this program was started for that, and ends.
pub fn if_child() {
    #[cfg(windows)]
    child::run();
}

/// Another start of this program draws the page. A PDF can come from anywhere, so whatever it
/// does to the part of Windows that reads it, the viewer goes on. That part also makes the
/// end of a program fail that has used it.
#[cfg(windows)]
mod child {
    use std::io::{Read, Write};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

    const FLAG: &str = "--draw-page";
    const LIMIT: Duration = Duration::from_secs(60);
    /// Of what comes back.
    const MOST: u64 = 256 << 20;

    pub fn ask(pdf: &[u8], page: usize, width: u32) -> Option<Vec<u8>> {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut child = Command::new(std::env::current_exe().ok()?)
            .args([FLAG, &page.to_string(), &width.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let mut out = Vec::new();
        let ended = std::thread::scope(|scope| {
            // It may end before it has read everything.
            scope.spawn(move || stdin.map(|mut to| to.write_all(pdf)));
            scope.spawn(|| stdout.map(|from| from.take(MOST).read_to_end(&mut out)));
            let started = Instant::now();
            let ended = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Ok(None) if started.elapsed() < LIMIT => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    _ => break false,
                }
            };
            // The pipes close with it, so both threads end.
            let _ = child.kill();
            let _ = child.wait();
            ended
        });
        ended.then_some(out)
    }

    pub fn run() {
        let mut args = std::env::args().skip(1);
        if args.next().as_deref() != Some(FLAG) {
            return;
        }
        let mut number = || args.next()?.parse().ok();
        let done = number().zip(number()).and_then(|(page, width)| {
            let mut pdf = Vec::new();
            std::io::stdin().read_to_end(&mut pdf).ok()?;
            let (png, pages) = super::render(&pdf, page as usize, width).ok()?;
            let mut out = std::io::stdout().lock();
            out.write_all(&u32::try_from(pages).ok()?.to_le_bytes())
                .ok()?;
            out.write_all(&png).ok()?;
            out.flush().ok()
        });
        // Without the end of the libraries, which fails.
        // SAFETY: it is this process, and nothing is left to be written.
        unsafe { TerminateProcess(GetCurrentProcess(), done.is_none().into()) };
    }
}

#[cfg(windows)]
fn render(pdf: &[u8], page: usize, width: u32) -> windows::core::Result<(Vec<u8>, usize)> {
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(pdf)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    let document = PdfDocument::LoadFromStreamAsync(&stream)?.join()?;
    let pages = document.PageCount()? as usize;
    let page = document.GetPage(page as u32)?;
    let options = PdfPageRenderOptions::new()?;
    // A page can be very narrow, and the picture must not become endless.
    let size = page.Size()?;
    let most = width as f32 * 3.0;
    if size.Height / size.Width.max(0.1) * width as f32 > most {
        options.SetDestinationHeight(most as u32)?;
    } else {
        options.SetDestinationWidth(width)?;
    }
    options.SetIsIgnoringHighContrast(true)?;
    let out = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&out, &options)?
        .join()?;
    let size = u32::try_from(out.Size()?).unwrap_or(u32::MAX);
    let reader = DataReader::CreateDataReader(&out.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut png = vec![0; size as usize];
    reader.ReadBytes(&mut png)?;
    Ok((png, pages))
}

#[cfg(windows)]
fn decode(png: &[u8]) -> Option<ColorImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut bytes).ok()?;
    let bytes = &bytes[..info.buffer_size()];
    let size = [info.width as usize, info.height as usize];
    match info.color_type {
        png::ColorType::Rgb => Some(ColorImage::from_rgb(size, bytes)),
        png::ColorType::Rgba => Some(ColorImage::from_rgba_unmultiplied(size, bytes)),
        png::ColorType::Grayscale => Some(ColorImage::from_gray(size, bytes)),
        _ => None,
    }
}
