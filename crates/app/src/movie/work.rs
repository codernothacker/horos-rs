//! Drawing the pictures of a film and writing them, away from the UI thread.

use super::files::write_picture;
use crate::metadata::outside_library;
use crate::volume3d::Pixels;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use viewer_engine::{CancelToken, FrameSource};
use viewer_film::{Error, Film, Picture, Surface, Typesetter};
use viewer_video::VideoError;
use viewer_video::encode::{Encoder, Shape, can_encode, written};

/// Rows that are drawn at once.
const ROWS: u32 = 256;
/// Points of the screen in an inch, so that text is as large as in the viewer.
pub const DPI: f64 = 96.0;
const BY_NOW: &str = "there is a file with this name by now";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Format {
    #[default]
    Mp4,
    /// Numbered pictures in a folder of their own.
    Png,
    /// Smaller, but some of the picture is lost.
    Jpeg,
    Tiff,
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

fn off(a: [f64; 2], b: [f64; 2]) -> bool {
    (0..2).any(|i| (a[i] - b[i]).abs() > 1e-6)
}

/// The sizes of all pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sizes {
    Same(Size),
    /// Each image with its own pixels.
    OfFile,
}

/// The shorter side of an image with its own pixels has at least so many, so that there is
/// room for text. Smaller images get a whole number of pixels for each of theirs.
const SMALLEST: f64 = 512.0;
/// JPEG ends at 65535, and memory earlier.
const LARGEST: f64 = 16_384.0;

impl Sizes {
    pub fn of(self, film: &Film, picture: usize) -> Size {
        match self {
            Self::Same(size) => size,
            Self::OfFile => {
                let picture = film.on_page(picture).next().map(|p| p.0);
                picture.map_or(
                    Size {
                        pixels: [512; 2],
                        dpi: DPI,
                    },
                    of_file,
                )
            }
        }
    }
}

fn of_file(picture: &Picture) -> Size {
    let header = &picture.header;
    let aspect = header.pixel_aspect;
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect.clamp(0.05, 20.0)
    } else {
        1.0
    };
    let mut sides = [header.width.max(1), header.height.max(1)].map(f64::from);
    // No row and no column is lost.
    if aspect >= 1.0 {
        sides[1] *= aspect;
    } else {
        sides[0] /= aspect;
    }
    // Lying on its side.
    let turned = picture.viewport.state().rotation.rem_euclid(180.0);
    if (45.0..135.0).contains(&turned) {
        sides.reverse();
    }
    let shorter = sides[0].min(sides[1]);
    let more = (SMALLEST / shorter).ceil().max(1.0);
    let more = more.min(LARGEST / sides[0].max(sides[1]));
    let sides = sides.map(|n| (n * more).round().max(200.0));
    // The line below the image gets whole pixels, so that those of the image are not moved.
    let scale = (sides[0].min(sides[1]) / 768.0).max(1.0);
    let below = (Film::BELOW / 25.4 * DPI * scale).ceil();
    Size {
        pixels: [sides[0] as u32, (sides[1] + below) as u32],
        dpi: below / Film::BELOW * 25.4,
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

/// A film of this picture only, when it has another size than the others.
pub fn alone(film: &Film, picture: usize, size: Size) -> viewer_film::Result<Option<Film>> {
    match film.on_page(picture).next() {
        Some((only, _)) if off(film.paper().size, size.mm()) => {
            let only = vec![only.clone()];
            Film::pictures(size.mm(), film.layout().clone(), only).map(Some)
        }
        _ => Ok(None),
    }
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
    let own = alone(film, picture, size)?;
    let (film, picture) = match &own {
        Some(own) => (own, 0),
        None => (film, picture),
    };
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
    Folder {
        folder: PathBuf,
        /// Of each picture, with folders. Without them they are numbered.
        names: Option<Vec<PathBuf>>,
        format: Format,
    },
    /// One picture.
    File {
        to: PathBuf,
        replace: bool,
        format: Format,
    },
}

/// What the files are called.
#[derive(Clone, Debug, PartialEq)]
pub enum Names {
    /// A folder "Movie" with numbers.
    Movie,
    /// The only picture, or the film, becomes the file that was chosen.
    One,
    /// A new folder of this name, and a name for each of the pictures in it.
    Images(String, Vec<PathBuf>),
}

/// What a film is made for.
pub struct Target<'a> {
    pub format: Format,
    /// The file, or the folder in which one is made for the pictures.
    pub to: &'a Path,
    pub names: &'a Names,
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
            format if *target.names == Names::One => {
                outside_library(target.to, library).map_err(Trouble::Failed)?;
                Kind::File {
                    to: target.to.to_owned(),
                    replace: target.replace,
                    format,
                }
            }
            format => {
                let (name, names) = match target.names {
                    Names::Images(folder, names) => (folder.as_str(), Some(names.clone())),
                    Names::Movie | Names::One => ("Movie", None),
                };
                let inside = target.to.join(name);
                outside_library(&inside, library).map_err(Trouble::Failed)?;
                let folder = new_folder(target.to, name).map_err(failed)?;
                Kind::Folder {
                    folder,
                    names,
                    format,
                }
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
    pub fn picture(&mut self, rgb: Vec<u8>, size: [u32; 2]) -> Result<(), Trouble> {
        self.done += 1;
        match &mut self.kind {
            Kind::Mp4 { encoder, .. } => {
                if let Some(encoder) = encoder {
                    encoder.picture(&rgb)?;
                }
                Ok(())
            }
            Kind::Folder {
                folder,
                names,
                format,
            } => {
                let name = match names {
                    Some(names) => names.get(self.done - 1).cloned(),
                    None => Some(format!("{:04}.{}", self.done, format.extension()).into()),
                };
                let path = folder.join(name.unwrap_or_default());
                if let Some(within) = path.parent() {
                    fs::create_dir_all(within).map_err(failed)?;
                }
                write_picture(&path, &Pixels { rgb, size }, *format).map_err(Trouble::Failed)
            }
            Kind::File {
                to,
                replace,
                format,
            } => {
                if !*replace && to.exists() {
                    return Err(Trouble::Failed(BY_NOW.into()));
                }
                write_picture(to, &Pixels { rgb, size }, *format).map_err(Trouble::Failed)
            }
        }
    }

    /// Looks at the file again before it gets its name.
    pub fn finish(mut self) -> Result<PathBuf, Trouble> {
        let path = match &mut self.kind {
            Kind::Folder { folder, .. } => folder.clone(),
            Kind::File { to, .. } => to.clone(),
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
                    return Err(Trouble::Failed(BY_NOW.into()));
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
            Kind::Folder { folder, .. } => fs::remove_dir_all(folder),
            // It is written as a whole, or not at all.
            Kind::File { .. } => Ok(()),
        };
    }
}

/// Writes all pictures. `progress` gets the number of those that are done.
#[allow(clippy::too_many_arguments)]
pub fn write(
    film: &Film,
    sizes: Sizes,
    rate: f64,
    target: &Target,
    source: &dyn FrameSource,
    texts: &mut Typesetter,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<Saved, Trouble> {
    let first = sizes.of(film, 0);
    let mut output = Output::create(target, first.pixels, rate)?;
    let mut missing = 0;
    for picture in 0..film.pages() {
        let size = sizes.of(film, picture);
        let (rgb, failed) = draw(film, picture, size, source, texts, cancel)?;
        missing += usize::from(failed);
        // After the last look at the button, a single file is written at once.
        if cancel.is_cancelled() {
            return Err(Trouble::Stopped);
        }
        output.picture(rgb, size.pixels)?;
        progress(picture + 1);
    }
    // A single file is there already.
    if cancel.is_cancelled() && *target.names != Names::One {
        return Err(Trouble::Stopped);
    }
    Ok(Saved {
        pictures: film.pages(),
        missing,
        path: output.finish()?,
    })
}

/// With this name, or with the first number after it that is not there yet.
fn new_folder(within: &Path, name: &str) -> std::io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let path = within.join(match number {
            1 => name.to_owned(),
            n => format!("{name} {n}"),
        });
        match fs::create_dir(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && number < 10_000 => {
                number += 1;
            }
            done => return done.map(|()| path),
        }
    }
}
