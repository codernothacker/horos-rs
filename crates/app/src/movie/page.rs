//! The tab: which images, how they look, and the way into a file.

use super::capture::{self, Stored};
use super::work::{self, DPI, Format, Names, Saved, Size, Sizes, Target, Trouble};
use super::{Answer, Captures, Height, Settings, files};
use crate::feature::{Command, Fate, FeatureContext, Kind, Request, titled};
use crate::films;
use crate::handout::Copied;
use crate::made::Made;
use crate::mail;
use crate::pacs::widgets::{self, count, hint, main_button, title, warn};
use crate::print::{Collected, Images, Order, Place, What, collect, typesetter, with_rois};
use crate::roi::{InLibrary, Rois, Settings as RoiSettings, Sheet};
use crate::tasks::{Message, Post};
use crate::theme;
use crate::viewer::{OVERLAY, SavedPicture, SavedView};
use crate::volume3d::with_extension;
use eframe::egui::{
    self, Color32, ColorImage, DragValue, FontDefinitions, Frame, Margin, Rect, Role, ScrollArea,
    Slider, TextureHandle, TextureOptions, Ui, ViewportId, WidgetInfo, pos2, vec2,
};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_engine::{CancelToken, Grid, Identity};
use viewer_film::{Error, Film, Layout, Picture};
use viewer_library::{FilesHeld, Library, SeriesId, SeriesRow, StudyId, StudyRow};
use viewer_types::FrameRef;
use viewer_video::encode::{RATES, SIDES};

const JPEG_LOSES: &str = "JPEG loses quality: the files are smaller, but the pixels are not \
     exactly those of the image. PNG and TIFF keep them.";
/// The place of an image that no viewer shows, in points.
const USUAL: [f64; 2] = [768.0; 2];
/// Horos has this one when nothing says the speed.
const USUAL_RATE: f64 = 10.0;

pub enum Step {
    Encoder(Result<(), String>),
    Collecting(u32, usize, usize),
    Collected(
        u32,
        Box<Result<(Collected, Vec<StudyRow>), String>>,
        Result<Arc<Sheet>, String>,
    ),
    Preview((u32, usize), viewer_film::Result<ColorImage>),
    Picked(Option<PathBuf>),
    Progress(usize),
    Done(Result<Saved, Trouble>),
    /// Pictures that went into the study, and their new series.
    Stored(Result<Stored, String>, Vec<(StudyId, SeriesId)>),
}

/// How a viewer shows the series.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub view: SavedView,
    /// Images in a second, as it plays them.
    pub rate: f64,
    /// The image in front in all phases of a series in time, one after the other.
    pub slice: Vec<FrameRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pictures {
    Range,
    /// One slice in all phases.
    Slice,
    KeyImages,
    WithRois,
    KeysAndRois,
}

/// Which images there are to choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    /// The one that was in front in the viewer.
    Image,
    /// All windows of the viewer as one picture.
    Windows,
    Series,
    Study,
}

/// All that the film depends on.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    images: u32,
    pub extent: Extent,
    pub pictures: Pictures,
    /// From 1, as in the viewer.
    pub first: usize,
    pub last: usize,
    pub every: usize,
    pub height: Height,
    pub text: bool,
    pub overlays: bool,
    pub rois: bool,
    pub patient: bool,
    /// Names and texts of ROIs, also without the patient. Only for pictures in the study.
    pub roi_names: bool,
    /// Also in the names of files and folders.
    pub named_files: bool,
    pub format: Format,
    pub rate: f64,
}

impl Form {
    /// What decides about the pictures, whatever becomes of them.
    fn look(&self) -> Self {
        Self {
            format: Format::default(),
            rate: 0.0,
            named_files: false,
            ..self.clone()
        }
    }

    /// Names and texts of ROIs are in the pictures.
    fn names_rois(&self) -> bool {
        self.patient || self.roi_names
    }
}

struct Running {
    cancel: CancelToken,
    done: usize,
    all: usize,
}

type Drawn = ((u32, usize), TextureHandle);

/// What a tab begins with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Purpose {
    Movie,
    /// Pictures as files, in this format.
    Images(Format),
    /// Pictures as DICOM images in their study. These are chosen at first.
    Study(Extent, Pictures),
}

pub struct MoviePage {
    pub number: u32,
    /// Of the tab.
    pub title: String,
    /// Something was chosen here that is in no file and in no study yet.
    touched: bool,
    purpose: Purpose,
    pub study: StudyId,
    /// None for a study of the list.
    series: Option<SeriesId>,
    /// The pictures are read as long as the tab is open.
    _held: FilesHeld,
    /// The studies that the pictures belong to, for the names of files.
    rows: Vec<StudyRow>,
    /// What the images were collected for.
    asked: (Extent, bool),
    shown: Option<Shown>,
    /// Pictures of a window for volumes, instead of images of the study.
    made: Option<Arc<Made>>,
    post: Post<Answer>,
    writing: Arc<()>,
    /// None until Windows was asked.
    encoder: Option<Result<(), String>>,
    fonts: FontDefinitions,
    images: Arc<Images>,
    /// Number of the images that are asked for, to know old answers.
    orders: u32,
    collecting: Option<(CancelToken, usize, usize)>,
    collected: Option<Result<Collected, String>>,
    sheet: Option<Result<Arc<Sheet>, String>>,
    /// ROIs that are not as in the film any more.
    changed: usize,
    in_viewer: bool,
    renew: bool,
    pub form: Form,
    film: Option<(Form, Result<Arc<Film>, String>)>,
    films: u32,
    /// The picture that is looked at, from 0.
    pub at: usize,
    drawing: Option<((u32, usize), CancelToken)>,
    drawn: Option<Drawn>,
    not_drawn: Option<((u32, usize), String)>,
    /// The pictures go into an e-mail.
    pub for_mail: bool,
    mail_folder: Option<PathBuf>,
    pub written_for_mail: Option<mail::Pictures>,
    pub wants_file: bool,
    pub picking: bool,
    running: Option<Running>,
    pub report: Option<Result<Saved, Trouble>>,
    /// What became of pictures for the study.
    pub stored: Option<Result<Stored, String>>,
    /// The new series, for sending them.
    pub new_series: Vec<(StudyId, SeriesId)>,
    /// The dialog for sending opens once they are there.
    pub then_send: bool,
    /// Of the new series, when it was typed.
    pub series_name: String,
    /// The new images become key images.
    pub mark: bool,
    /// For the clipboard: nothing is seen of the page, and the picture is not put on the screen.
    pub for_copy: bool,
    copied: Option<ColorImage>,
    pub wrong: Option<String>,
}

impl Drop for MoviePage {
    fn drop(&mut self) {
        self.cancel();
        if let Some((cancel, ..)) = &self.collecting {
            cancel.cancel();
        }
        if let Some((_, cancel)) = &self.drawing {
            cancel.cancel();
        }
    }
}

impl MoviePage {
    pub fn is_for_files(&self) -> bool {
        matches!(self.purpose, Purpose::Images(_))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        number: u32,
        purpose: Purpose,
        study: StudyId,
        series: Option<SeriesId>,
        shown: Option<Shown>,
        sheet: Option<Sheet>,
        made: Option<Arc<Made>>,
        post: Post<Answer>,
        writing: Arc<()>,
        cx: &FeatureContext,
    ) -> Self {
        let Settings {
            format,
            height,
            text,
            overlays,
        } = match purpose {
            Purpose::Movie => cx.settings.movie.clone(),
            Purpose::Images(format) => Settings {
                format,
                ..cx.settings.images.clone()
            },
            Purpose::Study(..) => {
                let Captures {
                    height,
                    text,
                    overlays,
                } = cx.settings.captures;
                Settings {
                    format: Format::Png,
                    height,
                    text,
                    overlays,
                }
            }
        };
        // Without a viewer there is no screen to compare with.
        let height = match purpose {
            Purpose::Images(_) | Purpose::Study(..) if shown.is_none() => Height::File,
            _ => height,
        };
        let extent = match (purpose, series) {
            (_, None) => Extent::Study,
            (Purpose::Study(Extent::Image | Extent::Windows, _), _) if shown.is_none() => {
                Extent::Series
            }
            (Purpose::Study(extent, _), _) => extent,
            (Purpose::Images(_), Some(_)) if shown.is_some() => Extent::Image,
            _ => Extent::Series,
        };
        let rois = &cx.settings.viewer.rois;
        let kind = match purpose {
            Purpose::Movie => "Movie Export",
            Purpose::Images(_) => "Export Images",
            Purpose::Study(..) => "Save as DICOM",
        };
        let mut page = Self {
            number,
            title: titled(kind, cx.services.library, study),
            touched: false,
            purpose,
            rows: Vec::new(),
            _held: cx.services.library.hold_files(),
            asked: (extent, true),
            study,
            series,
            post,
            writing,
            encoder: None,
            fonts: FontDefinitions::default(),
            images: Arc::default(),
            orders: 0,
            collecting: None,
            collected: None,
            changed: 0,
            in_viewer: false,
            renew: false,
            form: Form {
                images: 0,
                extent,
                pictures: match purpose {
                    Purpose::Study(_, pictures) => pictures,
                    _ => Pictures::Range,
                },
                first: 1,
                last: usize::MAX,
                every: 1,
                height,
                text,
                overlays,
                rois: made.is_some() || sheet.as_ref().map_or(rois.shown, |s| s.shown),
                patient: false,
                roi_names: matches!(purpose, Purpose::Study(..)),
                named_files: false,
                format,
                rate: shown.as_ref().map_or(0.0, |s| s.rate),
            },
            sheet: sheet.map(|s| Ok(Arc::new(s))),
            shown,
            made,
            film: None,
            films: 0,
            at: 0,
            drawing: None,
            drawn: None,
            not_drawn: None,
            for_mail: false,
            mail_folder: None,
            written_for_mail: None,
            wants_file: false,
            picking: false,
            running: None,
            report: None,
            stored: None,
            new_series: Vec::new(),
            then_send: false,
            series_name: String::new(),
            mark: false,
            for_copy: false,
            copied: None,
            wrong: None,
        };
        match purpose {
            Purpose::Movie => {
                page.work(cx, "movie-encoder", || Step::Encoder(work::encoder()));
            }
            Purpose::Images(_) | Purpose::Study(..) => page.encoder = Some(Ok(())),
        }
        page.collect(cx);
        page
    }

    /// Runs on another thread and answers this tab.
    fn work(
        &mut self,
        cx: &FeatureContext,
        name: &str,
        job: impl FnOnce() -> Step + Send + 'static,
    ) {
        let (post, number) = (self.post.clone(), self.number);
        let started = cx.services.tasks.detached(name, move |_| {
            post.send(Answer(number, job()));
        });
        if let Err(e) = started {
            self.wrong = Some(e);
        }
    }

    // State

    pub fn film(&self) -> Option<&Arc<Film>> {
        self.film.as_ref()?.1.as_ref().ok()
    }

    pub fn is_movie(&self) -> bool {
        self.purpose == Purpose::Movie
    }

    /// The pictures become images of the study.
    pub fn is_for_study(&self) -> bool {
        matches!(self.purpose, Purpose::Study(..))
    }

    /// What becomes of its place when another page is asked for.
    pub fn fate(&self, new: &Self) -> Fate {
        let kind = |p: &Self| (std::mem::discriminant(&p.purpose), p.for_mail);
        if kind(self) != kind(new) || self.running.is_some() || self.picking {
            return Fate::Stays;
        }
        let same = self.study == new.study
            && self.made.is_none()
            && new.made.is_none()
            && self.purpose == new.purpose
            && (self.series, &self.shown) == (new.series, &new.shown);
        let is_done = matches!(self.report, Some(Ok(_))) || matches!(self.stored, Some(Ok(_)));
        match () {
            _ if self.touched && same => Fate::IsTheOne,
            _ if self.touched => Fate::Stays,
            _ if is_done || self.study == new.study && self.made.is_none() => Fate::Goes,
            _ => Fate::Stays,
        }
    }

    fn noun(&self) -> &'static str {
        if self.is_movie() { "movie" } else { "pictures" }
    }

    /// Images in the film.
    pub fn count(&self) -> usize {
        self.film().map_or(0, |f| f.pages())
    }

    fn collected(&self) -> Option<&Collected> {
        self.collected.as_ref()?.as_ref().ok()
    }

    /// Images of the series, also those that cannot be read.
    pub fn images(&self) -> usize {
        self.collected()
            .map_or(0, |c| c.pictures.len() + c.lost.len())
    }

    pub fn progress(&self) -> Option<[usize; 2]> {
        self.running.as_ref().map(|r| [r.done, r.all])
    }

    pub fn trouble(&self) -> Option<&str> {
        match (&self.collected, &self.film) {
            (Some(Err(e)), _) | (_, Some((_, Err(e)))) => Some(e),
            _ => self.not_drawn.as_ref().map(|n| n.1.as_str()),
        }
    }

    pub fn settled(&self) -> bool {
        let seen = self.drawn.as_ref().is_some_and(|d| d.0 == self.of());
        self.encoder.is_some()
            && self.collecting.is_none()
            && !self.renew
            && self.asked == self.wanted()
            && self.drawing.is_none()
            && self.running.is_none()
            && (seen || self.trouble().is_some())
    }

    pub fn state(&self) -> String {
        format!(
            "{} images, reading {}, drawing {}, writing {:?}",
            self.count(),
            self.collecting.is_some(),
            self.drawing.is_some(),
            self.progress()
        )
    }

    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.cancel();
        }
    }

    fn of(&self) -> (u32, usize) {
        (self.films, self.at)
    }

    /// The film is that of the choices.
    pub fn ready(&self) -> bool {
        self.film.as_ref().is_some_and(|f| f.0 == self.form.look())
            && self.film().is_some()
            && self.collecting.is_none()
            && self.changed == 0
            && !self.renew
            && self.asked == self.wanted()
            && self.running.is_none()
            && !self.picking
    }

    /// The images, and whether enlarged ones stay enlarged.
    fn wanted(&self) -> (Extent, bool) {
        (self.form.extent, self.form.height != Height::File)
    }

    fn tile(&self) -> Option<SavedPicture> {
        let view = &self.shown.as_ref()?.view;
        let pictures = view.pictures();
        let any = matches!(self.form.extent, Extent::Study | Extent::Windows);
        let of_series = |p: &&SavedPicture| any || Some(p.series) == self.series;
        let active = pictures.get(view.active()).and_then(Option::as_ref);
        let mut all = active.into_iter().chain(pictures.iter().flatten());
        all.find(of_series).cloned()
    }

    /// Rows and columns of images that the viewer shows, when it is more than one.
    pub fn windows(&self) -> Option<[u32; 2]> {
        let view = &self.shown.as_ref()?.view;
        let tiles = view.pictures();
        let images = tiles.iter().flatten().map(|p| p.images);
        let most = |i| images.clone().map(|n| n[i]).max().unwrap_or(1);
        let [rows, columns] = view.grid();
        let all = [rows * most(0), columns * most(1)];
        (all[0] * all[1] > 1).then_some(all)
    }

    /// Pixels of the pictures: the place of the image in the viewer, and a line below it.
    pub fn size(&self) -> Size {
        let tile = self.tile();
        let points = tile.as_ref().and_then(|t| t.points).unwrap_or(USUAL);
        let mut points = points.map(|n| n.clamp(200.0, 3000.0));
        let screen = tile.map_or([1.0; 2], |t| t.viewport.size());
        let below = Film::BELOW / 25.4 * DPI;
        let mut most = [4096.0, 2304.0];
        let one = points[0];
        if let (Extent::Windows, Some([rows, columns])) = (self.form.extent, self.windows()) {
            points = [points[0] * f64::from(columns), points[1] * f64::from(rows)];
            most = [8192.0; 2];
        }
        let high = points[1] + below;
        let scale = match self.form.height {
            Height::View if screen[0] > 1.0 => (screen[0] / one).clamp(0.5, 4.0),
            Height::View => 1.0,
            Height::File => 1.0,
            Height::P720 => 720.0 / high,
            Height::P1080 => 1080.0 / high,
        };
        // What the encoder takes.
        let scale = scale.min(most[0] / points[0]).min(most[1] / high);
        let largest = SIDES[1].max(most[1] as u32);
        let even = |n: f64| ((n * scale / 2.0).round() as u32 * 2).clamp(SIDES[0], largest);
        Size {
            pixels: [even(points[0]), even(high)],
            dpi: DPI * scale,
        }
    }

    pub fn sizes(&self) -> Sizes {
        match self.form.height {
            Height::File if self.form.extent != Extent::Windows => Sizes::OfFile,
            _ => Sizes::Same(self.size()),
        }
    }

    /// What the user has to know about the images and their ROIs.
    pub fn about(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Some(collected) = self.collected() else {
            return out;
        };
        let chosen = self.chosen(collected);
        let lost: Vec<String> = chosen
            .iter()
            .filter(|(_, p)| p.is_none())
            .map(|(place, _)| (place.place + 1).to_string())
            .collect();
        if !lost.is_empty() {
            let more = lost.len().saturating_sub(10);
            let mut text = format!(
                "Images that cannot be read: {}",
                lost[..lost.len().min(10)].join(", ")
            );
            if more > 0 {
                text += &format!(" and {more} more");
            }
            let where_ = if self.is_movie() {
                "The movie says so in their places."
            } else if self.is_for_study() {
                "They are left out."
            } else {
                "Their pictures say so."
            };
            out.push(format!("{text}. {where_}"));
        }
        out.extend(collected.notes.iter().cloned());
        match &self.sheet {
            Some(Err(why)) if self.form.rois => {
                out.push(format!(
                    "The ROIs of the study cannot be read, so none is in the {}: {why}",
                    self.noun()
                ));
            }
            Some(Ok(sheet)) if self.form.rois => {
                let drawings = || {
                    let of = |(_, p): &(Place, Option<usize>)| Some(&collected.drawings[(*p)?]);
                    chosen.iter().filter_map(of).flat_map(|d| d.iter())
                };
                if !self.form.names_rois() {
                    let texts = drawings().filter(|d| d.is_text).count();
                    let names = drawings().filter(|d| !d.is_text && d.has_name()).count();
                    if texts > 0 {
                        out.push(format!(
                            "{} left out, because the text may name the patient.",
                            count(texts, "text ROI is", "text ROIs are")
                        ));
                    }
                    if names > 0 {
                        out.push(format!(
                            "{} shown without the name.",
                            count(names, "ROI is", "ROIs are")
                        ));
                    }
                }
                if sheet.left_out > 0 {
                    out.push(format!(
                        "{} left out, because no image can show them.",
                        count(sheet.left_out, "ROI is", "ROIs are")
                    ));
                }
                out.extend(sheet.notes.iter().cloned());
            }
            _ => {}
        }
        out
    }

    /// Of the pictures that the film has.
    #[cfg(test)]
    pub fn sources(&self) -> Vec<FrameRef> {
        let all = self.collected().expect("they have been read");
        let of = |c: (Place, Option<usize>)| Some(all.pictures[c.1?].source.clone());
        self.chosen(all).into_iter().filter_map(of).collect()
    }

    /// The places in the series that are wanted, each with its picture if it can be read.
    fn chosen(&self, collected: &Collected) -> Vec<(Place, Option<usize>)> {
        let form = &self.form;
        if form.pictures == Pictures::Slice && form.extent == Extent::Series {
            return self.of_slice(collected);
        }
        chosen_of(collected, form)
    }

    /// The images of the slice in the order of time.
    fn of_slice(&self, collected: &Collected) -> Vec<(Place, Option<usize>)> {
        let slice = self.shown.iter().flat_map(|s| &s.slice);
        let read = collected.pictures.iter().zip(&collected.places);
        let read = read
            .enumerate()
            .map(|(i, (p, at))| (&p.source, (*at, Some(i))));
        let lost = collected.lost.iter().map(|(at, of)| (of, (*at, None)));
        let all: HashMap<_, _> = read.chain(lost).collect();
        slice.filter_map(|of| all.get(of).copied()).collect()
    }

    // Work

    pub fn look_at_rois(&mut self, rois: Option<&Rois>, settings: &RoiSettings) {
        self.in_viewer = rois.is_some();
        if self.renew && self.collecting.is_none() && self.collected.is_some() {
            let now = rois.and_then(|r| r.for_paper(settings));
            self.sheet = now.map(|s| Ok(Arc::new(s)));
            self.changed = 0;
            self.collected = None;
        }
        if let (Some(rois), Some(Ok(sheet))) = (rois, &mut self.sheet) {
            self.changed = rois.changed_since(sheet, settings);
        }
    }

    /// Reads the images again, with the ROIs as they are now.
    pub fn renew(&mut self) {
        self.renew = true;
    }

    fn collect(&mut self, cx: &FeatureContext) {
        self.orders += 1;
        let cancel = CancelToken::default();
        self.collecting = Some((cancel.clone(), 0, 0));
        self.renew = false;
        self.asked = self.wanted();
        let order = Order {
            study: self.study,
            shown: self.shown.as_ref().map(|s| s.view.clone()),
            what: match (self.form.extent, self.series) {
                (Extent::Image, _) => What::Image,
                (Extent::Windows, _) => What::Shown,
                (Extent::Series, Some(series)) => What::Series(series),
                _ => What::AllSeries,
            },
            every: 1,
            same_part: self.asked.1,
            shutter: cx.settings.viewer.shutter,
            smooth: cx.settings.viewer.smooth,
            made: self.made.clone(),
        };
        let number = self.orders;
        let (library, images) = (cx.services.library.clone(), Arc::clone(&self.images));
        let (post, tab) = (self.post.clone(), self.number);
        let sheet = self.sheet.clone().and_then(Result::ok);
        let settings = cx.settings.viewer.rois.clone();
        self.work(cx, "movie-images", move || {
            let read = || Sheet::read(&library, order.study, &settings).map(Arc::new);
            let sheet = match order.made {
                Some(_) => Ok(Arc::default()),
                None => sheet.map_or_else(read, Ok),
            };
            let mut last = Instant::now();
            let mut progress = |done, total| {
                if last.elapsed() > Duration::from_millis(100) {
                    last = Instant::now();
                    post.send(Answer(tab, Step::Collecting(number, done, total)));
                }
            };
            let rois = sheet.as_deref().ok();
            let all = collect(&library, &*images, &order, rois, &cancel, &mut progress);
            let all = all.map(|all| {
                let places = all.places.iter().chain(all.lost.iter().map(|l| &l.0));
                let studies: BTreeSet<_> = places.filter_map(|p| p.study).collect();
                let row = |s| library.separate_study(s).ok().flatten();
                let rows = studies.into_iter().filter_map(row).collect();
                (all, rows)
            });
            Step::Collected(number, Box::new(all), sheet)
        });
    }

    /// Before each frame.
    pub fn logic(&mut self, cx: &FeatureContext) {
        if self.renew && self.collected.is_none() && self.collecting.is_none() {
            self.collect(cx);
        }
        if self.asked != self.wanted() && self.collecting.is_none() {
            self.renew = true;
        }
        let images = self.images();
        if images > 0 && self.form.extent == Extent::Series && !self.renew {
            let form = &mut self.form;
            form.last = form.last.clamp(1, images);
            form.first = form.first.clamp(1, form.last);
            form.every = form.every.clamp(1, images);
        }
        self.form.images = self.orders;
        if let Some(collected) = self.collected()
            && self.film.as_ref().is_none_or(|f| f.0 != self.form.look())
        {
            let film = self.make(collected);
            self.film = Some((self.form.look(), film));
            self.films += 1;
            self.not_drawn = None;
            (self.report, self.stored) = (None, None);
            self.at = self.at.min(self.count().saturating_sub(1));
        }
    }

    fn make(&self, collected: &Collected) -> Result<Arc<Film>, String> {
        let form = &self.form;
        let ready = with_rois(collected, form.rois, form.names_rois());
        let any = ready.first().ok_or("No image can be read.")?;
        let picture = |(place, picture): (Place, Option<usize>)| match picture {
            Some(i) => ready.get(i).cloned(),
            None => {
                let lost = collected.lost.iter().find(|l| l.0 == place)?;
                // Its file cannot be read, and the picture will say that.
                Some(Picture {
                    source: lost.1.clone(),
                    maker: None,
                    marks: [].into(),
                    withheld: 0,
                    ..any.clone()
                })
            }
        };
        let pictures: Vec<Picture> = self
            .chosen(collected)
            .into_iter()
            .filter_map(picture)
            .collect();
        let layout = Layout {
            identity: match form.patient {
                true => Identity::Show,
                // Nobody knows where these pictures go.
                false if self.for_mail || self.for_copy => Identity::HideAll,
                false => Identity::Hide,
            },
            text: form.text,
            overlays: form.overlays.then_some(OVERLAY),
            ..Layout::default()
        };
        let film = match (form.extent, self.windows()) {
            (Extent::Windows, Some([rows, columns])) => {
                let layout = Layout {
                    grid: Grid::new(rows, columns),
                    gap: 0.5,
                    ..layout
                };
                Film::windows(self.size().mm(), layout, pictures)
            }
            _ => Film::pictures(self.size().mm(), layout, pictures),
        };
        film.map(Arc::new).map_err(|e| match e {
            Error::Empty => match form.pictures {
                Pictures::WithRois => "No image has ROIs.",
                Pictures::KeyImages => "There are no key images.",
                Pictures::KeysAndRois => "There are no key images and no images with ROIs.",
                _ => "There are no images to export.",
            }
            .into(),
            e => e.to_string(),
        })
    }

    pub fn receive(&mut self, step: Step, cx: &FeatureContext) {
        match step {
            Step::Encoder(found) => {
                if found.is_err() {
                    self.form.format = Format::Png;
                }
                self.encoder = Some(found);
            }
            Step::Collecting(number, done, all) => {
                if let Some(c) = self.collecting.as_mut().filter(|_| number == self.orders) {
                    (c.1, c.2) = (done, all);
                }
            }
            Step::Collected(number, found, sheet) => {
                if number == self.orders {
                    let collected = found.map(|(collected, rows)| {
                        self.rows = rows;
                        collected
                    });
                    self.collecting = None;
                    if let Ok(collected) = &collected
                        && self.form.rate <= 0.0
                    {
                        self.form.rate = rate_of(collected);
                    }
                    self.collected = Some(collected);
                    // The ROIs of the study are on its images and not on those of a window.
                    self.sheet = self.made.is_none().then_some(sheet);
                    self.film = None;
                }
            }
            Step::Preview(of, image) => {
                self.drawing = None;
                match image {
                    _ if of.0 != self.films => {}
                    Ok(image) if self.for_copy => self.copied = Some(image),
                    Ok(image) => {
                        let ctx = cx.services.tasks.bus.ctx();
                        let name = format!("movie-{}", self.number);
                        let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
                        self.drawn = Some((of, texture));
                    }
                    Err(Error::Cancelled) => {}
                    Err(e) => self.not_drawn = Some((of, e.to_string())),
                }
            }
            Step::Picked(path) => {
                self.picking = false;
                if let Some(path) = path {
                    self.save_to(path, cx);
                }
            }
            Step::Progress(done) => {
                if let Some(running) = &mut self.running {
                    running.done = done;
                }
            }
            Step::Stored(stored, new) => {
                self.new_series = new;
                if std::mem::take(&mut self.then_send) && stored.is_ok() {
                    self.send(cx);
                }
                self.running = None;
                self.touched &= stored.is_err();
                self.stored = Some(stored);
            }
            Step::Done(report) => {
                self.running = None;
                if let Err(Trouble::NoEncoder(why)) = &report {
                    self.encoder = Some(Err(why.clone()));
                    self.form.format = Format::Png;
                }
                if let Some(folder) = self.mail_folder.take() {
                    match &report {
                        Ok(saved) => {
                            self.written_for_mail = Some(mail::Pictures {
                                folder,
                                identified: self.form.patient || self.form.named_files,
                                missing: saved.missing,
                            });
                        }
                        Err(_) => mail::remove(&folder),
                    }
                }
                self.touched &= report.is_err();
                self.report = Some(report);
            }
        }
    }

    /// The only picture, for the clipboard, with what has to be said about it. Call it until it
    /// says something.
    pub fn copy(&mut self, cx: &FeatureContext) -> Option<Result<Copied, String>> {
        if let Some(image) = self.copied.take() {
            return Some(Ok(self.as_copied(image)));
        }
        if self.collecting.is_none()
            && let Some(why) = self.trouble()
        {
            return Some(Err(format!("Nothing was copied. {why}")));
        }
        self.fonts = cx
            .services
            .tasks
            .bus
            .ctx()
            .fonts(|f| f.definitions().clone());
        if self.collecting.is_none() {
            self.draw(cx);
        }
        None
    }

    fn as_copied(&self, image: ColorImage) -> Copied {
        let [width, height] = image.resolution();
        let place = self.collected().and_then(|c| c.places.first());
        let number = place.map_or(1, |p| p.place + 1);
        let whose = match self.form.patient {
            true => "Copied WITH the name and ID of the patient",
            false => "Copied without the patient's name, dates and descriptions",
        };
        let mut text = format!("{whose}: image {number}, {width} x {height} pixels.");
        for note in self.about() {
            text += &format!(" {note}");
        }
        if !self.form.patient {
            text += " Names that are part of the image itself are still in it.";
        }
        Copied {
            image: Arc::new(image),
            text,
        }
    }

    /// Draws the picture that is looked at, one at a time.
    fn draw(&mut self, cx: &FeatureContext) {
        let of = self.of();
        let Some(film) = self.film().cloned() else {
            return;
        };
        let failed = self.not_drawn.as_ref().is_some_and(|n| n.0 == of);
        if failed || self.drawn.as_ref().is_some_and(|d| d.0 == of) || self.running.is_some() {
            return;
        }
        if let Some((now, cancel)) = &self.drawing {
            if now.0 != of.0 {
                cancel.cancel();
            }
            return;
        }
        let cancel = CancelToken::default();
        self.drawing = Some((of, cancel.clone()));
        let (images, fonts) = (Arc::clone(&self.images), self.fonts.clone());
        let sizes = self.sizes();
        self.work(cx, "movie-preview", move || {
            let mut texts = typesetter(fonts);
            let size = sizes.of(&film, of.1);
            let drawn = work::draw(&film, of.1, size, &*images, &mut texts, &cancel);
            let pixels = size.pixels.map(|n| n as usize);
            Step::Preview(of, drawn.map(|(rgb, _)| ColorImage::from_rgb(pixels, &rgb)))
        });
    }

    /// The study that files are named after: that of the pictures themselves, which can have
    /// been merged into the one that is open. None when they are of several, and unless it was
    /// chosen.
    fn study(&self, chosen: &[(Place, Option<usize>)]) -> Option<&StudyRow> {
        let first = chosen.first()?.0.study?;
        let one = chosen.iter().all(|c| c.0.study == Some(first));
        let mut rows = self.rows.iter().filter(|_| one && self.form.named_files);
        rows.find(|r| r.id == first)
    }

    /// The name that the dialog begins with, for a file. None when a folder is made.
    pub fn file_name(&self) -> Option<String> {
        if self.form.format == Format::Mp4 {
            return Some("Movie.mp4".into());
        }
        if self.names() != Names::One {
            return None;
        }
        let place = self.collected().map(|c| self.chosen(c));
        let place = place.and_then(|c| Some(c.first()?.0.place + 1));
        let study = self.collected().and_then(|c| self.study(&self.chosen(c)));
        let name = study.map_or("Image".into(), files::of_study);
        let extension = self.form.format.extension();
        Some(format!("{name} {:04}.{extension}", place.unwrap_or(1)))
    }

    /// What the files will be called. Nobody is named unless it was chosen.
    pub fn names(&self) -> Names {
        let Some(collected) = self.collected().filter(|_| !self.is_movie()) else {
            return Names::Movie;
        };
        let chosen = self.chosen(collected);
        let of_windows = self.form.extent == Extent::Windows;
        if chosen.len() == 1 || of_windows && self.count() == 1 {
            return Names::One;
        }
        let named = self.form.named_files;
        let study = self.study(&chosen);
        let folder = study.map_or("Images".into(), files::of_study);
        let extension = self.form.format.extension();
        if of_windows {
            // One for each patient.
            let name = |n| PathBuf::from(format!("Windows {n:04}.{extension}"));
            return Names::Images(folder, (1..=self.count()).map(name).collect());
        }
        let name = |(place, _): (Place, Option<usize>)| {
            let file = format!("Image {:04}.{extension}", place.place + 1);
            let series = collected.series.get(place.part);
            let about = |s| files::of_series(place.part, s, named);
            match series.filter(|_| collected.series.len() > 1).map(about) {
                Some(folder) => PathBuf::from(folder).join(file),
                None => file.into(),
            }
        };
        Names::Images(folder, chosen.into_iter().map(name).collect())
    }

    /// The button, before the user is asked for a file.
    pub fn start(&mut self, cx: &FeatureContext) {
        cx.services.ask(Request::SaveSettings);
        if self.is_for_study() {
            return self.save_in_study(cx);
        }
        if !self.for_mail {
            self.wants_file = true;
            return;
        }
        match mail::new_folder() {
            Ok(folder) => {
                let to = match self.file_name() {
                    Some(name) => folder.join(name),
                    None => folder.clone(),
                };
                self.save_to(to, cx);
                self.mail_folder = Some(folder);
            }
            Err(e) => self.wrong = Some(e),
        }
    }

    fn settings(&self) -> Settings {
        Settings {
            format: self.form.format,
            height: self.form.height,
            text: self.form.text,
            overlays: self.form.overlays,
        }
    }

    /// The name of the new series, unless another one was typed.
    pub fn usual_name(&self) -> String {
        let series = self.collected().and_then(|c| match &c.series[..] {
            [(_, name)] if !name.trim().is_empty() => Some(name.trim().to_owned()),
            _ => None,
        });
        let single = self.form.extent == Extent::Image;
        let what = match self.form.pictures {
            _ if self.form.extent == Extent::Windows => "All windows",
            _ if single => "Picture",
            Pictures::KeyImages => "Key images",
            Pictures::WithRois => "Images with ROIs",
            Pictures::KeysAndRois => "ROIs and Key Images",
            Pictures::Range | Pictures::Slice => "Pictures",
        };
        match series {
            Some(series) => format!("{what}: {series}"),
            None => what.into(),
        }
    }

    /// The pictures as new images of the study. Nothing is replaced.
    pub fn save_in_study(&mut self, cx: &FeatureContext) {
        (self.stored, self.wrong) = (None, None);
        self.new_series.clear();
        let film = self.film().cloned().filter(|_| self.ready());
        let (Some(film), Some(collected)) = (film, self.collected()) else {
            self.wrong = Some("The images have changed. Look at them, and save again.".into());
            return;
        };
        let (names, rois) = (self.form.names_rois(), self.form.rois);
        let image = |(place, i): (Place, Option<usize>)| {
            let drawings = i.filter(|_| rois).and_then(|i| collected.drawings.get(i));
            let drawings = drawings.map_or(&[][..], |d| d);
            let named = |d: &crate::roi::Drawing| d.is_text || d.has_name();
            capture::Image {
                study: place.study,
                made: i.and_then(|i| collected.made.get(i)?.clone()),
                rois: drawings.iter().filter(|d| names || !d.is_text).count(),
                named: self.form.patient || names && drawings.iter().any(named),
                text: self.form.text,
                beside: Vec::new(),
            }
        };
        let mut single = self.chosen(collected).into_iter().map(image);
        let mut images = Vec::new();
        for page in 0..film.pages() {
            let mut all = single.by_ref().take(film.on_page(page).count());
            let Some(mut first) = all.next() else {
                break;
            };
            for other in all {
                first.rois += other.rois;
                first.named |= other.named;
                first.beside.push((other.study, other.made));
            }
            images.push(first);
        }
        let name = match self.series_name.trim() {
            "" => self.usual_name(),
            typed => typed.to_owned(),
        };
        let cancel = CancelToken::default();
        let order = capture::Order {
            study: self.study,
            sizes: self.sizes(),
            images,
            name,
            key: self.mark,
            film,
        };
        let all = order.film.pages();
        let (post, tab, study) = (self.post.clone(), self.number, self.study);
        let (fonts, writing) = (self.fonts.clone(), Arc::clone(&self.writing));
        let library = cx.services.library.clone();
        let sheet = self.sheet.clone().and_then(Result::ok);
        let settings = cx.settings.viewer.rois.clone();
        let (in_viewer, stop) = (self.in_viewer, cancel.clone());
        // The study has got them also when the tab is closed by then.
        let started = cx.services.tasks.detached("picture-series", move |bus| {
            let _writing = writing;
            let now = same_rois(sheet.as_deref(), &library, study, &settings, in_viewer);
            let mut progress = |done| post.send(Answer(tab, Step::Progress(done)));
            let mut texts = typesetter(fonts);
            let of_study = || library.series(study).unwrap_or_default();
            let before: BTreeSet<SeriesId> = of_study().iter().map(|s| s.id).collect();
            let made = now
                .map_err(|e| (e, 0))
                .and_then(|()| capture::store(&order, &library, &mut texts, &stop, &mut progress));
            if made.as_ref().map_or_else(|e| e.1 > 0, |_| true) {
                bus.send(Message::Request(Request::LibraryChanged));
                bus.send(Message::Request(Request::StudyChanged(study)));
            }
            let made = made.map_err(|(why, there)| match there {
                0 => format!("Nothing was added to the study: {why}."),
                n => format!("Only {n} images were added to the study: {why}."),
            });
            let mut new = Vec::new();
            if made.is_ok() {
                let name = capture::description(&order.name);
                let is_new = |s: &SeriesRow| !before.contains(&s.id) && s.description == name;
                new.extend(
                    of_study()
                        .iter()
                        .filter(|s| is_new(s))
                        .map(|s| (s.study, s.id)),
                );
            }
            post.send(Answer(tab, Step::Stored(made, new)));
        });
        match started {
            Ok(()) => {
                let done = 0;
                self.running = Some(Running { cancel, done, all });
            }
            Err(e) => self.wrong = Some(e),
        }
    }

    /// Asks where the new series are to go.
    fn send(&self, cx: &FeatureContext) {
        if !self.new_series.is_empty() {
            let command = Command::SendSeries(self.new_series.clone());
            cx.services.ask(Request::To(Kind::Pacs, command));
        }
    }

    /// Into this file, or into a new folder within this one, without a dialog.
    pub fn save_to(&mut self, path: PathBuf, cx: &FeatureContext) {
        (self.report, self.wrong) = (None, None);
        let names = self.names();
        let format = self.form.format;
        let to = match names {
            // The dialog has asked about this very name only.
            _ if format == Format::Mp4 => with_extension(&path, "mp4"),
            Names::One => with_extension(&path, format.extension()),
            Names::Movie | Names::Images(..) => Ok(path),
        };
        let to = match to {
            Ok(to) => to,
            Err(e) => return self.wrong = Some(e),
        };
        let Some(film) = self.film().cloned().filter(|_| self.ready()) else {
            self.wrong = Some("The movie has changed. Look at it, and save again.".into());
            return;
        };
        let cancel = CancelToken::default();
        self.running = Some(Running {
            cancel: cancel.clone(),
            done: 0,
            all: film.pages(),
        });
        let (post, tab) = (self.post.clone(), self.number);
        let (fonts, sizes, writing) = (self.fonts.clone(), self.sizes(), Arc::clone(&self.writing));
        let (rate, replace) = (self.form.rate, to.exists());
        let library = cx.services.library.clone();
        let sheet = self.sheet.clone().and_then(Result::ok);
        let (study, in_viewer) = (self.study, self.in_viewer);
        let settings = cx.settings.viewer.rois.clone();
        self.work(cx, "movie", move || {
            let _writing = writing;
            let now = same_rois(sheet.as_deref(), &library, study, &settings, in_viewer);
            if let Err(why) = now {
                return Step::Done(Err(Trouble::Failed(why)));
            }
            let target = Target {
                format,
                to: &to,
                names: &names,
                replace,
                library: library.root(),
            };
            let mut progress = |done| post.send(Answer(tab, Step::Progress(done)));
            let (source, mut texts) = (films::source(), typesetter(fonts));
            let done = work::write(
                &film,
                sizes,
                rate,
                &target,
                &source,
                &mut texts,
                &cancel,
                &mut progress,
            );
            Step::Done(done)
        });
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        self.fonts = ui.ctx().fonts(|f| f.definitions().clone());
        widgets::page(ui, cx.own_window, |ui| {
            egui::Panel::left(egui::Id::unique(("movie-choices", self.number)))
                .frame(Frame::new().inner_margin(Margin::symmetric(12, 8)))
                .exact_size(330.0)
                .resizable(false)
                .show(ui, |ui| {
                    egui::Panel::bottom(egui::Id::unique(("movie-go", self.number)))
                        .frame(Frame::new().inner_margin(Margin::symmetric(0, 8)))
                        .show_separator_line(true)
                        .show(ui, |ui| self.go_ui(ui, cx));
                    ScrollArea::vertical()
                        .id_salt("movie-choices")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            let ways = (self.mark, self.then_send);
                            let before = (self.form.clone(), self.series_name.clone());
                            ui.add_enabled_ui(self.running.is_none(), |ui| self.form_ui(ui));
                            self.touched |= before.0 != self.form
                                || before.1 != self.series_name
                                || ways != (self.mark, self.then_send);
                        });
                });
            Frame::new().fill(theme::WELL).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                self.preview_ui(ui, cx);
            });
        });
        self.keep_settings(cx);
    }

    fn keep_settings(&self, cx: &mut FeatureContext) {
        let now = self.settings();
        let kept = match self.purpose {
            Purpose::Movie => &mut cx.settings.movie,
            Purpose::Images(_) => &mut cx.settings.images,
            Purpose::Study(..) => {
                cx.settings.captures = Captures {
                    height: now.height,
                    text: now.text,
                    overlays: now.overlays,
                };
                return;
            }
        };
        if *kept != now && self.encoder.as_ref().is_some_and(Result::is_ok) {
            *kept = now;
        }
    }

    fn form_ui(&mut self, ui: &mut Ui) {
        let is_movie = self.is_movie();
        let for_study = self.is_for_study();
        let usual_name = self.usual_name();
        let count_of = |pictures| {
            let of = |c: &Collected| {
                let form = Form {
                    pictures,
                    ..self.form.clone()
                };
                chosen_of(c, &form).len()
            };
            self.collected().map_or(0, of)
        };
        let marked = [Pictures::WithRois, Pictures::KeysAndRois].map(|p| (p, count_of(p)));
        let (viewed, has_series) = (self.shown.is_some(), self.series.is_some());
        let images = self.images();
        let keys = self.collected().map_or(0, |c| {
            let lost = c.lost.iter().map(|l| &l.0);
            c.places.iter().chain(lost).filter(|p| p.key_image).count()
        });
        let size = match self.film() {
            Some(film) => self.sizes().of(film, self.at),
            None => self.size(),
        };
        let several = self.windows().is_some();
        let phases = self.shown.as_ref().map_or(0, |s| s.slice.len());
        // Phases can also be series of their own, and this film is of one.
        let slice = self
            .collected()
            .is_some_and(|c| self.of_slice(c).len() == phases);
        let form = &mut self.form;
        let single = matches!(form.extent, Extent::Image | Extent::Windows);
        title(ui, "Images");
        if let Some(made) = &self.made {
            ui.label(&made.title);
            hint(
                ui,
                "Computed images, as they were in the window. They say so in the picture.",
            );
        } else if !is_movie {
            // All in one row have no room.
            for row in [
                [
                    (Extent::Image, "This image", viewed),
                    (Extent::Windows, "All windows", several),
                ],
                [
                    (Extent::Series, "This series", has_series),
                    (Extent::Study, "The whole study", true),
                ],
            ] {
                ui.horizontal(|ui| {
                    for (extent, text, can) in row {
                        ui.add_enabled_ui(can, |ui| ui.radio_value(&mut form.extent, extent, text));
                    }
                });
            }
        }
        let text = match form.extent {
            Extent::Study => format!("All images ({images})"),
            _ => format!("Images of the series ({images})"),
        };
        let of_study = self.made.is_none();
        if !single && of_study {
            ui.radio_value(&mut form.pictures, Pictures::Range, text);
        }
        if phases > 1 && slice && form.extent == Extent::Series {
            let text = format!("This slice in all phases ({phases})");
            ui.radio_value(&mut form.pictures, Pictures::Slice, text);
        }
        let range = form.pictures == Pictures::Range && form.extent == Extent::Series;
        ui.add_enabled_ui(range, |ui| {
            ui.horizontal(|ui| {
                if images == 0 || form.extent != Extent::Series {
                    return;
                }
                ui.label("From");
                ui.add(DragValue::new(&mut form.first).range(1..=form.last));
                ui.label("to");
                ui.add(DragValue::new(&mut form.last).range(form.first..=images));
                ui.label("every");
                ui.add(DragValue::new(&mut form.every).range(1..=images));
            });
        });
        if !single && of_study {
            ui.add_enabled_ui(keys > 0, |ui| {
                let text = format!("Key images ({keys})");
                ui.radio_value(&mut form.pictures, Pictures::KeyImages, text);
            });
        }
        if !single && !is_movie && of_study {
            for ((which, images), text) in marked
                .into_iter()
                .zip(["Images with ROIs", "ROIs and key images"])
            {
                ui.add_enabled_ui(images > 0, |ui| {
                    let text = format!("{text} ({images})");
                    ui.radio_value(&mut form.pictures, which, text);
                });
            }
        }

        if is_movie {
            ui.add_space(6.0);
            title(ui, "Speed");
            ui.horizontal(|ui| {
                let rate = DragValue::new(&mut form.rate)
                    .range(RATES[0]..=RATES[1])
                    .max_decimals(1)
                    .speed(0.2);
                ui.add(rate);
                ui.label("images per second");
            });
        }

        ui.add_space(6.0);
        title(ui, "Look");
        hint(
            ui,
            match self.shown {
                Some(_) if form.extent == Extent::Windows => {
                    "One picture with all windows of the viewer, as they are there."
                }
                Some(_) if form.height == Height::File => {
                    "Window, colours and turns are those of the viewer. All of each image is shown."
                }
                Some(_) if form.extent == Extent::Study => {
                    "Series that the viewer shows look as they do there, the others have the \
                     window of their first image."
                }
                Some(_) => "Window, colours, turns and zoom are those of the viewer.",
                None => "All of each image, with the window of the first one.",
            },
        );
        ui.checkbox(&mut form.text, "Text in the corners");
        match &self.made {
            None => {
                ui.checkbox(&mut form.rois, "ROIs and measurements");
                ui.checkbox(&mut form.overlays, "Overlays of the files");
            }
            Some(made) if made.is_measured => {
                ui.checkbox(&mut form.rois, "Measurements");
            }
            Some(_) => {}
        }
        ui.checkbox(&mut form.patient, "Name and ID of the patient");
        if for_study {
            // The files name the patient beside the pixels anyway.
            ui.add_enabled_ui(form.rois && !form.patient, |ui| {
                let mut on = form.names_rois();
                if ui.checkbox(&mut on, "Names and texts of ROIs").clicked() {
                    form.roi_names = on;
                }
            });
            if form.patient || form.rois && form.roi_names {
                hint(
                    ui,
                    "Names in the pixels stay there when the study is de-identified. The new \
                     files say that there are some.",
                );
            }
        } else if !form.patient {
            if self.for_mail {
                hint(
                    ui,
                    "Dates and descriptions are left out of the corners as well.",
                );
            }
            hint(
                ui,
                if is_movie {
                    "Names that are part of the images themselves stay in the movie. Look at it \
                     before you pass it on."
                } else {
                    "Names that are part of the images themselves stay in the pictures. Look at \
                     them before you pass them on."
                },
            );
        }

        ui.add_space(6.0);
        title(ui, if for_study { "New Series" } else { "File" });
        if for_study {
            let name = egui::TextEdit::singleline(&mut self.series_name)
                .hint_text(usual_name)
                .char_limit(64 - capture::SAFETY.len() - 1)
                .desired_width(290.0);
            let name = ui.add(name);
            name.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Name of the series"));
        }
        if !is_movie {
            if !for_study {
                ui.horizontal(|ui| {
                    for format in [Format::Jpeg, Format::Png, Format::Tiff] {
                        ui.radio_value(&mut form.format, format, format.name());
                    }
                });
                if form.format == Format::Jpeg {
                    warn(ui, JPEG_LOSES);
                }
            }
            for (value, name) in [
                (Height::View, "As large as on the screen"),
                (Height::File, "With the pixels of the file"),
            ] {
                // Those of a window for volumes have only their own.
                if !of_study {
                    continue;
                }
                let can = match value {
                    Height::File => form.extent != Extent::Windows,
                    _ => viewed,
                };
                ui.add_enabled_ui(can, |ui| ui.radio_value(&mut form.height, value, name));
            }
            let [width, height] = size.pixels;
            hint(ui, &format!("{width} x {height} pixels"));
            if for_study {
                ui.checkbox(&mut self.mark, "Mark the new images as key images");
                ui.checkbox(&mut self.then_send, "Then send them to another system");
                return;
            }
            let text = "Names in the names of the files, too";
            ui.checkbox(&mut form.named_files, text);
            if form.named_files {
                warn(
                    ui,
                    "The patient, the study and the series are in the names of files and folders.",
                );
            }
            return;
        }
        ui.horizontal(|ui| {
            let mp4 = self.encoder.as_ref().is_none_or(Result::is_ok);
            ui.add_enabled_ui(mp4, |ui| {
                ui.radio_value(&mut form.format, Format::Mp4, "MP4 (H.264)");
            });
            ui.radio_value(&mut form.format, Format::Png, "PNG images");
        });
        if let Some(Err(why)) = &self.encoder {
            warn(ui, &format!("No MP4: {why}."));
        }
        let [width, height] = size.pixels;
        ui.horizontal(|ui| {
            for (value, name) in [
                (Height::View, "As on the screen"),
                (Height::P720, "720 rows"),
                (Height::P1080, "1080 rows"),
            ] {
                ui.radio_value(&mut form.height, value, name);
            }
        });
        hint(ui, &format!("{width} x {height} pixels"));
    }

    fn go_ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        ui.spacing_mut().item_spacing.y = 6.0;
        if let Some(running) = &self.running {
            let part = running.done as f32 / running.all.max(1) as f32;
            theme::progress(ui, 300.0, Some(part));
            let stopping = running.cancel.is_cancelled();
            ui.horizontal(|ui| {
                ui.label(match stopping {
                    true => "Stopping".into(),
                    false => format!("{} of {} images", running.done, running.all),
                });
                if widgets::button(ui, "Cancel", !stopping).clicked() {
                    self.cancel();
                }
            });
            return;
        }
        match &self.report {
            Some(Ok(saved)) => {
                let images = count(saved.pictures, "image", "images");
                ui.colored_label(theme::ACCENT, format!("Saved: {images}."));
                ui.label(egui::RichText::new(saved.path.to_string_lossy()).monospace());
                if saved.missing > 0 {
                    let images = count(saved.missing, "image", "images");
                    warn(
                        ui,
                        &format!("{images} could not be read. Their pictures say so."),
                    );
                }
            }
            Some(Err(Trouble::Stopped)) => warn(ui, &Trouble::Stopped.to_string()),
            Some(Err(why)) => {
                ui.colored_label(theme::ERROR, format!("Not saved: {why}"));
            }
            None => {}
        }
        match &self.stored {
            Some(Ok(stored)) => {
                let images = count(stored.images, "image is", "images are");
                let series = match stored.series {
                    1 => "as a new series".to_owned(),
                    n => format!("as {n} new series, one for each study"),
                };
                let text = format!("{images} in the study now, {series}.");
                ui.colored_label(theme::ACCENT, text);
                if stored.missing > 0 {
                    let images = count(stored.missing, "image", "images");
                    warn(
                        ui,
                        &format!("{images} could not be read and is not among them."),
                    );
                }
                let can = !self.new_series.is_empty();
                if widgets::button(ui, "Send the new series\u{2026}", can).clicked() {
                    self.send(cx);
                }
            }
            Some(Err(why)) => {
                ui.colored_label(theme::ERROR, why);
            }
            None => {}
        }
        for text in self.about() {
            warn(ui, &text);
        }
        if self.changed > 0 {
            let rois = count(self.changed, "ROI has", "ROIs have");
            ui.colored_label(theme::ERROR, format!("{rois} changed since."));
            if widgets::button(ui, "Take the present ROIs", !self.renew).clicked() {
                self.renew();
                ui.ctx().request_repaint_of(ViewportId::ROOT);
            }
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        let seconds = self.count() as f64 / self.form.rate.max(RATES[0]);
        let images = count(self.count(), "image", "images");
        if self.form.format == Format::Mp4 {
            hint(ui, &format!("{images}, {seconds:.1} s"));
        } else if self.is_for_study() {
            let [width, height] = match self.film() {
                Some(film) => self.sizes().of(film, self.at).pixels.map(f64::from),
                None => [0.0; 2],
            };
            let bytes = 3.0 * width * height * self.count() as f64;
            hint(
                ui,
                &format!(
                    "{images}, about {:.0} MB, in a new series. The images that are there stay \
                     as they are.",
                    (bytes / 1e6).ceil()
                ),
            );
        } else if self.names() == Names::One {
            hint(ui, &images);
        } else {
            hint(ui, &format!("{images}, in a new folder"));
        }
        let ready = self.ready() && self.encoder.is_some();
        let text = if self.for_mail {
            "Into an e-mail\u{2026}"
        } else if self.is_for_study() {
            "Save in the Study"
        } else {
            "Save\u{2026}"
        };
        if main_button(ui, text, ready).clicked() {
            self.keep_settings(cx);
            self.start(cx);
        }
    }

    fn preview_ui(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        let all = self.count();
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.set_min_height(theme::CONTROL + 8.0);
            if all > 1 {
                ui.spacing_mut().slider_width = (ui.available_width() - 150.0).clamp(60.0, 600.0);
                let mut at = self.at + 1;
                let slider = ui.add(Slider::new(&mut at, 1..=all).show_value(false));
                let enabled = ui.is_enabled();
                let name = match self.is_movie() {
                    true => "Image of the movie",
                    false => "Picture",
                };
                slider.widget_info(|| WidgetInfo::slider(enabled, at as f64, name));
                self.at = at - 1;
            }
            if all > 0 {
                ui.label(format!("{} of {all}", self.at + 1));
            }
            if let Some((_, done, all)) = &self.collecting {
                ui.colored_label(theme::DIM, format!("Reading images, {done} of {all}"));
            }
        });
        let area = ui.available_rect_before_wrap();
        self.draw(cx);
        if let Some(why) = self.trouble() {
            return theme::notice(ui, area, why, "", theme::WARN);
        }
        // One of the same film stays until the next is there, so that the slider shows
        // something. It is never one with other choices.
        let same = |d: &&Drawn| d.0.0 == self.films;
        let Some((of, texture)) = self.drawn.as_ref().filter(same) else {
            return theme::notice(ui, area, "Reading images", "", theme::DIM);
        };
        let size = texture.resolution_vec2() / ui.pixels_per_point();
        let room = area.shrink(10.0).size();
        let scale = (room.x / size.x).min(room.y / size.y).clamp(0.01, 1.0);
        let place = Rect::from_center_size(area.center(), size * scale);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), place, uv, Color32::WHITE);
        if of.1 != self.at {
            let text = format!("Image {} is being drawn", self.at + 1);
            let strip = Rect::from_min_size(area.min, vec2(area.width(), 40.0));
            theme::notice(ui, strip, &text, "", theme::WARN);
        }
    }
}

/// ROIs may have changed since they were read.
fn same_rois(
    sheet: Option<&Sheet>,
    library: &Library,
    study: StudyId,
    settings: &RoiSettings,
    in_viewer: bool,
) -> Result<(), String> {
    let Some(sheet) = sheet else {
        return Ok(());
    };
    match sheet.look(library, study, settings, in_viewer) {
        Ok(InLibrary::Changed(_)) => Err("ROIs have changed".into()),
        Ok(_) => Ok(()),
        Err(e) => Err(format!("the ROIs cannot be read now: {e}")),
    }
}

/// How fast the files want to be played.
fn rate_of(collected: &Collected) -> f64 {
    let first = collected.pictures.first();
    let film = first.and_then(|p| films::films().facts(&p.source.path)?.rate);
    let file = || first.and_then(|p| p.header.file.cine.rate);
    let rate = film.or_else(file).unwrap_or(USUAL_RATE);
    rate.clamp(RATES[0], RATES[1])
}

/// [`MoviePage::chosen`] for all but a slice in time.
fn chosen_of(collected: &Collected, form: &Form) -> Vec<(Place, Option<usize>)> {
    let read = collected.places.iter().enumerate();
    let read = read.map(|(i, p)| (*p, Some(i)));
    let lost = collected.lost.iter().map(|(p, _)| (*p, None));
    let mut all: Vec<_> = read.chain(lost).collect();
    all.sort_by_key(|p| (p.0.part, p.0.place));
    let has_rois = |i: &Option<usize>| {
        let drawings = i.and_then(|i| collected.drawings.get(i));
        drawings.is_some_and(|d| !d.is_empty())
    };
    let from = form.first.saturating_sub(1);
    let wanted = |(place, i): &(Place, Option<usize>)| match form.pictures {
        _ if matches!(form.extent, Extent::Image | Extent::Windows) => true,
        Pictures::KeyImages => place.key_image,
        Pictures::WithRois => has_rois(i),
        Pictures::KeysAndRois => place.key_image || has_rois(i),
        Pictures::Slice => true,
        Pictures::Range if form.extent == Extent::Study => true,
        Pictures::Range => {
            (from..form.last).contains(&place.place)
                && (place.place - from).is_multiple_of(form.every.max(1))
        }
    };
    all.into_iter().filter(wanted).collect()
}
