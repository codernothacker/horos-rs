//! Series in time, for the tools that work through a series: which of its images are of the
//! phase on the screen, and which ones are of the others. A series is looked at once, on a
//! thread.

use super::images::Place;
use super::{Answer, Rois};
use crate::films;
use crate::tasks::Message;
use crate::viewer;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use viewer_engine::{FrameSource, PhaseError, Phases};
use viewer_library::SeriesId;
use viewer_roi_tools::ImageKey;

/// Or why the series has none.
pub type Known = Result<Arc<Phases>, String>;

/// `images` are those of a series, in its order.
pub fn find<'a>(images: impl IntoIterator<Item = &'a Place>) -> Known {
    let source = films::source();
    let headers = images.into_iter().enumerate().map(|(i, place)| {
        let header = source.header(&place.source);
        header
            .map(Arc::new)
            .map_err(|_| format!("Image {} cannot be read.", i + 1))
    });
    let headers = headers.collect::<Result<Vec<_>, _>>()?;
    Phases::of(&headers)
        .map(Arc::new)
        .map_err(|e: PhaseError| e.to_string())
}

impl Rois {
    /// `None` while it is not known.
    pub(super) fn phases(&mut self, series: SeriesId) -> Option<Known> {
        if let Some(known) = self.phases.get(&series) {
            return known.clone();
        }
        let order = self.order.clone()?;
        let places = order.series.iter().find(|s| s.id == series)?.places.clone();
        self.phases.insert(series, None);
        let (view, number) = (self.view, self.ordered);
        self.on_thread("phases", move |bus| {
            let found = catch_unwind(AssertUnwindSafe(|| find(&places)));
            let found = found.unwrap_or_else(|_| Err("The program failed unexpectedly.".into()));
            let answer = viewer::Answer::Rois(Answer::Phases(number, series, found));
            bus.send(Message::View(view, answer));
        });
        None
    }

    /// Of the images as they were in this order.
    pub(super) fn phases_found(&mut self, number: u64, series: SeriesId, found: Known) {
        if number == self.ordered {
            self.phases.insert(series, Some(found));
        }
    }

    /// Of the images of a series, those of the phase that `here` is of. All when it has none.
    pub(super) fn of_one_phase(
        &mut self,
        series: SeriesId,
        images: &[ImageKey],
        here: ImageKey,
    ) -> Option<Vec<ImageKey>> {
        let known = self.phases(series)?;
        let place = images.iter().position(|key| *key == here);
        let one = known.ok().and_then(|phases| {
            let [phase, _] = phases.place(place?)?;
            let one = phases.images(phase).iter();
            one.map(|i| images.get(*i).copied()).collect()
        });
        Some(one.unwrap_or_else(|| images.to_vec()))
    }
}
