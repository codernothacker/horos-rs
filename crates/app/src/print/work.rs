//! Drawing pages for the screen and for the printer, away from the UI thread.

use super::printer::{Note, Output};
use crate::films;
use eframe::egui::{Color32, ColorImage};
use std::collections::VecDeque;
use std::sync::Mutex;
use viewer_engine::{CancelToken, FrameHeader, FrameSource, LoadError, LoadedFrame};
use viewer_film::{Error, Film, Typesetter};
use viewer_types::FrameRef;

/// Rows that are drawn at once: 2 MB for A3 at 600 dots per inch.
const ROWS: u32 = 96;
/// For the images of the pages that were looked at last, bytes.
const ROOM: usize = 128 << 20;

/// Files, and the images that were read last, so that a page is there at once when something
/// else about it is changed.
pub struct Images {
    files: films::Source,
    /// The latest at the end.
    kept: Mutex<VecDeque<(FrameRef, LoadedFrame)>>,
}

impl Default for Images {
    fn default() -> Self {
        Self {
            files: films::source(),
            kept: Mutex::default(),
        }
    }
}

fn bytes(frame: &LoadedFrame) -> usize {
    frame.frame.width as usize * frame.frame.height as usize * 4
}

impl FrameSource for Images {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        self.files.header(frame)
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        {
            let mut kept = crate::tasks::lock(&self.kept);
            if let Some(at) = kept.iter().position(|k| k.0 == *frame)
                && let Some(found) = kept.remove(at)
            {
                let loaded = found.1.clone();
                kept.push_back(found);
                return Ok(loaded);
            }
        }
        let loaded = self.files.decode(frame, cancel)?;
        if bytes(&loaded) <= ROOM / 4 {
            let mut kept = crate::tasks::lock(&self.kept);
            kept.push_back((frame.clone(), loaded.clone()));
            while kept.iter().map(|k| bytes(&k.1)).sum::<usize>() > ROOM {
                kept.pop_front();
            }
        }
        Ok(loaded)
    }
}

/// How light a colour is, after ITU-R BT.601. A grey stays what it is.
pub fn grey_of([r, g, b]: [u8; 3]) -> u8 {
    let sum = 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b);
    ((sum + 500) / 1000) as u8
}

/// A page as a picture. It is drawn by the same code as for the printer, with fewer dots.
/// `grey` is for a printer that has no colours.
#[allow(clippy::too_many_arguments)]
pub fn preview(
    film: &Film,
    page: usize,
    dpi: f64,
    grey: bool,
    source: &dyn FrameSource,
    texts: &mut Typesetter,
    cancel: &CancelToken,
) -> viewer_film::Result<ColorImage> {
    let surface = film.paper().surface([dpi; 2]);
    let size = surface.size.map(|n| n as usize);
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    film.render(page, &surface, source, texts, cancel, ROWS, &mut |band| {
        let dots = band.rgb.as_chunks::<3>().0;
        pixels.extend(dots.iter().map(|dot| match grey {
            true => Color32::from_gray(grey_of(*dot)),
            false => Color32::from_rgb(dot[0], dot[1], dot[2]),
        }));
        Ok(())
    })?;
    Ok(ColorImage::new(size, pixels))
}

/// Sends all pages. Returns the number of images that could not be read, and what the printer
/// has said. `progress` gets the
/// number of pages that are done.
pub fn print(
    film: &Film,
    source: &dyn FrameSource,
    mut to: Box<dyn Output>,
    texts: &mut Typesetter,
    cancel: &CancelToken,
    mut progress: impl FnMut(usize),
) -> viewer_film::Result<(usize, Vec<Note>)> {
    let surface = to.surface();
    let mut missing = 0;
    for page in 0..film.pages() {
        to.begin_page()?;
        let done = film.render(page, &surface, source, texts, cancel, ROWS, &mut |band| {
            to.band(band)
        })?;
        missing += done.missing;
        to.end_page()?;
        progress(page + 1);
    }
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let notes = to.finish()?;
    Ok((missing, notes))
}
