//! A PDF whose pages are images, written while they are drawn.

use crate::{Result, Surface};
use flate2::{Compression, write::ZlibEncoder};
use std::io::{self, Write};

/// Counts what goes through, for the table at the end of the file.
struct Counted<W> {
    to: W,
    bytes: u64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.to.write(data)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

enum Out<W: Write> {
    Between(Counted<W>),
    /// A page is open: its compressed dots.
    Page(ZlibEncoder<Counted<W>>),
    /// After an error.
    Broken,
}

/// Holds one row in memory. It asks programs to print without changing the size.
pub struct PdfWriter<W: Write> {
    out: Out<W>,
    /// Where each object begins. The first two are the catalogue and the list of pages.
    objects: Vec<u64>,
    pages: Vec<usize>,
    /// Bytes in a row, and where the dots of the open page begin.
    line: usize,
    start: u64,
    filtered: Vec<u8>,
}

fn broken() -> io::Error {
    io::Error::other("calls in the wrong order")
}

impl<W: Write> PdfWriter<W> {
    pub fn new(to: W) -> Result<Self> {
        let mut out = Counted { to, bytes: 0 };
        out.write_all(b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n")?;
        Ok(Self {
            out: Out::Between(out),
            objects: vec![0; 2],
            pages: Vec::new(),
            line: 0,
            start: 0,
            filtered: Vec::new(),
        })
    }

    /// Begins an object and returns its number.
    fn object(objects: &mut Vec<u64>, out: &mut Counted<W>) -> io::Result<usize> {
        objects.push(out.bytes);
        writeln!(out, "{} 0 obj", objects.len())?;
        Ok(objects.len())
    }

    /// The surface must be the whole sheet.
    pub fn begin_page(&mut self, surface: &Surface) -> Result<()> {
        let Out::Between(mut out) = std::mem::replace(&mut self.out, Out::Broken) else {
            return Err(broken().into());
        };
        let [w, h] = surface.size;
        // From dots, not from the paper, so that a millimetre stays one.
        let points: [f64; 2] =
            std::array::from_fn(|i| f64::from(surface.size[i]) * 72.0 / surface.dpi[i]);
        let [x, y] = points;
        let drawing = format!("q {x:.5} 0 0 {y:.5} 0 0 cm /I Do Q");
        let content = Self::object(&mut self.objects, &mut out)?;
        let length = drawing.len();
        write!(
            out,
            "<< /Length {length} >>\nstream\n{drawing}\nendstream\nendobj\n"
        )?;
        let page = Self::object(&mut self.objects, &mut out)?;
        let image = page + 1;
        write!(
            out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {x:.5} {y:.5}] \
             /Resources << /XObject << /I {image} 0 R >> >> /Contents {content} 0 R >>\nendobj\n"
        )?;
        self.pages.push(page);
        Self::object(&mut self.objects, &mut out)?;
        write!(
            out,
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 3 \
             /BitsPerComponent 8 /Columns {w} >> /Length {} 0 R >>\nstream\n",
            image + 1
        )?;
        self.start = out.bytes;
        self.line = w as usize * 3;
        self.out = Out::Page(ZlibEncoder::new(out, Compression::fast()));
        Ok(())
    }

    /// The next rows from the top.
    pub fn band(&mut self, rgb: &[u8]) -> Result<()> {
        let Out::Page(out) = &mut self.out else {
            return Err(broken().into());
        };
        for row in rgb.chunks_exact(self.line) {
            // Differences to the dot on the left, filter 1 of PNG.
            self.filtered.clear();
            self.filtered.push(1);
            self.filtered.extend_from_slice(&row[..3]);
            let differences = row[3..]
                .iter()
                .zip(row)
                .map(|(v, left)| v.wrapping_sub(*left));
            self.filtered.extend(differences);
            out.write_all(&self.filtered)?;
        }
        Ok(())
    }

    pub fn end_page(&mut self) -> Result<()> {
        let Out::Page(out) = std::mem::replace(&mut self.out, Out::Broken) else {
            return Err(broken().into());
        };
        let mut out = out.finish()?;
        let length = out.bytes - self.start;
        out.write_all(b"\nendstream\nendobj\n")?;
        Self::object(&mut self.objects, &mut out)?;
        write!(out, "{length}\nendobj\n")?;
        self.out = Out::Between(out);
        Ok(())
    }

    /// Without it the file is no PDF.
    pub fn finish(mut self) -> Result<W> {
        let Out::Between(mut out) = self.out else {
            return Err(broken().into());
        };
        self.objects[0] = out.bytes;
        out.write_all(
            b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R \
              /ViewerPreferences << /PrintScaling /None >> >>\nendobj\n",
        )?;
        self.objects[1] = out.bytes;
        let pages: Vec<String> = self.pages.iter().map(|p| format!("{p} 0 R")).collect();
        let (list, count) = (pages.join(" "), pages.len());
        write!(
            out,
            "2 0 obj\n<< /Type /Pages /Kids [{list}] /Count {count} >>\nendobj\n"
        )?;
        let table = out.bytes;
        let size = self.objects.len() + 1;
        write!(out, "xref\n0 {size}\n0000000000 65535 f \n")?;
        for at in &self.objects {
            // Each line has 20 bytes.
            writeln!(out, "{at:010} 00000 n ")?;
        }
        write!(
            out,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n"
        )?;
        out.flush()?;
        Ok(out.to)
    }
}
