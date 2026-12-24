//! Thick slab: several images of the series in one, for the cells of a tile.

use super::Content;
use eframe::egui::{Context, ViewportId};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;
use std::sync::{Arc, OnceLock, Weak};
use viewer_engine::{
    CancelToken, FrameStatus, LoadError, LoadedFrame, Series, SlabFacts, SlabKind, thick_image,
};
use viewer_mpr::{slab_facts, slab_reach};

/// Slabs of up to so many values are made at once. That takes a few milliseconds.
const INLINE: usize = 8 << 20;
/// Of the memory for images, one in so many parts is for one slab.
const PART: usize = 2;
/// When it is switched on for the first time.
pub const USUAL: usize = 5;
const MOST: usize = 200;

/// What the user has chosen: the image of the tile and those after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slab {
    pub kind: SlabKind,
    pub images: usize,
}

impl Slab {
    pub fn range(count: usize) -> RangeInclusive<usize> {
        2..=count.clamp(2, MOST)
    }

    pub fn is_of(&self, facts: &SlabFacts) -> bool {
        (facts.kind, facts.wanted) == (self.kind, self.images)
    }
}

/// In the files of the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedSlab {
    Mean(usize),
    Max(usize),
    Min(usize),
}

impl From<Slab> for SavedSlab {
    fn from(slab: Slab) -> Self {
        match slab.kind {
            SlabKind::Mean => Self::Mean(slab.images),
            SlabKind::Max => Self::Max(slab.images),
            SlabKind::Min => Self::Min(slab.images),
        }
    }
}

impl SavedSlab {
    pub fn slab(self) -> Slab {
        let (kind, images) = match self {
            Self::Mean(n) => (SlabKind::Mean, n),
            Self::Max(n) => (SlabKind::Max, n),
            Self::Min(n) => (SlabKind::Min, n),
        };
        Slab {
            kind,
            images: images.clamp(2, MOST),
        }
    }
}

type Made = Result<Arc<LoadedFrame>, LoadError>;

/// The slab at one place of the series.
struct Making {
    slab: Slab,
    index: usize,
    /// Images that are read again are other ones. This does not keep them in memory.
    of: Vec<Weak<LoadedFrame>>,
    done: Arc<OnceLock<Made>>,
    cancel: CancelToken,
}

impl Making {
    fn is_of(&self, slab: Slab, index: usize, frames: &[Arc<LoadedFrame>]) -> bool {
        let same = |(a, b): (&Weak<_>, &Arc<_>)| a.as_ptr() == Arc::as_ptr(b);
        (self.slab, self.index, self.of.len()) == (slab, index, frames.len())
            && self.of.iter().zip(frames).all(same)
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Makes the slabs for one cell.
#[derive(Default)]
pub struct Maker {
    now: Option<Making>,
    /// The last answer, and what it was about.
    said: Option<(Slab, usize, FrameStatus)>,
}

impl Maker {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// As [`Series::get`] says it for a single image. Like that, it never waits.
    pub fn get(
        &mut self,
        series: &Series,
        index: usize,
        slab: Slab,
        playing: bool,
        ctx: &Context,
    ) -> (usize, FrameStatus) {
        // Otherwise large ones would never be seen while the series plays.
        if let Some(now) = self.now.as_ref().filter(|n| playing && n.slab == slab)
            && now.index != index
            && !matches!(&self.said, Some((_, i, FrameStatus::Ready(_))) if *i == now.index)
        {
            let status = now.status();
            let index = now.index;
            self.said = Some((slab, index, status.clone()));
            return (index, status);
        }
        let status = self.make(series, index, slab, ctx);
        self.said = Some((slab, index, status.clone()));
        (index, status)
    }

    /// The last answer, if it was about this.
    pub fn status(&self, index: usize, slab: Slab) -> FrameStatus {
        match &self.said {
            Some((s, i, status)) if (*s, *i) == (slab, index) => status.clone(),
            _ => FrameStatus::Loading,
        }
    }

    fn make(&mut self, series: &Series, index: usize, slab: Slab, ctx: &Context) -> FrameStatus {
        let end = index.saturating_add(slab.images).min(series.len());
        let all: Vec<FrameStatus> = (index..end).map(|i| series.get(i)).collect();
        let ready = all.iter().filter_map(|s| s.ready().cloned());
        let frames: Vec<Arc<LoadedFrame>> = ready.collect();
        let complete = !all.is_empty() && frames.len() == all.len();
        if let Some(now) = self.now.as_ref().filter(|_| complete)
            && now.is_of(slab, index, &frames)
        {
            return now.status();
        }
        let facts = match facts(series, index, slab) {
            Some(Ok(facts)) => facts,
            Some(Err(why)) => return FrameStatus::Failed(LoadError::decode(why)),
            None => return waiting(all, index).unwrap_or(FrameStatus::Loading),
        };
        if let Some(status) = waiting(all, index) {
            return status;
        }
        let making = Making {
            slab,
            index,
            of: frames.iter().map(Arc::downgrade).collect(),
            done: Arc::default(),
            cancel: CancelToken::default(),
        };
        let values: usize = frames.iter().map(|f| f.bytes() / size_of::<f32>()).sum();
        let (done, cancel) = (Arc::clone(&making.done), making.cancel.clone());
        let ctx = ctx.clone();
        let work = move || {
            let made = std::panic::AssertUnwindSafe(|| thick_image(&frames, facts, &cancel));
            let made = std::panic::catch_unwind(made).unwrap_or(Err(LoadError::Panicked));
            let _ = done.set(made.map(Arc::new));
        };
        if values <= INLINE {
            work();
        } else {
            let thread = std::thread::Builder::new().name("thick-slab".into());
            let started = thread.spawn(move || {
                work();
                // All windows are drawn with the main one.
                ctx.request_repaint_of(ViewportId::ROOT);
            });
            if started.is_err() {
                return FrameStatus::Failed(LoadError::decode("The system gave no thread."));
            }
        }
        self.now.insert(making).status()
    }
}

impl Making {
    fn status(&self) -> FrameStatus {
        match self.done.get() {
            Some(Ok(frame)) => FrameStatus::Ready(Arc::clone(frame)),
            Some(Err(e)) => FrameStatus::Failed(e.clone()),
            None => FrameStatus::Loading,
        }
    }
}

/// The first of the images that is not there.
fn waiting(all: Vec<FrameStatus>, first: usize) -> Option<FrameStatus> {
    let is_ready = |s: &FrameStatus| s.ready().is_some();
    let failed = |s: &FrameStatus| matches!(s, FrameStatus::Failed(_));
    let at = (all.iter().position(failed)).or_else(|| all.iter().position(|s| !is_ready(s)))?;
    match all.into_iter().nth(at)? {
        FrameStatus::Failed(e) => {
            let text = format!("Image {} cannot be read: {e}", first + at + 1);
            Some(FrameStatus::Failed(LoadError::decode(text)))
        }
        status => Some(status),
    }
}

/// What the slab is made of, or why there is none. `None` until the headers are read.
fn facts(series: &Series, index: usize, slab: Slab) -> Option<Result<SlabFacts, String>> {
    let reach = slab_reach(index, slab.images, series.len());
    let nothing = Arc::default();
    let mut headers = vec![nothing; reach.start];
    let mut bytes = 0_usize;
    for i in reach {
        let header = match series.header(i)? {
            Ok(header) => header,
            Err(_) if i < index || i - index >= slab.images => Arc::default(),
            Err(e) => return Some(Err(format!("Image {} cannot be read: {e}", i + 1))),
        };
        bytes += header.width as usize * header.height as usize * size_of::<f32>();
        headers.push(header);
    }
    let limit = series.cache_bytes() / PART;
    if bytes > limit {
        let [needed, limit] = [bytes, limit].map(|b| b >> 20);
        let text = format!(
            "The images for it need {needed} MB, and the limit is {limit} MB. Choose fewer images."
        );
        return Some(Err(text));
    }
    let facts = slab_facts(&headers, index, slab.images, slab.kind);
    Some(facts.map_err(|e| e.to_string()))
}

impl Content {
    pub fn slab(&self) -> Option<Slab> {
        self.slab
    }

    /// Images that were collected from several series do not belong together, however well
    /// their places fit.
    pub fn can_be_thick(&self) -> bool {
        self.viewport.frame_count() > 1 && super::marked::Marked::of(self.row.id).is_none()
    }

    /// Shows the images of the series one by one with `None`.
    pub fn set_slab(&mut self, slab: Option<Slab>) {
        self.slab = slab.filter(|_| self.can_be_thick());
        self.aim_again();
    }

    /// Of the current image, as it is on the screen.
    pub fn slab_shown(&self) -> Option<&SlabFacts> {
        self.shown()?.1.header.slab.as_ref()
    }
}

impl super::StudyView {
    /// For the tests and `--flow`.
    pub fn slab_in(&mut self, tile: usize, slab: Option<Slab>) -> Result<(), String> {
        let content = self.tiles.get_mut(tile).and_then(|t| t.content_mut());
        content.ok_or("no open series")?.set_slab(slab);
        Ok(())
    }

    /// The first with this description.
    pub fn series_named(&self, description: &str) -> Option<viewer_library::SeriesId> {
        let mut all = self.series.iter();
        Some(all.find(|s| s.description == description)?.id)
    }
}
