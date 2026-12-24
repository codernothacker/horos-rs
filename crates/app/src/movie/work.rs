//! Drawing the pictures of a film and writing them, away from the UI thread.

use crate::metadata::outside_library;
use crate::volume3d::{Pixels, write_png};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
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

pub struct Job<'a> {
    pub film: &'a Film,
    pub size: Size,
    /// Images in a second.
    pub rate: f64,
    pub format: Format,
    /// The file, or the folder in which one is made for the pictures.
    pub to: PathBuf,
    /// The user has agreed that the file is replaced.
    pub replace: bool,
    /// Its files are the originals.
    pub library: &'a Path,
    pub source: &'a dyn FrameSource,
    pub cancel: &'a CancelToken,
}

impl Job<'_> {
    /// Writes all pictures, and looks at the file again before it gets its name. `progress`
    /// gets the number of pictures that are done.
    pub fn run(
        &self,
        texts: &mut Typesetter,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Saved, Trouble> {
        match self.format {
            Format::Mp4 => self.mp4(texts, progress),
            Format::Png => self.png(texts, progress),
        }
    }

    fn each(
        &self,
        texts: &mut Typesetter,
        progress: &mut dyn FnMut(usize),
        take: &mut dyn FnMut(usize, Vec<u8>) -> Result<(), Trouble>,
    ) -> Result<usize, Trouble> {
        let mut missing = 0;
        for picture in 0..self.film.pages() {
            let (rgb, failed) = draw(
                self.film,
                picture,
                self.size,
                self.source,
                texts,
                self.cancel,
            )?;
            missing += usize::from(failed);
            take(picture, rgb)?;
            progress(picture + 1);
        }
        if self.cancel.is_cancelled() {
            return Err(Trouble::Stopped);
        }
        Ok(missing)
    }

    fn mp4(
        &self,
        texts: &mut Typesetter,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Saved, Trouble> {
        let folder = outside_library(&self.to, self.library).map_err(Trouble::Failed)?;
        let part = folder.join(format!(".movie-{}.part.mp4", std::process::id()));
        // Left by a program with the same number that was ended.
        let _ = fs::remove_file(&part);
        let result = self.mp4_into(&part, texts, progress);
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result
    }

    fn mp4_into(
        &self,
        part: &Path,
        texts: &mut Typesetter,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Saved, Trouble> {
        let [width, height] = self.size.pixels;
        let shape = Shape {
            width,
            height,
            rate: self.rate,
        };
        let mut encoder = Encoder::create(part, shape)?;
        let missing = self.each(texts, progress, &mut |_, rgb| Ok(encoder.picture(&rgb)?))?;
        encoder.finish()?;
        let (found, wanted) = (written(part)?, self.film.pages());
        let seconds = wanted as f64 / self.rate;
        let same = found.pictures as usize == wanted
            && [found.width, found.height] == self.size.pixels
            && (found.seconds - seconds).abs() < 0.05 + seconds / 1000.0;
        if !same {
            return Err(Trouble::Failed(format!(
                "the file has {} images in {:.2} s instead of {wanted} in {seconds:.2} s",
                found.pictures, found.seconds
            )));
        }
        if !self.replace && self.to.exists() {
            return Err(Trouble::Failed(
                "there is a file with this name by now".into(),
            ));
        }
        fs::rename(part, &self.to).map_err(failed)?;
        Ok(Saved {
            pictures: wanted,
            missing,
            path: self.to.clone(),
        })
    }

    fn png(
        &self,
        texts: &mut Typesetter,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Saved, Trouble> {
        outside_library(&self.to.join("Movie"), self.library).map_err(Trouble::Failed)?;
        let folder = new_folder(&self.to).map_err(failed)?;
        let digits = self.film.pages().to_string().len().max(4);
        let result = self.each(texts, progress, &mut |picture, rgb| {
            let name = format!("{:0digits$}.png", picture + 1);
            let pixels = Pixels {
                rgb,
                size: self.size.pixels,
            };
            write_png(&folder.join(name), &pixels).map_err(Trouble::Failed)
        });
        match result {
            Ok(missing) => Ok(Saved {
                pictures: self.film.pages(),
                missing,
                path: folder,
            }),
            Err(e) => {
                // It was made for these pictures, so nothing else is in it.
                let _ = fs::remove_dir_all(&folder);
                Err(e)
            }
        }
    }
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
