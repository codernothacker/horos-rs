//! Pages for DICOM printers. What goes over the network is in `viewer-dicom-print`; here a
//! page becomes one image, with everything that the preview shows.

use super::printer::{Note, Output, PerSheet, Printer};
use super::work::grey_of;
use std::sync::Arc;
use std::time::Duration;
use viewer_dicom_print::{
    Color, Error as Trouble, Failed, Job, Page, Printed, Printer as Settings, Stop,
};
use viewer_engine::CancelToken;
use viewer_film::{Band, Error, Paper, Result, Surface};

/// A film is ready after half a minute or so. Nobody waits for a whole queue.
const WAIT: Duration = Duration::from_secs(60);

/// A film of a DICOM printer. A square one has a direction too.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub settings: Arc<Settings>,
    pub landscape: bool,
}

/// It stops as soon as the token is cancelled.
pub fn stop(cancel: &CancelToken) -> Stop {
    let cancel = cancel.clone();
    Arc::new(move || cancel.is_cancelled())
}

/// The printer with its film, for the preview. It is not asked.
pub fn printer(settings: Arc<Settings>, landscape: bool) -> Result<Printer, String> {
    settings.check()?;
    let [width, height] = settings.film.size();
    let size = if landscape {
        [height, width]
    } else {
        [width, height]
    };
    let mut paper = Paper::new(size);
    paper.printable = paper.printable.inset(settings.edge);
    // The page is as large as what the printer reaches, so that it neither cuts nor shrinks.
    let per_mm = settings.dpi / 25.4;
    let reached = [paper.printable.width, paper.printable.height];
    let surface = Surface {
        origin: [paper.printable.x, paper.printable.y],
        dpi: [settings.dpi; 2],
        size: reached.map(|mm| ((mm * per_mm).floor() as u32).max(1)),
    };
    Ok(Printer {
        name: settings.name.clone(),
        paper,
        surface,
        percent: None,
        per_sheet: PerSheet::Known(1),
        setup: Vec::new(),
        dicom: Some(Sheet {
            settings,
            landscape,
        }),
    })
}

/// A page on its way.
struct Sending {
    job: Job,
    sheet: Sheet,
    surface: Surface,
    exact: bool,
    dots: Vec<u8>,
}

/// Connects. `exact` is for pages in true size.
pub fn open(
    printer: &Printer,
    sheet: &Sheet,
    exact: bool,
    cancel: &CancelToken,
) -> Result<Box<dyn Output>, String> {
    let job = Job::open(&sheet.settings, stop(cancel)).map_err(|e| match e.error {
        Trouble::Cancelled => Error::Cancelled.to_string(),
        _ => e.to_string(),
    })?;
    Ok(Box::new(Sending {
        job,
        sheet: sheet.clone(),
        surface: printer.surface,
        exact,
        dots: Vec::new(),
    }))
}

fn trouble(e: Failed) -> Error {
    match e.error {
        Trouble::Cancelled => Error::Cancelled,
        _ => Error::Output(e.to_string()),
    }
}

impl Output for Sending {
    fn surface(&self) -> Surface {
        self.surface
    }

    fn begin_page(&mut self) -> Result<()> {
        self.dots.clear();
        Ok(())
    }

    fn band(&mut self, band: &Band) -> Result<()> {
        match self.sheet.settings.color {
            Color::Rgb => self.dots.extend_from_slice(band.rgb),
            Color::Grey => {
                let dots = band.rgb.as_chunks::<3>().0;
                self.dots.extend(dots.iter().map(|dot| grey_of(*dot)));
            }
        }
        Ok(())
    }

    fn end_page(&mut self) -> Result<()> {
        let size = self.surface.size;
        let page = Page {
            size,
            dots: std::mem::take(&mut self.dots),
            width: (self.exact).then(|| f64::from(size[0]) / self.surface.dpi[0] * 25.4),
            landscape: self.sheet.landscape,
        };
        self.job.page(page).map_err(trouble)
    }

    fn finish(self: Box<Self>) -> Result<Vec<Note>> {
        let done = self.job.finish(WAIT).map_err(trouble)?;
        let (warns, text) = match done.printed {
            Printed::Done => (false, "The printer says that all of them are printed."),
            Printed::Working => (
                true,
                "The printer is still at work. Look there whether all pages come out.",
            ),
            Printed::Unknown => (
                true,
                "The printer does not tell whether they are printed. Look there whether all \
                 pages come out.",
            ),
        };
        let mut notes = vec![Note {
            warns,
            text: text.into(),
        }];
        notes.extend(done.notes.iter().map(|n| Note {
            warns: true,
            text: n.to_string(),
        }));
        Ok(notes)
    }
}
