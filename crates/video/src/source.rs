//! Films for the engine.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use viewer_dicom_core::DicomFile;
use viewer_engine::{CancelToken, FrameHeader, FrameSource, LoadError, LoadedFrame};
use viewer_types::{Frame, FrameRef, Pixels, VoiFunction};

use crate::film::{Film, FilmInfo, Limits};
#[cfg(windows)]
use crate::mp4::FilmStream;
use crate::probe::{Codec, Container};
use crate::{Result, VideoError};

/// Films that stay open. Each has a thread and some decoded pictures.
const OPEN_FILMS: usize = 4;
/// The largest picture: level 5.1 of H.264 and HEVC.
const MAX_PIXELS: u64 = 4096 * 2304;

type Opened = Result<Arc<Film>>;

/// Answers for files that hold a film, and passes everything else on.
///
/// A film is only looked for when `inner` could not decode a frame, so other
/// files cost nothing more.
pub struct VideoSource<S> {
    inner: S,
    /// Most recently used last.
    films: Mutex<Vec<(PathBuf, Opened)>>,
}

impl<S: FrameSource> VideoSource<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            films: Mutex::default(),
        }
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }

    /// The film of a file whose frames have been asked for before. For its
    /// notes, times and rate.
    pub fn film(&self, path: &Path) -> Option<Opened> {
        let mut films = self.films.lock().unwrap_or_else(PoisonError::into_inner);
        let i = films.iter().position(|(p, _)| p == path)?;
        let entry = films.remove(i);
        films.push(entry.clone());
        Some(entry.1)
    }

    /// `None` when the file is not a film.
    fn open(&self, path: &Path) -> Option<Opened> {
        // Reading the header of a film again does not harm, two threads for
        // it would.
        let file = DicomFile::open(path).ok()?;
        let _is_film = Codec::of_syntax(&file.metadata().transfer_syntax_uid)?;
        let mut films = self.films.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, film)) = films.iter().find(|(p, _)| p == path) {
            return Some(film.clone());
        }
        let film = Film::open(&file, Limits::default()).map(Arc::new);
        films.push((path.to_owned(), film.clone()));
        if films.len() > OPEN_FILMS {
            drop(films.remove(0));
        }
        Some(film)
    }
}

impl<S: FrameSource> FrameSource for VideoSource<S> {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        self.inner.header(frame)
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        let film = match self.film(&frame.path) {
            Some(film) => film,
            None => match self.inner.decode(frame, cancel) {
                Err(LoadError::Cancelled) => return Err(LoadError::Cancelled),
                Err(e) => self.open(&frame.path).ok_or(e)?,
                Ok(loaded) => return Ok(loaded),
            },
        };
        let refuse = |e| match e {
            VideoError::Cancelled => LoadError::Cancelled,
            e => LoadError::decode(e),
        };
        let film = film.map_err(refuse)?;
        let header = self.inner.header(frame)?;
        let picture = film
            .picture(frame.frame, &|| cancel.is_cancelled())
            .map_err(refuse)?;
        cancel.check()?;
        let (width, height) = picture.size();
        let frame = Frame {
            width,
            height,
            pixels: Pixels::Rgba8(picture.to_rgba()),
            inverted: false,
            geometry: header.geometry,
            pixel_spacing: header.pixel_spacing,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        Ok(LoadedFrame::new(frame, Arc::new(header)))
    }
}

impl Film {
    /// Check the stream of a DICOM file, and open it with the decoder of the
    /// system. Decoding errors come with the first picture.
    pub fn open(file: &DicomFile, limits: Limits) -> Result<Self> {
        let (info, stream) = describe(file)?;
        #[cfg(windows)]
        {
            let expected = info.clone();
            let open = move |alive: &dyn Fn() -> Result<()>| {
                let stream = FilmStream::new(stream, &expected, alive)?;
                crate::mf::Reader::open(stream, &expected)
            };
            Ok(Self::new(info, limits, open))
        }
        #[cfg(not(windows))]
        {
            let _ = (stream, limits);
            Err(VideoError::OnlyWindows(info.codec))
        }
    }
}

/// Everything that can be checked without a decoder.
fn describe(file: &DicomFile) -> Result<(FilmInfo, viewer_dicom_core::EncodedStream)> {
    let codec = Codec::of_syntax(&file.metadata().transfer_syntax_uid)
        .ok_or_else(|| VideoError::Unsupported("the transfer syntax is not for video".into()))??;
    let failed = |e: &dyn std::fmt::Display| VideoError::File(e.to_string());
    let image = file.image().map_err(|e| failed(&e))?;
    if image.pixels() > MAX_PIXELS {
        return Err(VideoError::Unsupported(format!(
            "{} x {} pixels",
            image.columns, image.rows
        )));
    }
    let stream = file.encoded_stream().map_err(|e| failed(&e))?;
    let mut head = [0; Container::HEAD];
    let read = stream.read_at(0, &mut head).map_err(|e| failed(&e))?;
    let container = Container::sniff(&head[..read])
        .ok_or_else(|| VideoError::Unsupported("the stream is neither MP4 nor MPEG".into()))?;
    let info = FilmInfo {
        codec,
        container,
        width: image.columns,
        height: image.rows,
        declared: image.frames,
        cut_off: stream.is_cut_off(),
    };
    Ok((info, stream))
}
