//! Which images are on which page, what is written around them, and the pages as dots.

use crate::cell::{LINE, Picture, Style, Writer, compose, missing, scale, seen, unseen, value};
use crate::draw::{Op, Target};
use crate::marks::Unseen;
use crate::paper::{Paper, Rect, Surface};
use crate::text::{Typesetter, shorten};
use crate::{Error, Result};
use std::ops::Range;
use std::sync::Arc;
use viewer_engine::{
    AnnotationField, CancelToken, FrameSource, Grid, Identity, LoadError, LoadedFrame,
    ViewTransform,
};

/// Font size of the lines around the images, mm.
const SIZE: f64 = 3.0;
/// Of the control line, mm.
const CONTROL: f64 = 50.0;
/// Smaller images make no sense, mm.
const LEAST: f64 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scaling {
    /// The part of the image that is on the screen, as large as the paper allows.
    #[default]
    Fit,
    /// A millimetre in the patient is a millimetre on the paper, where the size of the pixels
    /// is known.
    TrueSize,
}

/// What the size of an image on the paper means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    Fitted,
    True,
    /// A millimetre at the detector is a millimetre on the paper. The patient is smaller.
    TrueAtDetector,
    /// Wanted in true size, but the size of the pixels is not known. Fitted.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub grid: Grid,
    /// White at each edge, mm. What the printer cannot reach comes on top where it is more.
    pub margin: f64,
    /// Between images, mm.
    pub gap: f64,
    pub scaling: Scaling,
    /// Names, ids and dates of birth in the text. Pixels and descriptions can still have them.
    pub identity: Identity,
    /// Text in the corners of the images. Letters, scale bar and notes are always there.
    pub text: bool,
    /// Colour of the drawings that come with the images, if they are wanted.
    pub overlays: Option<[u8; 3]>,
    /// The page is black with white text, as on film. White paper around the images would
    /// dazzle on a light box.
    pub black: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            grid: Grid::default(),
            margin: 10.0,
            gap: 2.0,
            scaling: Scaling::Fit,
            identity: Identity::Show,
            text: true,
            overlays: None,
            black: false,
        }
    }
}

/// Some whole rows of a page.
pub struct Band<'a> {
    pub first_row: u32,
    pub rows: u32,
    /// Three bytes a dot, no gaps between rows.
    pub rgb: &'a [u8],
}

/// What became of a page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Images that could not be read. Their places say so.
    pub missing: usize,
}

/// Images on pages.
pub struct Film {
    paper: Paper,
    layout: Layout,
    pictures: Vec<Picture>,
    pages: Vec<Range<usize>>,
    /// Of the images, in reading order.
    cells: Vec<Rect>,
    area: Rect,
    /// Pictures of a film: black, with one image and nothing around it but one line.
    dark: bool,
}

/// Whose image it is.
fn owner(picture: &Picture) -> [Option<&String>; 5] {
    let file = &picture.header.file;
    [
        file.patient_name.as_ref(),
        file.patient_id.as_ref(),
        file.patient_birth_date.as_ref(),
        file.patient_sex.as_ref(),
        file.study_uid.as_ref(),
    ]
}

impl Film {
    pub fn new(paper: Paper, layout: Layout, pictures: Vec<Picture>) -> Result<Self> {
        paper.check()?;
        if pictures.is_empty() {
            return Err(Error::Empty);
        }
        let whole = Rect {
            x: 0.0,
            y: 0.0,
            width: paper.size[0],
            height: paper.size[1],
        };
        let area = whole.inset(layout.margin.max(0.0)).meet(&paper.printable);
        // Two lines above and below.
        let (above, below) = (2.0 * SIZE * LINE + 1.0, 2.0 * SIZE * LINE + 1.0);
        let inner = Rect {
            y: area.y + above,
            height: area.height - above - below,
            ..area
        };
        let cells = split(inner, layout.grid, layout.gap.max(0.0)).ok_or(Error::NoRoom)?;
        let pages = in_pages(&pictures, cells.len());
        Ok(Self {
            paper,
            layout,
            pictures,
            pages,
            cells,
            area,
            dark: false,
        })
    }

    /// Height of the line below the image of [`Self::pictures`], mm.
    pub const BELOW: f64 = SIZE * LINE + 1.0;

    /// The pictures of a film for the screen, each with one image. The line below it cannot be
    /// left out. `size` is in mm.
    pub fn pictures(size: [f64; 2], layout: Layout, pictures: Vec<Picture>) -> Result<Self> {
        let paper = Paper::new(size);
        paper.check()?;
        if pictures.is_empty() {
            return Err(Error::Empty);
        }
        let area = paper.printable;
        let image = Rect {
            height: area.height - Self::BELOW,
            ..area
        };
        if !(image.width >= LEAST && image.height >= LEAST) {
            return Err(Error::NoRoom);
        }
        Ok(Self {
            paper,
            layout,
            pages: (0..pictures.len()).map(|i| i..i + 1).collect(),
            pictures,
            cells: vec![image],
            area,
            dark: true,
        })
    }

    /// What several windows show, as one picture for the screen: their images side by side as in
    /// `layout.grid`, with one line below all. Images of another patient or study begin a new
    /// picture. `size` is in mm.
    pub fn windows(size: [f64; 2], layout: Layout, pictures: Vec<Picture>) -> Result<Self> {
        let alone = Self::pictures(size, layout, pictures)?;
        let [image] = alone.cells[..] else {
            return Err(Error::NoRoom);
        };
        let gap = alone.layout.gap.max(0.0);
        let cells = split(image, alone.layout.grid, gap).ok_or(Error::NoRoom)?;
        let pages = in_pages(&alone.pictures, cells.len());
        Ok(Self {
            cells,
            pages,
            ..alone
        })
    }

    fn is_black(&self) -> bool {
        self.dark || self.layout.black
    }

    pub fn paper(&self) -> &Paper {
        &self.paper
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    /// The images of a page, and their places.
    pub fn on_page(&self, page: usize) -> impl Iterator<Item = (&Picture, Rect)> {
        let range = self.pages.get(page).cloned().unwrap_or_default();
        self.pictures[range].iter().zip(self.cells.iter().copied())
    }

    /// How the only image of a page lies in its place, with a millimetre of paper as the unit of
    /// the screen. For what is written about a picture beside its pixels.
    pub fn seen(&self, page: usize) -> Option<(Rect, ViewTransform)> {
        let (picture, rect) = self.on_page(page).next()?;
        Some((rect, seen(rect, picture, &self.layout)?))
    }

    /// What the sizes on a page mean.
    pub fn scales(&self, page: usize) -> impl Iterator<Item = Scale> {
        self.on_page(page)
            .map(|(p, _)| scale(&p.header, self.layout.scaling))
    }

    /// What of the drawings of the user will be missing on a page. No image is read for this.
    pub fn unseen(&self, page: usize, texts: &mut Typesetter) -> Unseen {
        let mut all = Unseen::default();
        for (picture, rect) in self.on_page(page) {
            all += unseen(texts, rect, picture, &self.layout);
        }
        all
    }

    /// Draws a page from top to bottom and hands out at most `rows` rows at a time. Only the
    /// images of one row of the grid are in memory, and the dots of one band.
    ///
    /// It uses half of the processors. The result does not depend on `rows`.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        page: usize,
        surface: &Surface,
        source: &dyn FrameSource,
        texts: &mut Typesetter,
        cancel: &CancelToken,
        rows: u32,
        out: &mut dyn FnMut(&Band) -> Result<()>,
    ) -> Result<Outcome> {
        surface.check()?;
        let mut outcome = Outcome::default();
        let around = self.around(page, surface, texts);
        let pictures: Vec<(&Picture, Rect)> = self.on_page(page).collect();
        // Images side by side, with what is drawn for them once it is their turn.
        let columns = self.layout.grid.columns() as usize;
        let mut strips: Vec<_> = pictures
            .chunks(columns)
            .map(|cells| (cells, None::<Vec<Op>>))
            .collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
        let line = surface.size[0] as usize * 3;
        let rows = rows.clamp(1, 4096);
        let mut rgb = Vec::new();
        for first in (0..surface.size[1]).step_by(rows as usize) {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let count = rows.min(surface.size[1] - first);
            // Edges of dots, with one more for rounding.
            let top = surface.mm([0.0, f64::from(first) - 1.0])[1];
            let bottom = surface.mm([0.0, f64::from(first + count) + 1.0])[1];
            let is_here = |r: &Rect| r.y < bottom && r.bottom() > top;
            for (cells, ops) in &mut strips {
                let here = cells.first().is_some_and(|c| is_here(&c.1));
                if !here {
                    *ops = None;
                } else if ops.is_none() {
                    let mut writer = Writer {
                        texts,
                        surface,
                        ops: Vec::new(),
                    };
                    for cells in batches(cells, threads) {
                        let loaded = load(cells, source, cancel)?;
                        for ((picture, rect), loaded) in cells.iter().zip(loaded) {
                            let from = writer.ops.len();
                            let done = loaded.as_ref().is_ok_and(|l| {
                                compose(&mut writer, *rect, picture, l, &self.layout)
                            });
                            if !done {
                                let reason = loaded.err().unwrap_or("This image cannot be shown");
                                missing(&mut writer, *rect, reason);
                                outcome.missing += 1;
                            }
                            for op in &mut writer.ops[from..] {
                                op.settle(surface, threads, cancel)?;
                            }
                        }
                    }
                    *ops = Some(writer.ops);
                }
            }
            rgb.clear();
            rgb.resize(line * count as usize, if self.is_black() { 0 } else { 255 });
            let ops: Vec<&Op> = around
                .iter()
                .chain(strips.iter().filter_map(|s| s.1.as_ref()).flatten())
                .collect();
            let part = (count as usize).div_ceil(threads);
            std::thread::scope(|scope| {
                let draw = |(i, rgb)| {
                    let ops = &ops;
                    scope.spawn(move || {
                        let mut target = Target {
                            surface,
                            first_row: first + (i * part) as u32,
                            rgb,
                        };
                        ops.iter().try_for_each(|op| op.draw(&mut target))
                    })
                };
                let parts: Vec<_> = rgb.chunks_mut(line * part).enumerate().map(draw).collect();
                parts.into_iter().try_for_each(|p| match p.join() {
                    Ok(result) => result.map_err(|e| Error::Output(e.to_string())),
                    Err(panic) => std::panic::resume_unwind(panic),
                })
            })?;
            out(&Band {
                first_row: first,
                rows: count,
                rgb: &rgb,
            })?;
        }
        Ok(outcome)
    }

    /// The lines above and below the images.
    fn around(&self, page: usize, surface: &Surface, texts: &mut Typesetter) -> Vec<Op> {
        use AnnotationField::*;
        let mut writer = Writer {
            texts,
            surface,
            ops: Vec::new(),
        };
        let Some((first, _)) = self.on_page(page).next() else {
            return Vec::new();
        };
        let area = self.area;
        let ink = if self.is_black() { [255; 3] } else { [0; 3] };
        let style = Style {
            size: SIZE,
            color: ink,
            halo: false,
        };
        let step = SIZE * LINE;
        let join = |values: &[(&str, AnnotationField)]| {
            let value = |(name, field): &(&str, AnnotationField)| {
                Some(format!(
                    "{name}{}",
                    value(first, self.layout.identity, *field)?
                ))
            };
            let values: Vec<String> = values.iter().filter_map(value).collect();
            values.join("   ")
        };
        let file = &first.header.file;
        let patient = if self.layout.identity != Identity::Show {
            "Patient data hidden".to_owned()
        } else if file.patient_name.is_none() && file.patient_id.is_none() {
            "The images do not name a patient".to_owned()
        } else {
            join(&[
                ("", PatientName),
                ("ID: ", PatientId),
                ("Born: ", PatientBirthDate),
                ("", PatientSex),
            ])
        };
        let study = join(&[
            ("", StudyDate),
            ("", StudyDescription),
            ("Accession: ", AccessionNumber),
        ]);
        let withheld: usize = self.on_page(page).map(|(p, _)| p.withheld).sum();
        let withheld = match withheld {
            0 => String::new(),
            1 => "   1 ROI without its name or text".into(),
            n => format!("   {n} ROIs without their names or texts"),
        };
        if self.dark {
            let y = area.bottom() - step;
            let mut text = format!("Not for diagnostic use{withheld}");
            if self.layout.identity == Identity::Show {
                text = format!("{text}   {patient}");
            }
            let room = area.width - 2.0;
            let text = shorten(writer.texts, &text, SIZE, room);
            writer.text([area.x + 1.0, y], 0.0, &text, &style, area);
            return writer.ops;
        }
        let patient = format!("{patient}{withheld}");
        for (i, text) in [patient, study].iter().enumerate() {
            let text = shorten(writer.texts, text, SIZE, area.width);
            let at = [area.x, area.y + step * i as f64];
            writer.text(at, 0.0, &text, &style, area);
        }

        let mut y = area.bottom() - 2.0 * step;
        writer.text([area.x, y], 0.0, "Not for diagnostic use", &style, area);
        let number = format!("Page {} of {}", page + 1, self.pages());
        writer.text([area.right(), y], 1.0, &number, &style, area);
        y += step;
        let scales: Vec<Scale> = self.scales(page).collect();
        let all = |scale| scales.iter().all(|s| *s == scale);
        let true_size = self.layout.scaling == Scaling::TrueSize && !all(Scale::Unknown);
        let text = match () {
            () if !true_size => "Images are not to scale",
            () if self.on_page(page).any(|(p, _)| p.header.by_hand) => {
                "True size only as good as the calibration by hand"
            }
            () if all(Scale::True) => "True size: 1 mm on paper is 1 mm in the patient",
            () if all(Scale::TrueAtDetector) => "True size at the detector, not in the patient",
            () => "True size, except where an image says otherwise",
        };
        let mut width = area.width;
        if true_size {
            // Shows whether the paper came out as it should.
            let label = "50 mm";
            width -= CONTROL + writer.texts.width(label, SIZE) + 4.0;
            writer.bar(
                [area.right() - CONTROL, y + step * 0.75],
                CONTROL,
                ink,
                false,
            );
            let at = [area.right() - CONTROL - 1.5, y];
            writer.text(at, 1.0, label, &style, area);
        }
        let text = shorten(writer.texts, text, SIZE, width);
        writer.text([area.x, y], 0.0, &text, &style, area);
        writer.ops
    }
}

/// As many images on each page as there is room for, and never those of two patients.
fn in_pages(pictures: &[Picture], room: usize) -> Vec<Range<usize>> {
    let mut pages: Vec<Range<usize>> = Vec::new();
    for (i, picture) in pictures.iter().enumerate() {
        match pages.last_mut() {
            Some(page) if page.len() < room && owner(&pictures[page.start]) == owner(picture) => {
                page.end = i + 1;
            }
            _ => pages.push(i..i + 1),
        }
    }
    pages
}

/// Cells in reading order. None when they are too small.
fn split(area: Rect, grid: Grid, gap: f64) -> Option<Vec<Rect>> {
    let [columns, rows] = [grid.columns(), grid.rows()].map(f64::from);
    let width = (area.width - gap * (columns - 1.0)) / columns;
    let height = (area.height - gap * (rows - 1.0)) / rows;
    if !(width >= LEAST && height >= LEAST) {
        return None;
    }
    let cell = |row: u32, column: u32| Rect {
        x: area.x + f64::from(column) * (width + gap),
        y: area.y + f64::from(row) * (height + gap),
        width,
        height,
    };
    let row = |row| (0..grid.columns()).map(move |column| cell(row, column));
    Some((0..grid.rows()).flat_map(row).collect())
}

/// Images to load at the same time: no more than there are threads, and large ones alone.
fn batches<'a, 'b>(
    mut cells: &'a [(&'b Picture, Rect)],
    threads: usize,
) -> impl Iterator<Item = &'a [(&'b Picture, Rect)]> {
    /// Bytes. Decoding needs up to three times the room of the pixels.
    const ROOM: u64 = 160 << 20;
    let bytes = |p: &Picture| 12 * u64::from(p.header.width) * u64::from(p.header.height);
    std::iter::from_fn(move || {
        let mut sum = 0;
        let fits = |(picture, _): &&(&Picture, Rect)| {
            sum += bytes(picture);
            sum <= ROOM
        };
        let count = cells.iter().take(threads).take_while(fits).count();
        let (batch, rest) = cells.split_at(count.max(1).min(cells.len()));
        cells = rest;
        (!batch.is_empty()).then_some(batch)
    })
}

type Loaded = std::result::Result<Arc<LoadedFrame>, &'static str>;

/// The images, or what is written in their place.
fn load(
    cells: &[(&Picture, Rect)],
    source: &dyn FrameSource,
    cancel: &CancelToken,
) -> Result<Vec<Loaded>> {
    let one = |picture: &Picture| -> Result<Loaded> {
        if let Some(maker) = &picture.maker {
            // It looks at the files itself.
            return match maker.make(source, cancel) {
                Ok(l) => Ok(Ok(Arc::new(l))),
                Err(LoadError::Cancelled) => Err(Error::Cancelled),
                Err(_) => Ok(Err("This image cannot be made")),
            };
        }
        match source.decode(&picture.source, cancel) {
            // The page was planned with this patient, and with this spacing.
            Ok(l) if *l.header != *picture.header => Ok(Err("Left out: the file has changed")),
            Ok(l) => Ok(Ok(Arc::new(l))),
            Err(LoadError::Cancelled) => Err(Error::Cancelled),
            Err(_) => Ok(Err("This image cannot be read")),
        }
    };
    std::thread::scope(|scope| {
        let one = &one;
        let mut started = Vec::new();
        for (picture, _) in cells {
            let picture: &Picture = picture;
            started.push(scope.spawn(move || one(picture)));
        }
        // A decoder that panics is a file that cannot be read.
        let done = started.into_iter().map(|thread| {
            thread
                .join()
                .unwrap_or(Ok(Err("This image cannot be read")))
        });
        done.collect()
    })
}
