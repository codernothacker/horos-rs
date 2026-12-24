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
    let failed =
        |e: windows::core::Error| format!("Windows cannot show this PDF ({:08X}).", e.code().0);
    let (png, pages) = render(pdf, page, width).map_err(failed)?;
    let picture = decode(&png).ok_or("The picture of the page cannot be read.")?;
    Ok(Drawn {
        page,
        pages,
        picture,
    })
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn what_is_no_pdf_is_an_error() {
        assert!(draw(b"%PDF-1.4 nothing %%EOF", 0, 400).is_err());
        assert!(draw(b"", 0, 400).is_err());
    }
}
