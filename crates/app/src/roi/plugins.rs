//! ROIs for plug-ins, and those that come from them.

use super::Rois;
use super::images::Place;
use std::sync::Arc;
use viewer_roi::Roi;
use viewer_roi_tools::{Change, Tool};

impl Rois {
    /// All of the study, and whether they are selected.
    pub fn for_plugins(&self) -> Vec<(Place, Arc<Roi>, bool)> {
        let mut all = Vec::new();
        for key in self.document.images() {
            let Some(place) = self.images.place(key) else {
                continue;
            };
            for (id, roi) in self.document.rois(key) {
                let selected = self.editor.selection().contains(&id);
                all.push((place.clone(), Arc::clone(roi), selected));
            }
        }
        all
    }

    /// Adds them as one step that can be undone, and selects those on the image `front`. The
    /// others stay as they are.
    pub fn add_from_plugin(
        &mut self,
        rois: Vec<(Place, Roi)>,
        front: &Place,
    ) -> Result<(), String> {
        if let Some(why) = self.refusal() {
            return Err(why);
        }
        self.finish_form();
        let front = self.images.key(front);
        let change = |(place, roi)| Change::Add {
            image: self.images.key(&place),
            roi,
        };
        let changes: Vec<Change> = rois.into_iter().map(change).collect();
        let applied = self.document.apply(changes);
        let applied = applied.map_err(|why| why.to_string())?;
        if !applied.undoable {
            let text = "These ROIs are too many to be undone.";
            self.notes.push(text.into());
        }
        // With a tool, Ctrl+Z is about ROIs.
        self.set_tool(Some(Tool::Select));
        let here = applied.added.iter().copied();
        let here = here.filter(|id| self.document.image_of(*id) == Some(front));
        self.editor.select(here.collect::<Vec<_>>());
        Ok(())
    }
}
