//! The important images of a study side by side: key images, images with ROIs, or both, from
//! all of its series or from one.
//!
//! To a tile they are a series like any other. It has a number that no series of the library
//! can have, so it also comes back with a view that was saved.

use super::{Answer, StudyView, ViewId, arranged};
use crate::roi;
use crate::tasks::{Bus, Message, Services};
use std::collections::HashSet;
use viewer_library::{FrameEntry, ImageId, Library, SeriesId, SeriesRow, StudyId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marked {
    Keys,
    Rois,
    Both,
}

/// Images with ROIs, by file and frame.
pub type Drawn = HashSet<(ImageId, u32)>;

impl Marked {
    pub const ALL: [Self; 3] = [Self::Keys, Self::Rois, Self::Both];

    /// As in the menus.
    pub fn open_text(self) -> &'static str {
        match self {
            Self::Keys => "Open Key Images",
            Self::Rois => "Open ROIs Images",
            Self::Both => "Open ROIs and Key Images",
        }
    }

    /// Below the button of the toolbar.
    pub fn short(self) -> &'static str {
        match self {
            Self::Keys => "Keys",
            Self::Rois => "ROIs",
            Self::Both => "ROIs & Keys",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Keys => "Key images",
            Self::Rois => "Images with ROIs",
            Self::Both => "Images with ROIs and key images",
        }
    }

    pub fn none_text(self) -> &'static str {
        match self {
            Self::Keys => "There are no key images in this selection.",
            Self::Rois => "There are no images with ROIs in this selection.",
            Self::Both => "There are no key images and no images with ROIs in this selection.",
        }
    }

    /// Below zero, where the library has no series.
    pub fn id(self, within: Option<SeriesId>) -> SeriesId {
        let place = Self::ALL.iter().position(|m| *m == self);
        let place = place.unwrap_or_default() as i64;
        let within = within.map_or(0, |s| s.0.max(0));
        SeriesId(-(within * 4 + place + 1))
    }

    /// `None` for a series of the library.
    pub fn of(id: SeriesId) -> Option<(Self, Option<SeriesId>)> {
        let number = id.0.checked_neg().filter(|n| *n > 0)?;
        let marked = *Self::ALL.get((number % 4 - 1).try_into().ok().unwrap_or(usize::MAX))?;
        let within = number / 4;
        Some((marked, (within > 0).then_some(SeriesId(within))))
    }

    /// Reads the library, and for ROIs also files. `drawn` is what an open view knows better.
    pub fn find(
        self,
        library: &Library,
        study: StudyId,
        within: Option<SeriesId>,
        drawn: Option<Drawn>,
    ) -> Result<Vec<FrameEntry>, String> {
        let drawn = match (self, drawn) {
            (Self::Keys, _) => Drawn::new(),
            (_, Some(drawn)) => drawn,
            (_, None) => roi::images_with_rois(library, study)?,
        };
        let mut rows = library.series(study).map_err(|e| e.to_string())?;
        rows.retain(|r| r.frame_count > 0 && !roi::is_roi_series(r));
        rows.retain(|r| within.is_none_or(|w| r.id == w));
        let mut out = Vec::new();
        for row in rows {
            if self == Self::Keys && row.key_image_count == 0 {
                continue;
            }
            let entries = library.frame_entries(row.id).map_err(|e| e.to_string())?;
            out.extend(entries.into_iter().filter(|e| {
                let key = e.key_image && self != Self::Rois;
                key || drawn.contains(&(e.image, e.source.frame))
            }));
        }
        Ok(out)
    }
}

/// Of a series of the library, or of marked images.
pub fn frame_entries(
    library: &Library,
    study: StudyId,
    id: SeriesId,
) -> Result<Vec<FrameEntry>, String> {
    match Marked::of(id) {
        Some((marked, within)) => marked.find(library, study, within, None),
        None if arranged::is_own(id) => arranged::frame_entries(library, study, id),
        None => library.frame_entries(id).map_err(|e| e.to_string()),
    }
}

/// What a tile with marked images, or with an arrangement, calls its series. `all` are those that
/// the study has now. `None` for a series of the library.
pub fn row_of(study: StudyId, all: &[SeriesRow], id: SeriesId) -> Option<SeriesRow> {
    let Some((marked, _)) = Marked::of(id) else {
        return arranged::row(id, study, all);
    };
    Some(SeriesRow {
        id,
        study,
        merged_from: None,
        series_instance_uids: Vec::new(),
        split_label: String::new(),
        series_number: None,
        modality: String::new(),
        description: marked.title().into(),
        protocol: String::new(),
        date: String::new(),
        time: String::new(),
        comment: String::new(),
        image_count: 1,
        // They are no volume.
        frame_count: 1,
        key_image_count: 0,
        representative: None,
    })
}

impl StudyView {
    pub(super) fn read_marked(&self, id: SeriesId, request: u64, services: Services) -> bool {
        let (view, study): (ViewId, _) = (self.id, self.study);
        let Some((marked, within)) = Marked::of(id) else {
            if arranged::is_own(id) {
                let library = services.library.clone();
                services.tasks.query(move |bus: &Bus| {
                    let found = arranged::frame_entries(&library, study, id);
                    bus.send(Message::View(view, Answer::Frames(request, found)));
                });
            }
            return arranged::is_own(id);
        };
        let (library, drawn) = (services.library.clone(), self.rois.drawn_on());
        services.tasks.query(move |bus: &Bus| {
            let found = marked.find(&library, study, within, drawn);
            bus.send(Message::View(view, Answer::Frames(request, found)));
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marked_images_have_numbers_of_their_own() {
        for within in [None, Some(SeriesId(1)), Some(SeriesId(4711))] {
            for marked in Marked::ALL {
                let id = marked.id(within);
                assert!(id.0 < 0);
                assert_eq!(Marked::of(id), Some((marked, within)));
            }
        }
        for id in [0, 1, 17, i64::MIN, -4] {
            assert_eq!(Marked::of(SeriesId(id)), None, "{id}");
        }
    }
}
