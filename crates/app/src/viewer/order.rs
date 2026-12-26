//! The order of the images of a tile: "Sort By" and "Flip Series".

use super::key_images::KeyImages;
use super::tile::Content;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use viewer_engine::{FrameLoader, Series, SortBy, SortKey, sorted};
use viewer_library::FrameEntry;

/// Which order the user has asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Order {
    /// `None` is that of the library.
    pub by: Option<By>,
    pub flipped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum By {
    InstanceUp,
    InstanceDown,
    LocationUp,
    LocationDown,
}

impl By {
    pub const ALL: [Self; 4] = [
        Self::InstanceUp,
        Self::InstanceDown,
        Self::LocationUp,
        Self::LocationDown,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::InstanceUp => "Instance Number - Ascending",
            Self::InstanceDown => "Instance Number - Descending",
            Self::LocationUp => "Slice Location - Ascending",
            Self::LocationDown => "Slice Location - Descending",
        }
    }

    fn rule(self) -> (SortBy, bool) {
        match self {
            Self::InstanceUp => (SortBy::InstanceNumber, false),
            Self::InstanceDown => (SortBy::InstanceNumber, true),
            Self::LocationUp => (SortBy::SliceLocation, false),
            Self::LocationDown => (SortBy::SliceLocation, true),
        }
    }
}

impl Order {
    /// For beside the image. `None` for the order of the library.
    pub fn text(&self) -> Option<String> {
        let by = self.by.map(|b| format!("Sorted by {}", b.name()));
        match (by, self.flipped) {
            (Some(by), true) => Some(format!("{by}, flipped")),
            (None, true) => Some("Flipped series".into()),
            (by, false) => by,
        }
    }
}

/// In the files of the program, and for print and export: all images by file and frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedOrder {
    order: Order,
    images: Vec<(i64, u32)>,
}

impl SavedOrder {
    /// Those that it does not know come at the end.
    pub fn arrange(&self, entries: &mut [FrameEntry]) {
        let images = self.images.iter().enumerate();
        let places: HashMap<(i64, u32), usize> = images.map(|(i, k)| (*k, i)).collect();
        let place = |e: &FrameEntry| places.get(&(e.image.0, e.source.frame)).copied();
        entries.sort_by_key(|e| place(e).unwrap_or(usize::MAX));
    }

    pub fn order(&self) -> Order {
        self.order
    }
}

impl KeyImages {
    /// `None` for the order of the library.
    pub fn save_order(&self) -> Option<SavedOrder> {
        let order = self.order;
        (order != Order::default()).then(|| SavedOrder {
            order,
            images: self
                .entries()
                .iter()
                .map(|e| (e.image.0, e.source.frame))
                .collect(),
        })
    }
}

impl Content {
    pub fn order(&self) -> Order {
        self.key_images.order
    }

    /// Slice locations are in the files, and those that are hidden are not read.
    pub fn can_sort(&self, by: By) -> bool {
        self.viewport.frame_count() > 1
            && (by.rule().0 == SortBy::InstanceNumber || !self.key_images.only())
    }

    /// Goes to the first image, as in Horos. When the files are not all read yet, this happens
    /// as soon as they are.
    pub fn sort(&mut self, by: By) {
        self.sort_soon = Some((by, true));
    }

    /// Once in each frame.
    pub(super) fn sort_now(&mut self, loader: &FrameLoader) {
        // Images of other phases are in this order as well.
        let whole = self.phases.whole.clone();
        let whole = whole.filter(|_| self.key_images.phase().is_some());
        let known = |s: &std::sync::Arc<Series>| s.headers_done() == s.len();
        if self.sort_soon.is_none() || !self.is_placed() || !whole.as_ref().is_none_or(known) {
            return;
        }
        let Some((by, to_first)) = self.sort_soon.take() else {
            return;
        };
        let entries = self.key_images.entries();
        let mut keys: Vec<SortKey> = entries
            .iter()
            .map(|e| SortKey {
                instance_number: e.instance_number,
                slice_location: None,
                frame: e.source.frame,
            })
            .collect();
        let of = whole.as_deref().unwrap_or(&self.series);
        let places = whole.as_ref().map(|_| self.key_images.places());
        let place = |i: usize| match &places {
            Some(places) => places.get(of.frame_ref(i)?).map(|p| p + 1),
            None => self.key_images.number(i),
        };
        for i in 0..of.len() {
            let header = of.header(i).and_then(Result::ok);
            if let (Some(header), Some(place)) = (header, place(i)) {
                let known = keys[place - 1].instance_number;
                keys[place - 1] = SortKey::of(&header);
                // As the library has read it.
                let number = &mut keys[place - 1].instance_number;
                *number = known.or(*number);
            }
        }
        let (rule, down) = by.rule();
        let order = Order {
            by: Some(by),
            flipped: false,
        };
        self.key_images.arrange(&sorted(&keys, rule, down), order);
        self.follow_frames(loader);
        if to_first {
            self.go_to(0);
            self.changed.frame = true;
        }
    }

    /// The other way round. The image on the screen stays, and so do the images of a slab.
    pub fn flip_series(&mut self, loader: &FrameLoader) {
        let (count, now) = (self.viewport.frame_count(), self.viewport.state().frame);
        if count < 2 {
            return;
        }
        let places: Vec<usize> = (0..self.key_images.entries().len()).rev().collect();
        let mut order = self.order();
        order.flipped = !order.flipped;
        self.key_images.arrange(&places, order);
        self.follow_frames(loader);
        let images = self.slab().map_or(1, |s| s.images);
        let last = now.saturating_add(images).min(count) - 1;
        self.go_to(count - 1 - last);
        if self.slab().is_some() {
            // Its first image is another one now.
            self.changed.frame = true;
        }
    }
}
