//! The images of a tile with everything that was done to them, made once more away from the
//! screen: for paper, movies and new files. It is the same work on the same files, so what
//! comes out is what the tile shows.

use super::changes::SavedChanges;
use super::flat::Flat;
use super::fusion::Wanted;
use super::less::Less;
use super::made::{Recipe, What, make};
use super::slab::{Slab, facts_of};
use super::tile::Content;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use viewer_engine::{
    CancelToken, FrameHeader, FrameMaker, FrameSource, LoadError, LoadedFrame, SlabFacts,
};
use viewer_library::{FrameEntry, SeriesId};
use viewer_types::{Frame, FrameRef, Pixels, VoiFunction};

/// Another series that is in the pixels, with its values. Nobody could read it again from a
/// number, so it goes along as long as the program runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Joined {
    pub flat: Option<Flat>,
    pub less: Option<Less>,
}

/// One way for all images of a series, see [`Recipe`].
pub struct Remade {
    frames: Vec<FrameRef>,
    recipe: Recipe,
    mask: Option<FrameRef>,
    /// The filter is for this one only.
    filter_only: Option<FrameRef>,
    /// Of the files, as they were when somebody asked first.
    headers: Mutex<HashMap<FrameRef, Arc<FrameHeader>>>,
}

impl fmt::Debug for Remade {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        // No names of files.
        f.debug_struct("Remade")
            .field("frames", &self.frames.len())
            .field("recipe", &self.recipe)
            .finish_non_exhaustive()
    }
}

impl Remade {
    fn new(frames: Vec<FrameRef>, recipe: Recipe) -> Self {
        Self {
            frames,
            recipe,
            mask: None,
            filter_only: None,
            headers: Mutex::default(),
        }
    }

    /// For entries in the order of a tile. `all` are those of the whole series. `None` when the
    /// images of the files are shown.
    pub fn of(
        changes: &SavedChanges,
        joined: &Joined,
        slab: Option<Slab>,
        entries: &[FrameEntry],
        all: &[FrameEntry],
    ) -> Option<Result<Self, String>> {
        if changes.joins() && *joined == Joined::default() {
            let why = "The other series that is in the images is not loaded. Open the view and \
                       wait until it shows them.";
            return Some(Err(why.into()));
        }
        let [mask, only] = changes.images().map(|image| {
            image.map(|(image, frame)| {
                let is = |e: &FrameEntry| (e.image.0, e.source.frame) == (image, frame);
                let at = all.iter().position(is);
                at.map(|i| (i + 1, all[i].source.clone()))
            })
        });
        if mask == Some(None) {
            return Some(Err(
                "The image that is taken off is not in the library any more.".into(),
            ));
        }
        let (mask, only) = (mask.flatten(), only.flatten());
        let edits = changes.edits(mask.as_ref().map(|m| m.0));
        let recipe = Recipe {
            slab,
            edits,
            flat: joined.flat.clone(),
            less: joined.less.clone(),
        };
        if recipe.is_empty() {
            return None;
        }
        let frames = entries.iter().map(|e| e.source.clone()).collect();
        Some(Ok(Self {
            mask: mask.map(|m| m.1),
            filter_only: only.map(|o| o.1),
            ..Self::new(frames, recipe)
        }))
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    fn recipe(&self, index: usize) -> Recipe {
        let mut recipe = self.recipe.clone();
        if self.filter_only.is_some() && self.filter_only.as_ref() != self.frames.get(index) {
            recipe.edits.filter = None;
        }
        recipe
    }

    /// The images that it is made of, the one of its place first.
    pub fn sources(&self, index: usize) -> Vec<FrameRef> {
        let images = self.recipe.slab.map_or(1, |s| s.images);
        let own = self.frames.iter().skip(index).take(images);
        own.chain(&self.mask).cloned().collect()
    }

    /// The other series in the pixels.
    pub fn other(&self) -> Option<(SeriesId, &Wanted)> {
        let less = self.recipe.less.as_ref().map(|l| (l.series, &l.wanted));
        less.or_else(|| self.recipe.flat.as_ref().map(Flat::other))
    }

    /// In a few words, for the name of a series.
    pub fn name(&self) -> String {
        let r = &self.recipe;
        let mut all = Vec::new();
        all.extend(r.slab.map(|s| format!("{} of {}", s.kind.name(), s.images)));
        all.extend(r.flat.as_ref().map(|_| "flattened".to_owned()));
        all.extend(r.less.as_ref().map(|l| format!("less {}", l.name)));
        all.push(r.edits.name());
        all.retain(|t| !t.is_empty());
        if all.is_empty() {
            return "changed".into();
        }
        all.join(", ")
    }

    /// As the file has it now.
    fn read(&self, files: &dyn FrameSource, of: &FrameRef) -> Result<Arc<FrameHeader>, LoadError> {
        if let Some(known) = crate::tasks::lock(&self.headers).get(of) {
            return Ok(Arc::clone(known));
        }
        let header = Arc::new(files.header(of)?);
        let mut all = crate::tasks::lock(&self.headers);
        Ok(Arc::clone(all.entry(of.clone()).or_insert(header)))
    }

    fn facts(
        &self,
        files: &dyn FrameSource,
        index: usize,
        recipe: &Recipe,
    ) -> Result<Option<SlabFacts>, LoadError> {
        let Some(slab) = recipe.slab else {
            return Ok(None);
        };
        let gray = recipe.edits.gray.is_some() && recipe.flat.is_none();
        let header = |i: usize| Some(self.read(files, self.frames.get(i)?));
        let facts = facts_of(&header, self.frames.len(), index, slab, gray, usize::MAX);
        let facts = facts.ok_or_else(|| LoadError::decode("There is no image."))?;
        facts.map(Some).map_err(LoadError::decode)
    }

    fn made(
        &self,
        files: &dyn FrameSource,
        index: usize,
        load: &dyn Fn(&FrameRef) -> Result<LoadedFrame, LoadError>,
        cancel: &CancelToken,
    ) -> Result<LoadedFrame, LoadError> {
        let recipe = self.recipe(index);
        let facts = self.facts(files, index, &recipe)?;
        let mut all = Vec::new();
        for source in self.sources(index) {
            cancel.check()?;
            all.push(Arc::new(load(&source)?));
        }
        let mask = self.mask.as_ref().and_then(|_| all.pop());
        let first = all.first();
        let first = first.ok_or_else(|| LoadError::decode("There is no image."))?;
        let mut edits = recipe.edits.for_image(first);
        if recipe.flat.is_some() {
            // The other series brings colours.
            edits.gray = recipe.edits.gray;
        }
        if facts.is_none() && edits.is_empty() && !recipe.joins() {
            return Ok(LoadedFrame::clone(first));
        }
        let what = What {
            facts,
            edits: &edits,
            flat: recipe.flat.as_ref(),
            less: recipe.less.as_ref(),
        };
        let mask = mask.filter(|_| edits.mask.is_some());
        make(all, mask, what, cancel)
    }

    /// Fails when a file has changed since [`Self::header`].
    pub fn make(
        &self,
        files: &dyn FrameSource,
        index: usize,
        cancel: &CancelToken,
    ) -> Result<LoadedFrame, LoadError> {
        let load = |source: &FrameRef| {
            let loaded = files.decode(source, cancel)?;
            if *loaded.header != *self.read(files, source)? {
                return Err(LoadError::decode("The file has changed."));
            }
            Ok(loaded)
        };
        self.made(files, index, &load, cancel)
    }

    /// The header that the image will have. Reads no pixels.
    pub fn header(
        &self,
        files: &dyn FrameSource,
        index: usize,
    ) -> Result<Arc<FrameHeader>, LoadError> {
        let load = |source: &FrameRef| Ok(dot(self.read(files, source)?));
        let made = self.made(files, index, &load, &CancelToken::default())?;
        Ok(made.header)
    }
}

/// An image with one pixel in place of all.
fn dot(header: Arc<FrameHeader>) -> LoadedFrame {
    let frame = Frame {
        width: 1,
        height: 1,
        pixels: match header.color {
            true => Pixels::Rgba8(vec![0, 0, 0, 255].into()),
            false => Pixels::Gray(vec![0.0].into()),
        },
        inverted: false,
        geometry: header.geometry,
        pixel_spacing: header.pixel_spacing,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    LoadedFrame::new(frame, header)
}

/// One of them, for a page.
#[derive(Debug)]
pub struct OneOf(pub Arc<Remade>, pub usize);

impl FrameMaker for OneOf {
    fn make(
        &self,
        files: &dyn FrameSource,
        cancel: &CancelToken,
    ) -> Result<LoadedFrame, LoadError> {
        self.0.make(files, self.1, cancel)
    }
}

impl Content {
    /// Everything that is done to the images now. `None` when they are those of the files, or
    /// when the other series is not there yet.
    pub fn remade(&self) -> Option<Remade> {
        let mut recipe = self.recipe(0);
        recipe.edits.filter = self.changes.filter.clone();
        let c = &self.changes;
        if recipe.is_empty() || (c.flatten || c.less.is_some()) && !recipe.joins() {
            return None;
        }
        let frames = (0..self.series.len()).filter_map(|i| self.series.frame_ref(i));
        Some(Remade {
            mask: c.mask.as_ref().map(|m| m.source.clone()),
            filter_only: c.filter_only.clone(),
            ..Remade::new(frames.cloned().collect(), recipe)
        })
    }
}
