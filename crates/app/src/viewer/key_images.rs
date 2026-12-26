//! Images that somebody marked as important.

use super::order::{Order, SavedOrder};
use super::phases::InTime;
use super::{Answer, Content, StudyView, Tile, ViewId};
use crate::films;
use crate::tasks::{Bus, Message, Services};
use std::collections::HashMap;
use std::sync::Arc;
use viewer_engine::{Command, FilmFacts, FrameLoader};
use viewer_library::{FrameEntry, ImageId};
use viewer_types::FrameRef;

#[derive(Clone)]
struct Image {
    entry: FrameEntry,
    /// What the library is known to hold.
    saved: bool,
    /// Changes that are being written.
    writing: u32,
}

/// All images of a series, and which of them the tile shows.
#[derive(Clone)]
pub struct KeyImages {
    all: Vec<Image>,
    /// Places in `all`.
    shown: Vec<usize>,
    only: bool,
    /// When there are phases, and the one that is shown. Without that one, or with key images
    /// only, all are in one row.
    time: Option<Arc<InTime>>,
    phase: Option<usize>,
    /// The places in `all` of the images of each phase.
    parts: Vec<Vec<usize>>,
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
            time: None,
            phase: None,
            parts: Vec::new(),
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
        self.parts.clear();
        if let Some(time) = &self.time {
            self.parts.resize_with(time.count(), Vec::new);
            for (i, image) in self.all.iter().enumerate() {
                if let Some([phase, _]) = time.place(&image.entry) {
                    self.parts[phase].push(i);
                }
            }
        }
        self.show();
    }

    /// Takes no longer when there are many phases, as this is done while they play.
    fn show(&mut self) {
        let part = self.phase().and_then(|p| self.parts.get(p));
        self.shown = match part {
            Some(part) => part.clone(),
            None => {
                let wanted = |i: &usize| !self.only || self.all[*i].entry.key_image;
                (0..self.all.len()).filter(wanted).collect()
            }
        };
    }

    /// The one that is shown alone.
    pub fn phase(&self) -> Option<usize> {
        self.phase.filter(|_| !self.only)
    }

    pub(super) fn time(&self) -> Option<&Arc<InTime>> {
        self.time.as_ref()
    }

    /// With another phase the places of the images are other ones.
    pub(super) fn set_phase(&mut self, phase: Option<usize>) {
        self.phase = phase;
        self.show();
    }

    /// Of the whole series, from 0.
    pub(super) fn places(&self) -> HashMap<&FrameRef, usize> {
        let all = self.all.iter().enumerate();
        all.map(|(i, image)| (&image.entry.source, i)).collect()
    }

    pub(super) fn all_frames(&self) -> Vec<FrameRef> {
        self.all.iter().map(|i| i.entry.source.clone()).collect()
    }

    /// Phases were found, or there are none any more. `more` are the images of phases that are
    /// series of their own in the library.
    pub(super) fn set_time(&mut self, time: Option<Arc<InTime>>, mut more: Vec<FrameEntry>) {
        if self.order.by.is_none() && self.order.flipped {
            more.reverse();
        }
        self.all.extend(more.into_iter().map(|entry| Image {
            saved: entry.key_image,
            entry,
            writing: 0,
        }));
        self.phase = None;
        self.time = time;
        self.choose(self.only);
    }

    /// Only the images of the phase that is shown stay, as one series of the library.
    pub(super) fn part(&mut self) {
        if let Some(phase) = self.phase
            && let Some(time) = self.time.take()
        {
            let here = |i: &Image| time.place(&i.entry).is_some_and(|p| p[0] == phase);
            self.all.retain(here);
        }
        self.phase = None;
        self.choose(self.only);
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

    /// Of the whole series, as the library has it.
    pub fn images(&self) -> impl Iterator<Item = ImageId> {
        let joined = self.time.as_ref().filter(|t| t.joined()).zip(self.phase);
        let own = move |i: &&Image| {
            let place = |(time, phase): &(&Arc<InTime>, usize)| {
                time.place(&i.entry).is_some_and(|p| p[0] == *phase)
            };
            joined.as_ref().is_none_or(place)
        };
        self.all.iter().filter(own).map(|i| i.entry.image)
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
        // Until it is known what became of the phases.
        if let Some(time) = self.time.as_ref().filter(|t| !t.joined()) {
            (images.time, images.phase) = (Some(Arc::clone(time)), self.phase);
        }
        images.choose(self.only);
        images
    }

    /// Image and frame of all.
    pub(super) fn keys(&self) -> impl Iterator<Item = (ImageId, u32)> {
        self.all
            .iter()
            .map(|i| (i.entry.image, i.entry.source.frame))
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
        let now = self.key_images.entry(self.viewport.state().frame).cloned();
        let mut images = std::mem::replace(&mut self.key_images, KeyImages::new(Vec::new(), false));
        if let (Some(time), Some(entry), true) = (&images.time, now, images.phase.is_some()) {
            // A key image can be of another phase than the one from before.
            images.phase = time.place(&entry).map(|p| p[0]).or(images.phase);
        }
        images.choose(only);
        let row = images.time.as_ref().zip(images.phase);
        let row = row.and_then(|(time, phase)| time.row(phase)).cloned();
        let one_row = self.one_row;
        *self = Self::with(row.unwrap_or_else(|| self.row.clone()), images, loader);
        self.one_row = one_row;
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
