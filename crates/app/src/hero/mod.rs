//! The large picture of the study that is selected on the start screen.
//!
//! A CT with enough even slices is shown in 3D, as [`body`] describes. That picture is made on
//! a thread of its own with low priority, one at a time, and never while images are being read:
//! [`Heroes::rest`] ends the work at once and gives its memory back. It is kept with the
//! thumbnails of the library and deleted with the images. Everything else, and any study until
//! its 3D picture is there, shows a single image: a key image if there is one, or the middle
//! one of the largest series.

pub mod body;
mod bones;
#[cfg(test)]
pub mod tests;

use crate::films;
use body::{Gpu, Trouble};
use eframe::egui::{self, ColorImage, TextureHandle, ViewportId};
use eframe::wgpu;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use viewer_engine::{CancelToken, DicomSource, EdgeLabels, FrameSource, header_edge_labels};
use viewer_library::{FrameEntry, LargePicture, Library, SeriesId, SeriesRow, StudyId, Thumbnail};

/// Goes up when the pictures are made in another way, so that old ones are not used.
const VERSION: u32 = 1;
/// Of a single image, in pixels.
const IMAGE: u32 = 1200;
/// So long is a study shown before its picture is made, so that the keys can run through the
/// list.
const PAUSE: Duration = Duration::from_millis(150);
/// Pictures that stay in memory, about 4 MB each.
const KEPT: usize = 6;

/// Tells the work to end.
#[derive(Clone, Default)]
pub struct Stop(pub CancelToken);

impl Stop {
    fn check(&self) -> Result<(), Trouble> {
        match self.0.is_cancelled() {
            true => Err(Trouble::Now),
            false => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// In 3D.
    Body,
    KeyImage,
    /// Number of the image from 1, and how many there are.
    Image(usize, usize),
}

/// What can be drawn.
pub struct Hero {
    pub series: SeriesId,
    pub kind: Kind,
    pub sides: EdgeLabels,
    /// Where something is in it, from the left to the right, as parts of its width.
    pub span: [f32; 2],
    pub texture: TextureHandle,
}

impl Hero {
    pub fn is_body(&self) -> bool {
        self.kind == Kind::Body
    }

    /// What is said below it.
    pub fn caption(&self) -> String {
        match self.kind {
            Kind::Body => "3D preview".into(),
            Kind::KeyImage => "Preview: key image".into(),
            Kind::Image(n, of) => format!("Preview: image {n} of {of}"),
        }
    }
}

fn span(image: &ColorImage) -> [f32; 2] {
    let wide = image.width();
    let mut ends = [wide, 0];
    for row in image.pixels().chunks_exact(wide.max(1)) {
        let there = |p: &egui::Color32| p.a() > 24;
        if let Some(first) = row.iter().position(there) {
            ends[0] = ends[0].min(first);
            ends[1] = ends[1].max(row.iter().rposition(there).unwrap_or(first) + 1);
        }
    }
    if ends[0] >= ends[1] {
        return [0.0, 1.0];
    }
    ends.map(|x| x as f32 / wide as f32)
}

struct Made {
    series: SeriesId,
    kind: Kind,
    sides: EdgeLabels,
    image: ColorImage,
}

/// Which study it is, and whether its images are the same as before.
#[derive(Clone, PartialEq)]
struct Key {
    study: StudyId,
    content: Vec<(SeriesId, u32, u32)>,
}

struct Job {
    key: Key,
    /// It may try the 3D picture.
    whole: bool,
    stop: Stop,
    made: Receiver<Made>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.0.cancel();
    }
}

struct Entry {
    key: Key,
    /// None when no image can be shown.
    hero: Option<Hero>,
    /// There is nothing more to do for it.
    whole: bool,
}

#[derive(Default)]
pub struct Heroes {
    /// The one that was used last is the last one.
    entries: Vec<Entry>,
    job: Option<Job>,
    gpu: Option<Gpu>,
    /// What was asked for last, and since when.
    since: Option<(StudyId, Instant)>,
    waits: bool,
    /// Held by the thread that works, so that there is only one at a time.
    turn: std::sync::Arc<std::sync::Mutex<()>>,
}

/// What there is for a study.
pub enum Seen<'a> {
    Waiting,
    Picture(&'a Hero),
    /// Reports only, or nothing that can be decoded.
    Nothing,
}

impl Heroes {
    /// `None` when there is no graphics device, or one that is too slow for 3D.
    pub fn set_gpu(&mut self, gpu: Option<(wgpu::Device, wgpu::Queue)>) {
        self.gpu = gpu.map(|(device, queue)| Gpu::new(device, queue));
    }

    /// Ends all work: images are being read, or nobody sees the picture.
    pub fn rest(&mut self) {
        (self.job, self.waits) = (None, false);
    }

    /// The pictures may show what is no longer there.
    pub fn forget(&mut self) {
        self.job = None;
        self.entries.clear();
    }

    pub fn is_busy(&self) -> bool {
        self.job.is_some() || self.waits
    }

    /// Call in every frame that shows it. `quiet` is false while something is going on that
    /// needs the computer, or the study is still arriving: then there is no work in 3D.
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        library: &Library,
        study: StudyId,
        series: &[SeriesRow],
        quiet: bool,
    ) -> Seen<'_> {
        let content = series
            .iter()
            .map(|s| (s.id, s.image_count, s.key_image_count));
        let key = Key {
            study,
            content: content.collect(),
        };
        self.waits = false;
        self.receive(ctx);
        let has_bodies = self.gpu.is_some() && !body::candidates(series).is_empty();
        let whole = quiet || !has_bodies;
        let done = |e: &Entry| e.key == key && (e.whole || !whole);
        let place = self.entries.iter().position(|e| e.key == key);
        let works = |j: &Job| j.key == key && (j.whole || !whole) && (quiet || !j.whole);
        if place.is_some_and(|i| done(&self.entries[i])) {
            if !self.job.as_ref().is_some_and(works) {
                self.job = None;
            }
        } else if !self.job.as_ref().is_some_and(works) {
            self.job = None;
            if self.since.is_none_or(|s| s.0 != study) {
                self.since = Some((study, Instant::now()));
            }
            let passed = self.since.map_or(PAUSE, |s| s.1.elapsed());
            if passed < PAUSE {
                self.waits = true;
                ctx.request_repaint_after(PAUSE - passed);
            } else {
                self.start(ctx, library, key, series, whole);
            }
        }
        let Some(i) = place else {
            return Seen::Waiting;
        };
        let entry = self.entries.remove(i);
        self.entries.push(entry);
        match self.entries.last() {
            Some(Entry {
                hero: Some(hero), ..
            }) => Seen::Picture(hero),
            Some(e) if e.whole => Seen::Nothing,
            _ => Seen::Waiting,
        }
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        library: &Library,
        key: Key,
        series: &[SeriesRow],
        whole: bool,
    ) {
        self.job = None;
        let (sender, made) = channel();
        let stop = Stop::default();
        let work = Work {
            library: library.clone(),
            // The name beside the picture is that of the study, never of another patient.
            series: series
                .iter()
                .filter(|s| s.merged_from.as_ref().is_none_or(|m| !m.other_patient))
                .cloned()
                .collect(),
            gpu: self.gpu.clone().filter(|_| whole),
            has_image: self
                .entries
                .iter()
                .any(|e| e.key == key && e.hero.is_some()),
            stop: stop.clone(),
            sender,
            ctx: ctx.clone(),
        };
        let turn = std::sync::Arc::clone(&self.turn);
        let started = std::thread::Builder::new()
            .name("large-picture".into())
            .spawn(move || {
                lower_priority();
                let turn = turn.lock();
                let ctx = work.ctx.clone();
                // A decoder may panic. Then the thread is over, and that is known.
                let _ = catch_unwind(AssertUnwindSafe(move || work.run()));
                drop(turn);
                ctx.request_repaint_of(ViewportId::ROOT);
            });
        if started.is_ok() {
            self.job = Some(Job {
                key,
                whole,
                stop,
                made,
            });
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else {
            return;
        };
        let mut over = false;
        let mut hero = None;
        loop {
            match job.made.try_recv() {
                Ok(made) => {
                    let options = egui::TextureOptions::LINEAR;
                    hero = Some(Hero {
                        series: made.series,
                        kind: made.kind,
                        sides: made.sides,
                        span: span(&made.image),
                        texture: ctx.load_texture("large picture", made.image, options),
                    });
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    over = true;
                    break;
                }
            }
        }
        let (key, whole) = (job.key.clone(), job.whole && over);
        if hero.is_some() || over {
            let old = self.entries.iter().position(|e| e.key.study == key.study);
            let old = old.map(|i| self.entries.remove(i));
            let hero = hero.or_else(|| old.filter(|o| o.key == key)?.hero);
            self.entries.push(Entry { key, hero, whole });
            if self.entries.len() > KEPT {
                self.entries.remove(0);
            }
        }
        if over {
            self.job = None;
        }
    }
}

struct Work {
    library: Library,
    series: Vec<SeriesRow>,
    /// Missing when there is to be no 3D picture.
    gpu: Option<Gpu>,
    has_image: bool,
    stop: Stop,
    sender: Sender<Made>,
    ctx: egui::Context,
}

impl Work {
    fn send(&self, made: Made) {
        // Without a receiver another study was selected.
        let _ = self.sender.send(made);
        self.ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn run(&self) {
        let kept = |s: &SeriesRow| self.library.large_picture(s.id, VERSION).ok().flatten();
        let mut left = Vec::new();
        for series in body::candidates(&self.series) {
            match kept(series) {
                Some(LargePicture::Picture(picture)) => {
                    return self.send(body(series.id, &picture));
                }
                Some(LargePicture::Impossible) => {}
                None => left.push(series),
            }
        }
        if !self.has_image
            && let Some(image) = self.image()
        {
            self.send(image);
        }
        let Some(gpu) = &self.gpu else {
            return;
        };
        for series in left {
            if self.stop.0.is_cancelled() {
                return;
            }
            let Ok(content) = self.library.content_of(series.id) else {
                return;
            };
            let made = self
                .library
                .frames(series.id)
                .map_err(|_| Trouble::Now)
                .and_then(|frames| body::read(frames, &self.stop))
                .and_then(|model| body::draw(model, gpu, &self.stop));
            let keep = |picture: &LargePicture| {
                self.library
                    .keep_large_picture(series.id, VERSION, &content, picture);
            };
            match made {
                Ok(picture) => {
                    self.send(body(series.id, &picture));
                    return keep(&LargePicture::Picture(picture));
                }
                Err(Trouble::Never) => keep(&LargePicture::Impossible),
                Err(Trouble::Now) => return,
            }
        }
    }

    /// A key image, or the middle of the largest series.
    fn image(&self) -> Option<Made> {
        let mut rows: Vec<&SeriesRow> = self.series.iter().filter(|s| s.frame_count > 0).collect();
        rows.sort_by_key(|s| {
            (
                s.key_image_count == 0,
                std::cmp::Reverse(s.frame_count),
                s.id,
            )
        });
        rows.into_iter().take(3).find_map(|row| {
            let frames = self.library.frame_entries(row.id).ok()?;
            let key = frames.iter().position(|f| f.key_image);
            let middle = frames.len() / 2;
            // The next one if it is damaged.
            let tries = key.into_iter().chain([middle, middle + 1]);
            tries.filter(|i| *i < frames.len()).find_map(|i| {
                if self.stop.0.is_cancelled() {
                    return None;
                }
                let picture = self.picture(&frames[i])?;
                Some(Made {
                    series: row.id,
                    kind: match frames[i].key_image {
                        true => Kind::KeyImage,
                        false => Kind::Image(i + 1, frames.len()),
                    },
                    sides: sides(&frames[i]),
                    image: colors(&picture),
                })
            })
        })
    }

    fn picture(&self, frame: &FrameEntry) -> Option<Thumbnail> {
        let decode = &films::thumbnail;
        let picture = self
            .library
            .frame_picture(frame.image, frame.source.frame, IMAGE, decode);
        picture.ok()
    }
}

fn colors(picture: &Thumbnail) -> ColorImage {
    let size = [picture.width as usize, picture.height as usize];
    ColorImage::from_rgba_premultiplied(size, &picture.rgba)
}

fn body(series: SeriesId, picture: &Thumbnail) -> Made {
    Made {
        series,
        kind: Kind::Body,
        sides: body::sides(),
        image: colors(picture),
    }
}

/// Patient directions at the edges of an image as it is stored.
fn sides(frame: &FrameEntry) -> EdgeLabels {
    let upright = viewer_engine::ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    let header = DicomSource::default().header(&frame.source);
    let labels = |h| header_edge_labels(&h, &upright);
    header.map(labels).unwrap_or_default()
}

/// Everything else goes first. Not the lowest one: it holds locks of the library now and then,
/// for which others would wait.
pub fn lower_priority() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: the handle of the running thread is always valid.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
}
