//! Images that are made of those of the files, for the cells of a tile: several in one, less a
//! mask, with a filter, with another series in them.

use super::flat::Flat;
use super::less::Less;
use super::slab::{self, Slab};
use eframe::egui::{Context, ViewportId};
use std::sync::{Arc, OnceLock, Weak};
use viewer_engine::{
    CancelToken, Edits, FrameStatus, LoadError, LoadedFrame, Series, SlabFacts, edited, in_grey,
    thick_image,
};

/// Work on up to so many values is done at once. That takes a few milliseconds.
const INLINE: usize = 8 << 20;

/// What is to be made of an image. First the slab, then the edits, with the other series before
/// colours and filters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recipe {
    pub slab: Option<Slab>,
    pub edits: Edits,
    pub flat: Option<Flat>,
    pub less: Option<Less>,
}

impl Recipe {
    /// The image of the file is shown.
    pub fn is_empty(&self) -> bool {
        self.slab.is_none() && self.edits.is_empty() && !self.joins()
    }

    /// Another series is in the pixels.
    pub fn joins(&self) -> bool {
        self.flat.is_some() || self.less.is_some()
    }
}

type Made = Result<Arc<LoadedFrame>, LoadError>;

/// The image at one place of the series.
struct Making {
    recipe: Recipe,
    /// The place in the series, and the phase.
    at: (usize, usize),
    /// Images that are read again are other ones. This does not keep them in memory.
    of: Vec<Weak<LoadedFrame>>,
    done: Arc<OnceLock<Made>>,
    cancel: CancelToken,
}

impl Making {
    fn is_of(&self, recipe: &Recipe, at: (usize, usize), frames: &[Arc<LoadedFrame>]) -> bool {
        let same = |(a, b): (&Weak<_>, &Arc<_>)| a.as_ptr() == Arc::as_ptr(b);
        (self.at, self.of.len()) == (at, frames.len())
            && self.recipe == *recipe
            && self.of.iter().zip(frames).all(same)
    }

    fn status(&self) -> FrameStatus {
        match self.done.get() {
            Some(Ok(frame)) => FrameStatus::Ready(Arc::clone(frame)),
            Some(Err(e)) => FrameStatus::Failed(e.clone()),
            None => FrameStatus::Loading,
        }
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Makes the images for one cell.
#[derive(Default)]
pub struct Maker {
    now: Option<Making>,
    /// The last answer, and what it was about.
    said: Option<(Recipe, (usize, usize), FrameStatus)>,
}

impl Maker {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// As [`Series::get`] says it for a single image. Like that, it never waits.
    pub fn get(
        &mut self,
        series: &Series,
        mask: Option<&Series>,
        at: (usize, usize),
        recipe: &Recipe,
        playing: bool,
        ctx: &Context,
    ) -> ((usize, usize), FrameStatus) {
        // Otherwise large ones would never be seen while the series plays.
        if let Some(now) = self.now.as_ref()
            && playing
            && now.at != at
            && now.recipe == *recipe
            && !matches!(&self.said, Some((_, i, FrameStatus::Ready(_))) if *i == now.at)
        {
            let status = now.status();
            let at = now.at;
            self.said = Some((recipe.clone(), at, status.clone()));
            return (at, status);
        }
        let status = self.make(series, mask, at, recipe, ctx);
        self.said = Some((recipe.clone(), at, status.clone()));
        (at, status)
    }

    /// The last answer, if it was about this.
    pub fn status(&self, at: (usize, usize), recipe: &Recipe) -> FrameStatus {
        match &self.said {
            Some((r, i, status)) if *i == at && r == recipe => status.clone(),
            _ => FrameStatus::Loading,
        }
    }

    fn make(
        &mut self,
        series: &Series,
        mask: Option<&Series>,
        at: (usize, usize),
        recipe: &Recipe,
        ctx: &Context,
    ) -> FrameStatus {
        let index = at.0;
        let images = recipe.slab.map_or(1, |s| s.images);
        let end = index.saturating_add(images).min(series.len());
        let mut all: Vec<FrameStatus> = (index..end).map(|i| series.get(i)).collect();
        if all.is_empty() {
            return FrameStatus::OutOfRange;
        }
        if recipe.edits.mask.is_some() {
            let mask = mask.map_or(FrameStatus::OutOfRange, |m| m.get(0));
            if let FrameStatus::Failed(e) = &mask {
                let text = format!("The mask cannot be read: {e}");
                return FrameStatus::Failed(LoadError::decode(text));
            }
            all.push(mask);
        }
        let ready = all.iter().filter_map(|s| s.ready().cloned());
        let frames: Vec<Arc<LoadedFrame>> = ready.collect();
        let complete = frames.len() == all.len();
        if let Some(now) = self.now.as_ref().filter(|_| complete)
            && now.is_of(recipe, at, &frames)
        {
            return now.status();
        }
        let gray = recipe.edits.gray.is_some() && recipe.flat.is_none();
        let facts = match recipe.slab.map(|s| slab::facts(series, index, s, gray)) {
            None => None,
            Some(Some(Ok(facts))) => Some(facts),
            Some(Some(Err(why))) => return FrameStatus::Failed(LoadError::decode(why)),
            Some(None) => {
                return slab::waiting(all, index).unwrap_or(FrameStatus::Loading);
            }
        };
        if !complete {
            if recipe.slab.is_none() {
                let of = |s: &FrameStatus| s.ready().is_none();
                return all.into_iter().find(of).unwrap_or(FrameStatus::Loading);
            }
            return slab::waiting(all, index).unwrap_or(FrameStatus::Loading);
        }
        let mut edits = recipe.edits.for_image(&frames[0]);
        if recipe.flat.is_some() {
            // The other series brings colours.
            edits.gray = recipe.edits.gray;
        }
        if facts.is_none() && edits.is_empty() && !recipe.joins() {
            // It is as it is in the file.
            self.now = None;
            return all.swap_remove(0);
        }
        let making = Making {
            recipe: recipe.clone(),
            at,
            of: frames.iter().map(Arc::downgrade).collect(),
            done: Arc::default(),
            cancel: CancelToken::default(),
        };
        let values: usize = frames.iter().map(|f| f.bytes() / size_of::<f32>()).sum();
        let one = frames[0].bytes() / size_of::<f32>();
        // So many values each step looks at for one of the result.
        let filter = edits.filter.as_ref().map_or(0, |k| k.matrix.len());
        let mask = if edits.mask.is_some() { 6 } else { 0 };
        let flat = if recipe.joins() { 60 } else { 0 };
        let cost = values + one * (filter + mask + flat);
        let (done, cancel) = (Arc::clone(&making.done), making.cancel.clone());
        let (flat, less) = (recipe.flat.clone(), recipe.less.clone());
        let has_mask = recipe.edits.mask.is_some();
        let work = move || {
            let mut frames = frames;
            let mask = has_mask.then(|| frames.pop()).flatten();
            let what = What {
                facts,
                edits: &edits,
                flat: flat.as_ref(),
                less: less.as_ref(),
            };
            let made = || make(frames, mask, what, &cancel);
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(made));
            let _ = done.set(made.unwrap_or(Err(LoadError::Panicked)).map(Arc::new));
        };
        if cost <= INLINE {
            work();
        } else {
            let ctx = ctx.clone();
            let thread = std::thread::Builder::new().name("made-image".into());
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

/// A recipe for one image.
pub(super) struct What<'a> {
    pub facts: Option<SlabFacts>,
    pub edits: &'a Edits,
    pub flat: Option<&'a Flat>,
    pub less: Option<&'a Less>,
}

/// `frames` are those of the slab, or one. This waits.
pub(super) fn make(
    mut frames: Vec<Arc<LoadedFrame>>,
    mask: Option<Arc<LoadedFrame>>,
    what: What,
    cancel: &CancelToken,
) -> Result<LoadedFrame, LoadError> {
    let What {
        facts,
        edits,
        flat,
        less,
    } = what;
    let missing = || LoadError::decode("There is no image.");
    let first = Arc::clone(frames.first().ok_or_else(missing)?);
    if let Some(channel) = edits.gray.filter(|_| flat.is_none()) {
        for frame in &mut frames {
            *frame = Arc::new(in_grey(frame, channel));
        }
    }
    // What ROIs measure.
    let mut before = first;
    if let Some(facts) = facts {
        let thick = thick_image(&frames, facts, cancel)?;
        if edits.is_empty() && flat.is_none() && less.is_none() {
            return Ok(thick);
        }
        before = Arc::new(thick);
        frames = vec![Arc::clone(&before)];
    }
    let base = frames.first().ok_or_else(missing)?;
    let all = edits.clone();
    let difference;
    let (base, edits) = match less {
        None => (base, edits.clone()),
        Some(less) => {
            // The place counts for what is taken off.
            let place = Edits {
                moved: edits.moved,
                ..Edits::default()
            };
            difference = Arc::new(less.of(&edited(base, None, &place, cancel)?, cancel)?);
            let others = Edits {
                moved: None,
                ..edits.clone()
            };
            (&difference, others)
        }
    };
    let edits = &edits;
    let mask = mask.map(|m| match edits.gray.filter(|_| flat.is_none()) {
        Some(channel) => Arc::new(in_grey(&m, channel)),
        None => m,
    });
    let mut made = match flat {
        None => edited(base, mask.as_deref(), edits, cancel)?,
        Some(flat) => {
            // The colours come with the other series, so they are changed after it.
            let first = Edits {
                gray: None,
                tint: None,
                filter: None,
                ..edits.clone()
            };
            let mut made = flat.over(edited(base, mask.as_deref(), &first, cancel)?)?;
            if let Some(channel) = edits.gray {
                made = in_grey(&made, channel);
            }
            let last = Edits {
                tint: edits.tint.filter(|_| edits.gray.is_some()),
                filter: edits.filter.clone(),
                ..Edits::default()
            };
            let mut made = edited(&made, None, &last, cancel)?;
            Arc::make_mut(&mut made.header).edits =
                (!edits.is_empty()).then(|| Arc::new(edits.clone()));
            made
        }
    };
    if less.is_some() {
        // Each step has written only what it did itself.
        let of_all = Arc::new(all);
        Arc::make_mut(&mut made.header).edits = (!of_all.is_empty()).then_some(of_all);
    }
    made.before = Some(before);
    Ok(made)
}
