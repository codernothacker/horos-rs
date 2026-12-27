//! What the interactive tour asks about a study.

use super::{StudyView, Tile};
use crate::guide;
use viewer_engine::{WindowChoice, Zoom};

impl StudyView {
    /// None while there is no image in front.
    pub fn for_guide(&self) -> Option<guide::View> {
        let content = self.active()?;
        let state = content.viewport.state();
        let window = content.viewport.windowing()?.window;
        let view = content.viewport.view()?;
        let mut on = Vec::new();
        let mut shapes = Vec::new();
        for (i, tile) in self.tiles.iter().enumerate() {
            if let Some(content) = tile.content() {
                on.push(content.viewport.state().frame);
                shapes.extend(self.rois.on_image(i).iter().map(|r| r.shape.clone()));
            }
        }
        let file = matches!(state.window, WindowChoice::Default | WindowChoice::PerFrame);
        let (usual, _) = self.presets();
        Some(guide::View {
            image: state.frame,
            on,
            window: [window.center, window.width],
            ready_window: usual.iter().any(|p| p.window() == window),
            zoom: view.zoom,
            center: view.center,
            is_reset: file && state.zoom == Zoom::Fit && state.center.is_none(),
            tiles: self.tiles.len(),
            alone: self.enlarged.is_some(),
            shapes,
            tool: self.rois.tool(),
            keys: self.key_count(),
        })
    }

    /// Esc has something to do here.
    pub fn needs_escape(&self) -> bool {
        self.help || self.enlarged.is_some() || self.rois.tool().is_some()
    }

    /// The tiles have their images, but perhaps not the best ones yet.
    pub fn has_images(&self) -> bool {
        self.active().is_some() && !self.tiles.iter().any(|t| matches!(t, Tile::Waiting(..)))
    }
}
