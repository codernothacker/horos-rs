//! An image that a plug-in has made, in place of the one that it is made from. It is only seen:
//! ROIs are measured on the original, and nothing of it is saved.

use super::StudyView;
use super::cell::Cell;
use super::fusion::Mark;
use crate::roi::Place;
use crate::theme;
use eframe::egui;
use std::sync::Arc;
use viewer_engine::LoadedFrame;
use viewer_library::SeriesRow;
use viewer_types::Window;

pub struct Preview {
    pub of: Arc<LoadedFrame>,
    pub made: Arc<LoadedFrame>,
    /// On the image as long as it is shown.
    pub text: String,
}

/// What the view keeps for plug-ins.
#[derive(Default)]
pub struct Held {
    preview: Option<Arc<Preview>>,
    /// Where nothing of the view floats.
    pub(super) free: Option<egui::Rect>,
}

/// What a plug-in works on: the image of the active tile.
#[derive(Clone)]
pub struct Subject {
    pub series: SeriesRow,
    pub place: Place,
    /// `None` while it is on its way.
    pub frame: Option<Arc<LoadedFrame>>,
    /// Several images are shown as one.
    pub slab: bool,
    pub window: Option<Window>,
    /// What this view does to the images. A plug-in gets them as they were before.
    pub changes: Option<String>,
}

pub(super) fn instead(
    preview: &Option<Arc<Preview>>,
    frame: &Arc<LoadedFrame>,
) -> Arc<LoadedFrame> {
    // Also in place of a filtered image: the plug-in has worked on the one before the filter.
    let of = frame.before.as_ref().unwrap_or(frame);
    let preview = preview.as_ref().filter(|p| Arc::ptr_eq(&p.of, of));
    Arc::clone(preview.map_or(frame, |p| &p.made))
}

impl Cell {
    fn previewed(&self) -> Option<&Arc<Preview>> {
        let shown = self.on_screen()?;
        let preview = self.preview.as_ref()?;
        Arc::ptr_eq(&preview.made, &shown.frame).then_some(preview)
    }

    /// The image on the screen without a filter, a mask or the work of a plug-in.
    pub(super) fn original(&self) -> Option<Arc<LoadedFrame>> {
        let shown = self.previewed().map(|p| &p.of);
        let shown = shown.or(self.on_screen().map(|o| &o.frame))?;
        Some(Arc::clone(shown.before.as_ref().unwrap_or(shown)))
    }

    #[cfg(test)]
    pub fn preview_text(&self) -> Option<String> {
        self.previewed().map(|p| p.text.clone())
    }

    pub(super) fn preview_mark(&self) -> Option<Mark> {
        self.previewed().map(|p| Mark {
            text: p.text.clone(),
            hint: "Computed by a plug-in to look at. ROIs measure the original image.".into(),
            color: theme::WARN,
        })
    }
}

impl StudyView {
    pub fn subject(&self) -> Option<Subject> {
        let content = self.active()?;
        let entry = content.key_images.entry(content.viewport.state().frame)?;
        // Not the one from before while this one is being read.
        let at = |c: &&Cell| c.on_screen().map(|o| o.index) == Some(content.viewport.state().frame);
        let frame = content.cells().iter().find(at).and_then(Cell::original);
        // A window for a subtraction or for colours says nothing about the values before.
        let same = |f: &LoadedFrame| {
            let edits = f.header.edits.as_deref();
            edits.is_none_or(|e| {
                e.gray.is_none() && e.mask.is_none() && e.tint.is_none() && !e.file_unit
            })
        };
        let same = content.shown().is_some_and(|(_, f)| same(f));
        let window = content.viewport.windowing().filter(|_| same);
        Some(Subject {
            series: content.row.clone(),
            place: Place {
                image: entry.image,
                source: entry.source.clone(),
            },
            frame: frame.filter(|f| f.header.slab.is_none()),
            slab: content.slab.is_some(),
            window: window.map(|w| w.window),
            changes: content.told(),
        })
    }

    /// Shows it wherever its original is on the screen.
    pub fn set_preview(&mut self, preview: Option<Preview>) {
        self.plugins.preview = preview.map(Arc::new);
        self.keep_preview();
    }

    /// Also in tiles that are new since then, for example when the study was read again.
    pub fn keep_preview(&mut self) {
        let preview = &self.plugins.preview;
        for content in self.tiles.iter_mut().filter_map(super::Tile::content_mut) {
            content.set_preview(preview);
        }
    }

    pub fn has_preview(&self) -> bool {
        self.plugins.preview.is_some()
    }

    /// The preview is really on the screen.
    pub fn shows_preview(&self) -> bool {
        let cells = self.active().map(|c| c.cells()).unwrap_or_default();
        cells.iter().any(|c| c.previewed().is_some())
    }

    /// The place where the window of a plug-in can float.
    pub fn free_place(&self) -> Option<egui::Rect> {
        self.plugins.free
    }

    /// The texts on the images. The letters at the edges go out of the way by themselves.
    pub fn text_places(&self) -> Vec<egui::Rect> {
        let words = self.written().filter(|w| w.0.chars().count() > 2);
        words.map(|w| w.1).collect()
    }

    /// All texts on the images with their places.
    pub fn written(&self) -> impl Iterator<Item = &(String, egui::Rect)> {
        let shown = self.tiles.iter().filter_map(super::Tile::content);
        shown.flat_map(|c| c.cells()).flat_map(|c| &c.written)
    }
}
