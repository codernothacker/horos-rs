//! Images that somebody marked as important.

use super::order::{Order, SavedOrder};
use super::{Answer, Content, StudyView, Tile, ViewId};
use crate::films;
use crate::tasks::{Bus, Message, Services};
use std::collections::HashMap;
use std::sync::Arc;
use viewer_engine::{Command, FilmFacts, FrameLoader};
use viewer_library::{FrameEntry, ImageId};
use viewer_types::FrameRef;

struct Image {
    entry: FrameEntry,
    /// What the library is known to hold.
    saved: bool,
    /// Changes that are being written.
    writing: u32,
}

/// All images of a series, and which of them the tile shows.
pub struct KeyImages {
    all: Vec<Image>,
    /// Places in `all`.
    shown: Vec<usize>,
    only: bool,
    /// Of `all`.
    pub(super) order: Order,
    /// What the videos among them have said.
    films: HashMap<ImageId, Arc<FilmFacts>>,
}

/// A mark that was set or removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChange {
    pub image: ImageId,
    pub frame: u32,
    pub key: bool,
}

impl KeyImages {
    pub fn new(entries: Vec<FrameEntry>, only: bool) -> Self {
        let all = entries.into_iter().map(|entry| Image {
            saved: entry.key_image,
            entry,
            writing: 0,
        });
        let mut images = Self {
            all: all.collect(),
            shown: Vec::new(),
            only,
            order: Order::default(),
            films: HashMap::new(),
        };
        images.choose(only);
        images
    }

    /// In the order in which they were shown before.
    pub fn arranged(mut entries: Vec<FrameEntry>, only: bool, order: Option<&SavedOrder>) -> Self {
        if let Some(order) = order {
            order.arrange(&mut entries);
        }
        let mut images = Self::new(entries, only);
        images.order = order.map(SavedOrder::order).unwrap_or_default();
        images
    }

    /// `places` are those of all images in their new order.
    pub fn arrange(&mut self, places: &[usize], order: Order) {
        let mut old: Vec<Option<Image>> = self.all.drain(..).map(Some).collect();
        let new = places.iter().filter_map(|p| old.get_mut(*p)?.take());
        self.all = new.collect();
        // None is lost, whatever the places say.
        self.all.extend(old.into_iter().flatten());
        self.order = order;
        self.choose(self.only);
    }

    fn choose(&mut self, only: bool) {
        self.only = only && self.any();
        let wanted = |i: &usize| !self.only || self.all[*i].entry.key_image;
        self.shown = (0..self.all.len()).filter(wanted).collect();
    }

    /// Of the whole series.
    pub fn count(&self) -> usize {
        self.all.iter().filter(|i| i.entry.key_image).count()
    }

    pub fn any(&self) -> bool {
        self.all.iter().any(|i| i.entry.key_image)
    }

    /// Only these are shown.
    pub fn only(&self) -> bool {
        self.only
    }

    pub fn frames(&self) -> Vec<FrameRef> {
        let frame = |i: &usize| self.all[*i].entry.source.clone();
        self.shown.iter().map(frame).collect()
    }

    /// Of the whole series.
    pub fn images(&self) -> impl Iterator<Item = ImageId> {
        self.all.iter().map(|i| i.entry.image)
    }

    /// The images of a series that has got more since it was read. Marks that are being
    /// written stay as the user set them.
    pub fn renewed(&self, entries: Vec<FrameEntry>) -> Self {
        let count = |e: &FrameEntry| Some(self.films.get(&e.image)?.frames);
        let mut entries = films::with_all_frames(entries, count);
        match (self.order.by, self.save_order()) {
            // New ones have their place between the others.
            (None, Some(_)) => entries.reverse(),
            // And these get theirs when their files are read, see `Content::renew`.
            (Some(_), Some(order)) => order.arrange(&mut entries),
            _ => {}
        }
        let mut images = Self::new(entries, false);
        images.order = self.order;
        images.films.clone_from(&self.films);
        for old in self.all.iter().filter(|i| i.writing > 0) {
            for new in images.of(old.entry.image, old.entry.source.frame) {
                new.entry.key_image = old.entry.key_image;
                new.saved = old.saved;
                new.writing = old.writing;
            }
        }
        images.choose(self.only);
        images
    }

    /// What a video among them has said.
    pub fn film(&self, image: ImageId) -> Option<&Arc<FilmFacts>> {
        self.films.get(&image)
    }

    /// Whether this was not known.
    pub fn learn(&mut self, image: ImageId, film: &Arc<FilmFacts>) -> bool {
        self.films.insert(image, Arc::clone(film)).as_ref() != Some(film)
    }

    /// All images of the series, those that are not shown too.
    pub fn entries(&self) -> Vec<FrameEntry> {
        self.all.iter().map(|i| i.entry.clone()).collect()
    }

    /// The image at a place of the tile.
    pub fn entry(&self, index: usize) -> Option<&FrameEntry> {
        Some(&self.all[*self.shown.get(index)?].entry)
    }

    /// An image of the whole series, and its number there, from 1.
    pub fn find(&self, source: &FrameRef) -> Option<(usize, &FrameEntry)> {
        let mut all = self.all.iter().map(|i| &i.entry).enumerate();
        let (i, entry) = all.find(|(_, e)| e.source == *source)?;
        Some((i + 1, entry))
    }

    /// Of the whole series.
    pub fn source_of(&self, image: ImageId, frame: u32) -> Option<FrameRef> {
        let mut all = self.all.iter().map(|i| &i.entry);
        let entry = all.find(|e| (e.image, e.source.frame) == (image, frame))?;
        Some(entry.source.clone())
    }

    /// The place of an image in the tile, if it is shown there.
    pub fn index_of(&self, image: ImageId, frame: u32) -> Option<usize> {
        let same = |i: &usize| {
            let entry = &self.all[*i].entry;
            (entry.image, entry.source.frame) == (image, frame)
        };
        self.shown.iter().position(same)
    }

    pub fn is_key(&self, index: usize) -> bool {
        self.shown
            .get(index)
            .is_some_and(|i| self.all[*i].entry.key_image)
    }

    /// Number in the whole series, from 1.
    pub fn number(&self, index: usize) -> Option<usize> {
        Some(self.shown.get(index)? + 1)
    }

    /// Indices of those that the tile shows.
    pub fn indices(&self) -> impl Iterator<Item = usize> {
        (0..self.shown.len()).filter(|i| self.is_key(*i))
    }

    fn of(&mut self, image: ImageId, frame: u32) -> impl Iterator<Item = &mut Image> {
        let same = move |i: &&mut Image| (i.entry.image, i.entry.source.frame) == (image, frame);
        self.all.iter_mut().filter(same)
    }

    fn begin(&mut self, change: KeyChange) {
        for image in self.of(change.image, change.frame) {
            image.entry.key_image = change.key;
            image.writing += 1;
        }
    }

    /// The mark goes back to what the library has when the last of several changes failed.
    fn end(&mut self, change: KeyChange, written: bool) {
        for image in self.of(change.image, change.frame) {
            image.writing = image.writing.saturating_sub(1);
            if written {
                image.saved = change.key;
            }
            if image.writing == 0 {
                image.entry.key_image = image.saved;
            }
        }
    }
}

impl Content {
    pub fn is_key(&self) -> bool {
        self.key_images.is_key(self.viewport.state().frame)
    }

    /// The other way round for the current image.
    fn key_change(&self) -> Option<KeyChange> {
        let index = self.viewport.state().frame;
        let image = &self.key_images.all[*self.key_images.shown.get(index)?];
        Some(KeyChange {
            image: image.entry.image,
            frame: image.entry.source.frame,
            key: !image.entry.key_image,
        })
    }

    /// Hides all other images of the series, or shows them again.
    pub fn show_only_keys(&mut self, only: bool, loader: &FrameLoader) {
        if only == self.key_images.only() || (only && !self.key_images.any()) {
            return;
        }
        let kept = self.keep();
        let mut images = std::mem::replace(&mut self.key_images, KeyImages::new(Vec::new(), false));
        images.choose(only);
        *self = Self::with(self.row.clone(), images, loader);
        self.restore(&kept, loader);
    }

    /// The next key image, or the one before. Does nothing when there is none.
    pub fn step_to_key(&mut self, forward: bool) {
        let now = self.viewport.state().frame;
        let to = if forward {
            self.key_images.indices().find(|i| *i > now)
        } else {
            self.key_images.indices().filter(|i| *i < now).last()
        };
        if let Some(to) = to {
            self.apply(Command::GoTo(to));
        }
    }
}

impl StudyView {
    /// Marks the current image, or removes its mark. It is shown at once and written on
    /// another thread.
    pub fn toggle_key(&mut self, services: Services) {
        let Some(change) = self.active().and_then(Content::key_change) else {
            return;
        };
        // The series can be in several tiles.
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.key_images.begin(change);
        }
        self.problem = None;
        let (view, library): (ViewId, _) = (self.id, services.library.clone());
        services.tasks.query(move |bus: &Bus| {
            let KeyChange { image, frame, key } = change;
            let result = library.set_key_image(image, frame, key);
            let result = result.map_err(|e| e.to_string());
            bus.send(Message::View(view, Answer::KeyImage(change, result)));
        });
    }

    pub(super) fn key_written(&mut self, change: KeyChange, result: Result<(), String>) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.key_images.end(change, result.is_ok());
        }
        match result {
            Ok(()) => self.library_changed = true,
            Err(e) => self.problem = Some(format!("The key image was not saved: {e}")),
        }
    }

    pub fn show_only_keys(&mut self, only: bool, services: Services) {
        if let Some(content) = self.active_mut() {
            content.show_only_keys(only, services.loader);
        }
    }

    pub fn step_to_key(&mut self, forward: bool) {
        if let Some(content) = self.active_mut() {
            content.step_to_key(forward);
        }
    }
}
