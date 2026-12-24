//! Drawing the pictures of a film and writing them, away from the UI thread.

use crate::metadata::outside_library;
use crate::volume3d::{Pixels, write_png};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use viewer_engine::{CancelToken, FrameSource};
use viewer_film::{Error, Film, Surface, Typesetter};
use viewer_video::VideoError;
use viewer_video::encode::{Encoder, Shape, can_encode, written};

/// Rows that are drawn at once.
const ROWS: u32 = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Format {
    #[default]
    Mp4,
    /// Numbered pictures in a folder of their own.
    Png,
}

/// How large each picture is, and how long it stays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub pixels: [u32; 2],
    pub dpi: f64,
}

impl Size {
    pub fn surface(&self) -> Surface {
        Surface {
            origin: [0.0; 2],
            dpi: [self.dpi; 2],
            size: self.pixels,
        }
    }

    /// In mm, as the size of a sheet.
    pub fn mm(&self) -> [f64; 2] {
        self.pixels.map(|n| f64::from(n) / self.dpi * 25.4)
    }
}

/// What has been written.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub pictures: usize,
    /// Images that could not be read. Their pictures say so.
    pub missing: usize,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    Stopped,
    NoEncoder(String),
    Failed(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("Stopped. Nothing was saved."),
            Self::NoEncoder(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}

impl From<VideoError> for Trouble {
    fn from(e: VideoError) -> Self {
        match e {
            VideoError::NoEncoder => Self::NoEncoder(e.to_string()),
            e => Self::Failed(e.to_string()),
        }
    }
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Self {
        match e {
            Error::Cancelled => Self::Stopped,
            e => Self::Failed(e.to_string()),
        }
    }
}

fn failed(e: std::io::Error) -> Trouble {
    // Without the path, which may have a name in it.
    Trouble::Failed(format!("the file cannot be written: {}", e.kind()))
}

/// Whether films can be written here, and otherwise why not.
pub fn encoder() -> Result<(), String> {
    can_encode().map_err(|e| e.to_string())
}

/// Red, green and blue of a picture, and whether its image could not be read.
pub fn draw(
    film: &Film,
    picture: usize,
    size: Size,
    source: &dyn FrameSource,
    texts: &mut Typesetter,
    cancel: &CancelToken,
) -> viewer_film::Result<(Vec<u8>, bool)> {
    let [width, height] = size.pixels.map(|n| n as usize);
    let mut rgb = Vec::with_capacity(width * height * 3);
    let surface = size.surface();
    let done = film.render(
        picture,
        &surface,
        source,
        texts,
        cancel,
        ROWS,
        &mut |band| {
            rgb.extend_from_slice(band.rgb);
            Ok(())
        },
    )?;
    Ok((rgb, done.missing > 0))
}

/// Where the pictures of a film go. What is not finished leaves nothing behind.
pub struct Output {
    kind: Kind,
    size: [u32; 2],
    rate: f64,
    done: usize,
    finished: bool,
}

enum Kind {
    Mp4 {
        /// None once all is written.
        encoder: Option<Encoder>,
        part: PathBuf,
        to: PathBuf,
        replace: bool,
    },
    Png {
        folder: PathBuf,
    },
}

/// What a film is made for.
pub struct Target<'a> {
    pub format: Format,
    /// The file, or the folder in which one is made for the pictures.
    pub to: &'a Path,
    /// The user has agreed that the file is replaced.
    pub replace: bool,
    /// Its files are the originals.
    pub library: &'a Path,
}

impl Output {
    /// It stays on the thread that has made it.
    pub fn create(target: &Target, size: [u32; 2], rate: f64) -> Result<Self, Trouble> {
        let library = target.library;
        let kind = match target.format {
            Format::Mp4 => {
                let folder = outside_library(target.to, library).map_err(Trouble::Failed)?;
                static NUMBER: AtomicU32 = AtomicU32::new(0);
                let number = NUMBER.fetch_add(1, Ordering::Relaxed);
                let name = format!(".movie-{}-{number}.part.mp4", std::process::id());
                let part = folder.join(name);
                let shape = Shape {
                    width: size[0],
                    height: size[1],
                    rate,
                };
                let encoder = Encoder::create(&part, shape).inspect_err(|_| {
                    let _ = fs::remove_file(&part);
                })?;
                Kind::Mp4 {
                    encoder: Some(encoder),
                    part,
                    to: target.to.to_owned(),
                    replace: target.replace,
                }
            }
            Format::Png => {
                let inside = target.to.join("Movie");
                outside_library(&inside, library).map_err(Trouble::Failed)?;
                let folder = new_folder(target.to).map_err(failed)?;
                Kind::Png { folder }
            }
        };
        Ok(Self {
            kind,
            size,
            rate,
            done: 0,
            finished: false,
        })
    }

    /// Red, green and blue of the next one.
    pub fn picture(&mut self, rgb: Vec<u8>) -> Result<(), Trouble> {
        self.done += 1;
        match &mut self.kind {
            Kind::Mp4 { encoder, .. } => {
                if let Some(encoder) = encoder {
                    encoder.picture(&rgb)?;
                }
                Ok(())
            }
            Kind::Png { folder } => {
                let path = folder.join(format!("{:04}.png", self.done));
                let size = self.size;
                write_png(&path, &Pixels { rgb, size }).map_err(Trouble::Failed)
            }
        }
    }

    /// Looks at the file again before it gets its name.
    pub fn finish(mut self) -> Result<PathBuf, Trouble> {
        let path = match &mut self.kind {
            Kind::Png { folder } => folder.clone(),
            Kind::Mp4 {
                encoder,
                part,
                to,
                replace,
            } => {
                if let Some(encoder) = encoder.take() {
                    encoder.finish()?;
                }
                let (found, wanted) = (written(part)?, self.done);
                let seconds = wanted as f64 / self.rate;
                let same = found.pictures as usize == wanted
                    && [found.width, found.height] == self.size
                    && (found.seconds - seconds).abs() < 0.05 + seconds / 1000.0
                    && found.is_even(self.rate);
                if !same {
                    let [shortest, longest] = found.each;
                    return Err(Trouble::Failed(format!(
                        "the file has {} images in {:.2} s instead of {wanted} in {seconds:.2} s, \
                         the first at {:.3} s and each for {shortest:.3} to {longest:.3} s",
                        found.pictures, found.seconds, found.start
                    )));
                }
                if !*replace && to.exists() {
                    let why = "there is a file with this name by now";
                    return Err(Trouble::Failed(why.into()));
                }
                fs::rename(&*part, &*to).map_err(failed)?;
                to.clone()
            }
        };
        self.finished = true;
        Ok(path)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let _ = match &mut self.kind {
            Kind::Mp4 { encoder, part, .. } => {
                // It has the file open.
                drop(encoder.take());
                fs::remove_file(part)
            }
            // It was made for these pictures, so nothing else is in it.
            Kind::Png { folder } => fs::remove_dir_all(folder),
        };
    }
}

/// Writes all pictures. `progress` gets the number of those that are done.
#[allow(clippy::too_many_arguments)]
pub fn write(
    film: &Film,
    size: Size,
    rate: f64,
    target: &Target,
    source: &dyn FrameSource,
    texts: &mut Typesetter,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<Saved, Trouble> {
    let mut output = Output::create(target, size.pixels, rate)?;
    let mut missing = 0;
    for picture in 0..film.pages() {
        let (rgb, failed) = draw(film, picture, size, source, texts, cancel)?;
        missing += usize::from(failed);
        output.picture(rgb)?;
        progress(picture + 1);
    }
    if cancel.is_cancelled() {
        return Err(Trouble::Stopped);
    }
    Ok(Saved {
        pictures: film.pages(),
        missing,
        path: output.finish()?,
    })
}

/// "Movie", or the first "Movie 2" and so on that is not there yet.
fn new_folder(within: &Path) -> std::io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let path = within.join(match number {
            1 => "Movie".to_owned(),
            n => format!("Movie {n}"),
        });
        match fs::create_dir(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && number < 10_000 => {
                number += 1;
            }
            done => return done.map(|()| path),
        }
    }
}
