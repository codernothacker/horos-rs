//! ROIs on thick images: their values are those of the slab, and say so.

use super::Rois;
use super::images::Facts;
use super::values::{self, Pixels};
use std::sync::{Arc, Weak};
use viewer_engine::LoadedFrame;
use viewer_roi::{Channel, Roi};
use viewer_roi_tools::{ImageKey, RoiId};

/// Beside the values of an image whose slab is on the screen.
pub const ALONE: &str = "Of this image alone, not of the thick slab";

struct Text {
    id: RoiId,
    roi: Arc<Roi>,
    /// Does not keep the image in memory.
    frame: Weak<LoadedFrame>,
    lines: Vec<String>,
}

/// Several views can show the same outline on other slabs.
#[derive(Default)]
pub struct Texts(Vec<Text>);

impl Texts {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// `None` on an image that is as it is in its file.
    pub fn lines(
        &mut self,
        id: RoiId,
        roi: &Arc<Roi>,
        facts: &Facts,
        frame: &Arc<LoadedFrame>,
    ) -> Option<Vec<String>> {
        let slab = frame.header.slab.as_ref()?;
        let same = |t: &&Text| {
            t.id == id && Arc::ptr_eq(&t.roi, roi) && t.frame.as_ptr() == Arc::as_ptr(frame)
        };
        if let Some(text) = self.0.iter().find(same) {
            return Some(text.lines.clone());
        }
        let mut lines = values::geometry(roi, facts);
        if values::shows_pixels(&roi.shape) {
            lines.push(format!("Thick slab, {}", slab.text()));
            let stats = roi.statistics(&frame.frame, Channel::Value);
            let known = Pixels::Known(&stats);
            lines.extend(values::statistics_in(roi, &frame.header, known));
        }
        let current = |t: &Text| t.id != id || Arc::ptr_eq(&t.roi, roi);
        self.0.retain(|t| t.frame.strong_count() > 0 && current(t));
        self.0.push(Text {
            id,
            roi: Arc::clone(roi),
            frame: Arc::downgrade(frame),
            lines: lines.clone(),
        });
        Some(lines)
    }
}

impl Rois {
    /// The thick image on the screen that begins with this one.
    pub(super) fn slab_on(&self, key: ImageKey) -> Option<&Arc<LoadedFrame>> {
        let mut on = self.on_screen.iter().map(|(_, c)| c);
        let on = on.find(|c| c.key == key && c.frame.header.slab.is_some())?;
        Some(&on.frame)
    }
}
