//! Thick slab: several images of the series in one, for the cells of a tile.

use super::Content;
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;
use std::sync::Arc;
use viewer_engine::{FrameHeader, FrameStatus, LoadError, Series, SlabFacts, SlabKind};
use viewer_mpr::{slab_facts, slab_reach};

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

/// The first of the images that is not there.
pub(super) fn waiting(all: Vec<FrameStatus>, first: usize) -> Option<FrameStatus> {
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
/// `gray` says that colours become grey values before.
pub(super) fn facts(
    series: &Series,
    index: usize,
    slab: Slab,
    gray: bool,
) -> Option<Result<SlabFacts, String>> {
    let limit = series.cache_bytes() / PART;
    facts_of(
        &|i| series.header(i),
        series.len(),
        index,
        slab,
        gray,
        limit,
    )
}

/// The same of any headers.
pub(super) fn facts_of(
    header: &dyn Fn(usize) -> Option<Result<Arc<FrameHeader>, LoadError>>,
    count: usize,
    index: usize,
    slab: Slab,
    gray: bool,
    limit: usize,
) -> Option<Result<SlabFacts, String>> {
    let reach = slab_reach(index, slab.images, count);
    let nothing = Arc::default();
    let mut headers = vec![nothing; reach.start];
    let mut bytes = 0_usize;
    for i in reach {
        let header = match header(i)? {
            Ok(header) => header,
            Err(_) if i < index || i - index >= slab.images => Arc::default(),
            Err(e) => return Some(Err(format!("Image {} cannot be read: {e}", i + 1))),
        };
        bytes += header.width as usize * header.height as usize * size_of::<f32>();
        headers.push(header);
    }
    if bytes > limit {
        let [needed, limit] = [bytes, limit].map(|b| b >> 20);
        let text = format!(
            "The images for it need {needed} MB, and the limit is {limit} MB. Choose fewer images."
        );
        return Some(Err(text));
    }
    if gray {
        for header in headers.iter_mut().filter(|h| h.color) {
            Arc::make_mut(header).color = false;
        }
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
