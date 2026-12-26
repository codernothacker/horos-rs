//! Files that are no DICOM files, for the library: JPEG, PNG, TIFF with several pages, PDF and
//! NIfTI. [`Source::open`] says what is in a file, [`Source::preview`] shows an image of it,
//! and [`write`] makes new DICOM files with new UIDs.
//!
//! These files come from strangers. Every size is compared with a limit and with the file
//! before memory is taken for it, and damaged files give an error, never a panic. Who the
//! patient is stands in none of them in a way that could be trusted, so a person has to say it:
//! see [`About`]. No error text holds a part of a file.

mod nifti;
mod object;
mod picture;
#[cfg(test)]
mod tests;
mod tiffs;

use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

pub use nifti::{Grid, Nifti, PlaceFrom, Placed, Scale, Unit};
pub use object::{About, Patient, Study, known, write};
pub use viewer_dicom_core::{RawKind as ValueKind, RawPreview as Preview};

/// Largest TIFF file, which may have many pages. BigTIFF files can be larger, but nobody waits
/// for them.
pub const MAX_TIFF: u64 = 4 << 30;
/// Largest JPEG or PNG file.
pub const MAX_PICTURE_FILE: u64 = 512 << 20;
/// Values of one image: 268 million, as for compressed DICOM images.
pub const MAX_VALUES: u64 = 1 << 28;
/// Images of one file.
pub const MAX_IMAGES: u64 = 50_000;
/// Of all images of a NIfTI file without compression.
pub const MAX_VOLUME: u64 = 16 << 30;
/// Longest side of a preview.
const PREVIEW: usize = 512;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("this is no JPEG, PNG, TIFF, PDF or NIfTI file")]
    Unknown,
    #[error("the file is damaged or not complete")]
    Damaged,
    #[error("this kind of file is not known here: {0}")]
    Unsupported(&'static str),
    #[error("it is too large: {0}")]
    TooLarge(&'static str),
    #[error("the file with the values (.img) is not beside this one (.hdr)")]
    NoValues,
    #[error("the file with the description (.hdr) is not beside this one (.img)")]
    NoHeader,
    #[error(
        "this is an Analyze file. It does not say which side of the patient is which, and \
         programs disagree about it"
    )]
    Analyze,
    #[error("page {0}: {1}")]
    Page(usize, Box<Error>),
    #[error("the position of the images cannot be used: {0}")]
    Place(&'static str),
    #[error("it is a DICOM file already")]
    IsDicom,
    #[error("the file changed while it was read")]
    Changed,
    #[error("cancelled")]
    Cancelled,
    #[error("the file could not be read or written: {}", .0.kind())]
    Io(io::Error),
    #[error("the DICOM file could not be made")]
    Dicom,
    #[error("the name of the patient is missing")]
    NoName,
    #[error("the {0} is no date")]
    Date(&'static str),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::InvalidData
            | io::ErrorKind::InvalidInput => Self::Damaged,
            _ => Self::Io(e),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Tiff,
    Pdf,
    Nifti,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Tiff => "TIFF",
            Self::Pdf => "PDF",
            Self::Nifti => "NIfTI",
        }
    }

    /// By the name of a file, to know whom to ask. What is in it decides later.
    pub fn of_name(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let ends = |all: &[&str]| all.iter().any(|e| name.ends_with(e));
        Some(match () {
            _ if ends(&[".jpg", ".jpeg", ".jpe"]) => Self::Jpeg,
            _ if ends(&[".png"]) => Self::Png,
            _ if ends(&[".tif", ".tiff"]) => Self::Tiff,
            _ if ends(&[".pdf"]) => Self::Pdf,
            _ if ends(&[".nii", ".nii.gz", ".hdr", ".hdr.gz"]) => Self::Nifti,
            _ => return None,
        })
    }

    /// As [`Self::of_name`]. An `.img` can be anything, so there has to be a header beside it.
    pub fn of_file(path: &Path) -> Option<Self> {
        Self::of_name(path).or_else(|| nifti::header_of(path).map(|_| Self::Nifti))
    }

    fn of_start(start: &[u8]) -> Option<Self> {
        Some(match start {
            [0xFF, 0xD8, 0xFF, ..] => Self::Jpeg,
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => Self::Png,
            // The last two are BigTIFF.
            [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => Self::Tiff,
            [b'%', b'P', b'D', b'F', b'-', ..] => Self::Pdf,
            _ => return None,
        })
    }
}

/// Size and time, to see whether somebody writes the file meanwhile.
#[derive(Clone, Debug, PartialEq)]
struct Stamp(u64, Option<SystemTime>);

impl Stamp {
    fn of(about: &Metadata) -> Self {
        Self(about.len(), about.modified().ok())
    }
}

/// Size and kind of an image, before it is decoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Page {
    pub width: u32,
    pub height: u32,
    /// The page of the file, from 0. Small versions of others are left out.
    index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Pictures(Vec<Page>),
    Pdf,
    Nifti(Box<Nifti>),
}

/// A file that can be used.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub path: PathBuf,
    pub kind: Kind,
    pub content: Content,
    /// What a person should know about it.
    pub notes: Vec<String>,
    stamp: Stamp,
}

/// An image with its values, little endian, row by row from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub kind: ValueKind,
    pub bytes: Vec<u8>,
    /// What was done to it: sentences.
    pub changes: Vec<&'static str>,
    /// How much smaller the values were in the file, when something was lost by that.
    pub lossy: Option<f64>,
}

/// Bytes of one value, and values of a pixel.
pub(crate) fn sizes(kind: ValueKind) -> [usize; 2] {
    [kind.sample(), if kind == ValueKind::Rgb8 { 3 } else { 1 }]
}

pub(crate) fn go_on(cancel: &AtomicBool) -> Result<()> {
    match cancel.load(Ordering::Relaxed) {
        true => Err(Error::Cancelled),
        false => Ok(()),
    }
}

/// Decoders of others are made with care, but an error in them must not end the program.
pub(crate) fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    done.unwrap_or(Err(Error::Damaged))
}

impl Source {
    /// Looks into the file. Which kind it is stands in its first bytes, whatever its name is.
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let about = file.metadata()?;
        if !about.is_file() {
            return Err(Error::Unknown);
        }
        let mut start = Vec::new();
        file.by_ref().take(132).read_to_end(&mut start)?;
        drop(file);
        if start.get(128..) == Some(b"DICM") {
            return Err(Error::IsDicom);
        }
        let (mut path, mut stamp) = (path.to_owned(), Stamp::of(&about));
        let mut notes = Vec::new();
        let kind = Kind::of_start(&start).unwrap_or(Kind::Nifti);
        match kind {
            Kind::Tiff if about.len() > MAX_TIFF => {
                return Err(Error::TooLarge("a TIFF file may have 4 GB"));
            }
            Kind::Jpeg | Kind::Png if about.len() > MAX_PICTURE_FILE => {
                return Err(Error::TooLarge("a picture may have 512 MB"));
            }
            _ => {}
        }
        let content = match kind {
            Kind::Jpeg | Kind::Png => {
                let page = guarded(|| picture::size(&path, kind))?;
                Content::Pictures(vec![page])
            }
            Kind::Tiff => {
                let (pages, more) = guarded(|| tiffs::pages(&path))?;
                notes.extend(more);
                Content::Pictures(pages)
            }
            Kind::Pdf => {
                object::read_pdf(&path)?;
                Content::Pdf
            }
            Kind::Nifti => {
                let (header, found) = Nifti::open(&path)?;
                if header != path {
                    stamp = Stamp::of(&std::fs::metadata(&header)?);
                    path = header;
                }
                notes.extend(found.notes());
                Content::Nifti(Box::new(found))
            }
        };
        Ok(Self {
            path,
            kind,
            content,
            notes,
            stamp,
        })
    }

    /// Images that will be made of it. None of a PDF, which stays a document.
    pub fn images(&self) -> u64 {
        match &self.content {
            Content::Pictures(pages) => pages.len() as u64,
            Content::Pdf => 0,
            Content::Nifti(n) => n.images(),
        }
    }

    /// Room for what will be made of it, about.
    pub fn bytes(&self) -> u64 {
        const HEADER: u64 = 4096;
        match &self.content {
            // As colours, although greys need less.
            Content::Pictures(pages) => {
                let one = |p: &Page| u64::from(p.width) * u64::from(p.height) * 3 + HEADER;
                pages.iter().map(one).sum()
            }
            Content::Pdf => self.stamp.0 + HEADER,
            Content::Nifti(n) => n.bytes() + n.images() * HEADER,
        }
    }

    /// Fails when the file is not the one that was opened.
    fn check(&self) -> Result<()> {
        match Stamp::of(&std::fs::metadata(&self.path)?) == self.stamp {
            true => Ok(()),
            false => Err(Error::Changed),
        }
    }

    /// An image from 0, as [`write`] will store it with this place.
    pub fn picture(
        &self,
        image: u64,
        place: Option<PlaceFrom>,
        cancel: &AtomicBool,
    ) -> Result<Picture> {
        let missing = Error::Unsupported("it has no such image");
        match &self.content {
            Content::Pictures(pages) => {
                let page = usize::try_from(image).ok().and_then(|i| pages.get(i));
                let page = page.ok_or(missing)?;
                guarded(|| match self.kind {
                    Kind::Tiff => tiffs::read(&self.path, page.index),
                    _ => picture::read(&self.path, self.kind),
                })
            }
            Content::Nifti(n) if image < n.images() => n.picture(image, place, cancel),
            _ => Err(missing),
        }
    }

    pub fn preview(
        &self,
        image: u64,
        place: Option<PlaceFrom>,
        cancel: &AtomicBool,
    ) -> Result<Preview> {
        Ok(picture::small(&self.picture(image, place, cancel)?))
    }
}
