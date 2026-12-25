//! Where pages go. The printers of the system are behind [`Printing`], so that everything
//! else works with a made-up one and with files. DICOM printers are in [`super::dicom`].

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use viewer_film::{Band, Error, Paper, PdfWriter, Result, Surface};

/// A printer with the paper that is in it, as its driver says.
#[derive(Clone, Debug, PartialEq)]
pub struct Printer {
    pub name: String,
    pub paper: Paper,
    /// All dots that it can reach.
    pub surface: Surface,
    /// The driver changes the size of pages afterwards, in percent.
    pub percent: Option<i32>,
    pub per_sheet: PerSheet,
    /// The settings of the driver, as it wants them back.
    pub setup: Vec<u64>,
    /// It is none of the system, but a DICOM printer.
    pub dicom: Option<super::dicom::Sheet>,
}

/// Pages that the driver puts on one side of a sheet. More than one are smaller than the
/// program made them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerSheet {
    /// The driver does not say it.
    Unknown,
    Known(u32),
}

/// Looks into the settings of a job as the print system of Windows writes them. The number
/// is not in a `DEVMODE`: its `dmNup` only says which program would do it.
#[allow(dead_code)] // Only Windows has such settings.
pub fn per_sheet(ticket: &str) -> PerSheet {
    // <psf:ScoredProperty name="psk:PagesPerSheet"><psf:Value …>4</psf:Value>
    let number = |rest: &str| {
        let property = rest.split("Property>").next()?;
        let value = &property[property.find("Value")?..];
        let value = &value[value.find('>')? + 1..];
        value.split('<').next()?.trim().parse::<u32>().ok()
    };
    let found = ticket.split(":PagesPerSheet\"").skip(1).filter_map(number);
    let booklet = ticket.contains(":Booklet\"").then_some(2);
    let most = found.chain(booklet).filter(|n| *n > 0).max();
    most.map_or(PerSheet::Unknown, PerSheet::Known)
}

/// The printers of a system. All of this may take long, and none of it runs on the UI thread.
#[allow(dead_code)] // Only Windows has one.
pub trait Printing: Send + Sync {
    /// The usual printer, without asking the user.
    fn usual(&self) -> Result<Option<Printer>, String>;

    /// Shows the dialog of the system. None when the user leaves it. Nothing is printed.
    fn choose(&self, now: Option<&Printer>) -> Result<Option<Printer>, String>;

    /// The same printer with the paper in the other direction.
    fn turned(&self, printer: &Printer, landscape: bool) -> Result<Printer, String>;

    /// A new job. Whoever prints with it stays on the same thread.
    fn open(&self, printer: &Printer) -> Result<Box<dyn Output>, String>;
}

/// Takes pages, from top to bottom. What is dropped before [`Output::finish`] is not printed,
/// as far as the printer has not begun with it.
pub trait Output {
    fn surface(&self) -> Surface;
    fn begin_page(&mut self) -> Result<()>;
    fn band(&mut self, band: &Band) -> Result<()>;
    fn end_page(&mut self) -> Result<()>;
    /// Gives what the user has to know about the job.
    fn finish(self: Box<Self>) -> Result<Vec<Note>>;
}

/// About pages that were sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub warns: bool,
    pub text: String,
}

/// Dots per inch in files. As fine as the images of most modalities, and text stays sharp.
const FILE_DPI: f64 = 300.0;

/// A PDF that has its name only when it is complete.
pub struct PdfFile {
    /// None once it is finished.
    pdf: Option<PdfWriter<BufWriter<File>>>,
    surface: Surface,
    unfinished: PathBuf,
    path: PathBuf,
}

impl PdfFile {
    pub fn create(path: &Path, paper: &Paper) -> Result<Self> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // Nobody else writes to it: it must not exist yet.
        let number = std::process::id();
        let unfinished = path.with_file_name(format!("{name}.{number}.part"));
        let file = File::create_new(&unfinished)?;
        let pdf = PdfWriter::new(BufWriter::new(file));
        let mut made = Self {
            pdf: None,
            surface: paper.surface([FILE_DPI; 2]),
            unfinished,
            path: path.to_owned(),
        };
        made.pdf = Some(pdf?);
        Ok(made)
    }

    fn pdf(&mut self) -> Result<&mut PdfWriter<BufWriter<File>>> {
        let gone = || Error::Output("the file is closed".into());
        self.pdf.as_mut().ok_or_else(gone)
    }
}

impl Output for PdfFile {
    fn surface(&self) -> Surface {
        self.surface
    }

    fn begin_page(&mut self) -> Result<()> {
        let surface = self.surface;
        self.pdf()?.begin_page(&surface)
    }

    fn band(&mut self, band: &Band) -> Result<()> {
        self.pdf()?.band(band.rgb)
    }

    fn end_page(&mut self) -> Result<()> {
        self.pdf()?.end_page()
    }

    fn finish(mut self: Box<Self>) -> Result<Vec<Note>> {
        if let Some(pdf) = self.pdf.take() {
            let mut file = pdf.finish()?;
            file.flush()?;
            file.get_ref().sync_all()?;
            drop(file);
            std::fs::rename(&self.unfinished, &self.path)?;
        }
        Ok(Vec::new())
    }
}

impl Drop for PdfFile {
    fn drop(&mut self) {
        // After a rename there is nothing with this name. An open file cannot be removed on
        // Windows.
        drop(self.pdf.take());
        let _ = std::fs::remove_file(&self.unfinished);
    }
}

/// Sizes to choose from without a printer: width and height of an upright sheet, mm.
pub const SIZES: [(&str, [f64; 2]); 6] = [
    ("A4", [210.0, 297.0]),
    ("A3", [297.0, 420.0]),
    ("A5", [148.0, 210.0]),
    ("Letter", [215.9, 279.4]),
    ("Legal", [215.9, 355.6]),
    ("Tabloid", [279.4, 431.8]),
];

/// Of a size by its name, A4 for one that nobody knows.
pub fn sheet(name: &str, landscape: bool) -> Paper {
    let size = SIZES.iter().find(|s| s.0 == name).unwrap_or(&SIZES[0]).1;
    let [width, height] = size;
    Paper::new(if landscape { [height, width] } else { size })
}
