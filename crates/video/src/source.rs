//! Films for the engine.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use viewer_dicom_core::{DicomFile, is_video};
use viewer_engine::{CancelToken, FilmFacts, FrameHeader, FrameSource, LoadError, LoadedFrame};
use viewer_types::{Frame, FrameRef, Pixels, VoiFunction};

use crate::film::{Film, FilmInfo, Limits};
#[cfg(windows)]
use crate::mp4::FilmStream;
use crate::picture::Picture;
use crate::probe::{Codec, Container};
use crate::{Result, VideoError};

/// Films that stay open: one for each tile of a large layout. Each has a thread
/// and some decoded pictures.
const OPEN_FILMS: usize = 9;
/// For the decoded pictures of one of them, 10 with 1920 x 1080 pixels.
const FILM_BYTES: usize = 32 << 20;
/// A film that cannot be played is opened again after this, when somebody asks
/// for it once more. The user may have installed the decoder.
const TRY_AGAIN: Duration = Duration::from_secs(3);
/// The largest picture: level 5.1 of H.264 and HEVC.
const MAX_PIXELS: u64 = 4096 * 2304;

type Opened = Result<Arc<Film>>;
type Opener = dyn Fn(&DicomFile, Limits) -> Result<Film> + Send + Sync;

struct Entry {
    path: PathBuf,
    film: Opened,
    /// Since when it is known that it cannot be played.
    failed: Option<Instant>,
}

struct Shared {
    open: Box<Opener>,
    /// Most recently used last.
    films: Mutex<Vec<Entry>>,
    /// Held while a film is opened, which can wait for a disk. The list is free
    /// meanwhile, because the window asks it too.
    opening: Mutex<()>,
}

/// The films that are open, for all parts of a program. A clone has the same
/// ones.
#[derive(Clone)]
pub struct Films(Arc<Shared>);

impl Default for Films {
    fn default() -> Self {
        Self::with_opener(Film::open)
    }
}

impl Films {
    /// With another way to open a film, for tests.
    pub fn with_opener(
        open: impl Fn(&DicomFile, Limits) -> Result<Film> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            open: Box::new(open),
            films: Mutex::default(),
            opening: Mutex::default(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.0.films.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The film of a file that is open.
    pub fn film(&self, path: &Path) -> Option<Opened> {
        let mut films = self.lock();
        let i = films.iter().position(|f| f.path == path)?;
        let mut entry = films.remove(i);
        let works = matches!(&entry.film, Ok(film) if film.failure().is_none());
        if !works && entry.failed.get_or_insert_with(Instant::now).elapsed() > TRY_AGAIN {
            return None;
        }
        let film = entry.film.clone();
        films.push(entry);
        Some(film)
    }

    /// Open a file, or find it open. `None` when it is not a film.
    pub fn open(&self, path: &Path) -> Option<Opened> {
        if let Some(film) = self.film(path) {
            return Some(film);
        }
        let file = DicomFile::open(path).ok()?;
        if !is_video(&file.metadata().transfer_syntax_uid) {
            return None;
        }
        let _opening = self.0.opening.lock();
        // Another thread may have been faster.
        if let Some(film) = self.film(path) {
            return Some(film);
        }
        let limits = Limits {
            cache_bytes: FILM_BYTES,
            ..Limits::default()
        };
        let film = (self.0.open)(&file, limits).map(Arc::new);
        let mut films = self.lock();
        films.push(Entry {
            path: path.to_owned(),
            film: film.clone(),
            failed: None,
        });
        if films.len() > OPEN_FILMS {
            drop(films.remove(0));
        }
        Some(film)
    }

    /// What is known about a film that is open. Does not wait.
    pub fn facts(&self, path: &Path) -> Option<Arc<FilmFacts>> {
        let films = self.lock();
        let entry = films.iter().find(|f| f.path == path)?;
        entry.film.as_ref().ok()?.facts_now()
    }

    /// Open the film if necessary and wait for what it says. `None` when the
    /// file is not a film.
    pub fn read_facts(
        &self,
        path: &Path,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Result<Arc<FilmFacts>>> {
        let film = match self.open(path)? {
            Ok(film) => film,
            Err(e) => return Some(Err(e)),
        };
        Some(film.facts(cancelled))
    }

    /// One picture of a file that need not stay open, for thumbnails.
    pub fn single(
        &self,
        path: &Path,
        file: &DicomFile,
        frame: u32,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Frame> {
        let film = match self.film(path) {
            Some(film) => film?,
            None => {
                let limits = Limits {
                    cache_bytes: 0,
                    ahead: 0,
                    ..Limits::default()
                };
                Arc::new((self.0.open)(file, limits)?)
            }
        };
        Ok(as_frame(&*film.picture(frame, cancelled)?))
    }

    /// The most memory that the decoded pictures of the open films can take.
    pub fn reserved_bytes(&self) -> usize {
        self.lock().iter().filter(|f| f.film.is_ok()).count() * FILM_BYTES
    }

    /// Close them all. Those that somebody still looks at are opened again.
    pub fn close(&self) {
        let films = std::mem::take(&mut *self.lock());
        drop(films);
    }
}

fn as_frame(picture: &Picture) -> Frame {
    let (width, height) = picture.size();
    Frame {
        width,
        height,
        pixels: Pixels::Rgba8(picture.to_rgba()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    }
}

/// Answers for files that hold a film, and passes everything else on.
///
/// A film is only looked for when `inner` could not decode a frame, so other
/// files cost nothing more.
pub struct VideoSource<S> {
    inner: S,
    films: Films,
}

impl<S: FrameSource> VideoSource<S> {
    /// Several sources can have the same `films`.
    pub fn new(inner: S, films: Films) -> Self {
        Self { inner, films }
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }

    pub fn films(&self) -> &Films {
        &self.films
    }
}

impl<S: FrameSource> FrameSource for VideoSource<S> {
    /// Also for the frames of a film that its file header does not count.
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        let error = match self.inner.header(frame) {
            Ok(header) => return Ok(header),
            Err(e) => e,
        };
        let first = FrameRef {
            path: frame.path.clone(),
            frame: 0,
        };
        match self.inner.header(&first) {
            Ok(header) if header.file.video && frame.frame >= header.file.frame_count => {
                Ok(FrameHeader {
                    frame: frame.frame,
                    ..header
                })
            }
            _ => Err(error),
        }
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        let film = match self.films.film(&frame.path) {
            Some(film) => film,
            None => match self.inner.decode(frame, cancel) {
                Err(LoadError::Cancelled) => return Err(LoadError::Cancelled),
                Err(e) => self.films.open(&frame.path).ok_or(e)?,
                Ok(loaded) => return Ok(loaded),
            },
        };
        let refuse = |e| match e {
            VideoError::Cancelled => LoadError::Cancelled,
            e => LoadError::decode(e),
        };
        let film = film.map_err(refuse)?;
        let header = self.header(frame)?;
        let picture = film
            .picture(frame.frame, &|| cancel.is_cancelled())
            .map_err(refuse)?;
        cancel.check()?;
        let frame = Frame {
            geometry: header.geometry,
            pixel_spacing: header.pixel_spacing,
            ..as_frame(&picture)
        };
        Ok(LoadedFrame {
            film: film.facts_now(),
            ..LoadedFrame::new(frame, Arc::new(header))
        })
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
