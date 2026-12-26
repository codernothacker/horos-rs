use super::hanging::Protocols;
use super::link::SyncBy;
use super::magnifier::Magnifier;
use super::mouse::{Buttons, Scrolling};
use super::pet::PetDefaults;
use super::true_size::Measured;
use crate::toolbar::Look;
use serde::{Deserialize, Serialize};
use viewer_engine::{Cine, Kernel, Own};

/// Remembered between starts. A value that is missing in the file gets its default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Text in the corners of the images.
    pub annotations: bool,
    /// Leaves out names and ids on the images, for demonstrations.
    pub hide_identity: bool,
    /// Only who, when and which image. The rest is in the corners as in Horos otherwise.
    pub simple: bool,
    /// Lines, letters and scale bars without the text in the corners.
    pub graphic_only: bool,
    /// Which changes of one tile the others of the study follow.
    pub sync_position: bool,
    /// By what the images are linked with [`Self::sync_position`].
    pub sync_by: SyncBy,
    pub sync_window: bool,
    /// Zoom and pan.
    pub sync_zoom: bool,
    /// Which changes of a study the one it is compared with follows.
    pub pair_scroll: bool,
    pub pair_window: bool,
    /// Zoom by real size, and pan.
    pub pair_zoom: bool,
    /// Where the image of the active tile cuts the others.
    pub reference_lines: bool,
    /// Those of its first and last slice too.
    pub reference_ends: bool,
    /// Drawings that come with the images.
    pub overlays: bool,
    /// The shutters of the files are on. A tile can have its own choice.
    pub shutter: bool,
    /// How PET begins.
    pub pet: PetDefaults,
    /// Smooth pixels, or squares.
    pub smooth: bool,
    pub rois: crate::roi::Settings,
    /// Images per second of a loop when the files do not say.
    pub cine_rate: f64,
    pub mouse: Buttons,
    pub scrolling: Scrolling,
    /// The place of the image in the body, in small, when a volume is loaded.
    pub scout: bool,
    /// Off: the window of the file instead.
    pub use_voi_lut: bool,
    /// Own convolution filters.
    pub filters: Vec<Kernel>,
    /// Own colour tables, opacity tables, windows and places of the texts.
    pub own: Own,
    pub magnifier: Magnifier,
    /// How studies open.
    pub protocols: Protocols,
    /// The tools below the images.
    pub dock: Look,
    /// Those that were measured with a ruler.
    pub monitors: Vec<Measured>,
    /// Nothing floats above the images. Not kept until the next start.
    #[serde(skip)]
    pub controls_hidden: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            annotations: true,
            hide_identity: false,
            simple: true,
            graphic_only: false,
            sync_position: true,
            sync_by: SyncBy::default(),
            // As in Horos, see `link.rs` for the exceptions.
            sync_window: true,
            sync_zoom: true,
            pair_scroll: true,
            pair_window: false,
            pair_zoom: false,
            reference_lines: true,
            reference_ends: false,
            overlays: true,
            shutter: true,
            pet: PetDefaults::default(),
            smooth: true,
            rois: Default::default(),
            cine_rate: Cine::DEFAULT_RATE,
            mouse: Buttons::default(),
            scrolling: Scrolling::default(),
            scout: true,
            use_voi_lut: true,
            filters: Vec::new(),
            own: Own::default(),
            magnifier: Magnifier::default(),
            protocols: Protocols::default(),
            dock: Look::default(),
            monitors: Vec::new(),
            controls_hidden: false,
        }
    }
}

/// How much is written on the images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Annotations {
    None,
    /// What is drawn, without the text in the corners.
    Graphic,
    /// Who it is, when, which image and its window.
    Simple,
    /// Everything, without the name and ids of the patient.
    Basic,
    Full,
}

impl Annotations {
    /// As the menu lists them, and round.
    pub fn next(self) -> Self {
        match self {
            Self::None => Self::Graphic,
            Self::Graphic => Self::Basic,
            Self::Basic => Self::Simple,
            Self::Simple => Self::Full,
            Self::Full => Self::None,
        }
    }
}

impl Settings {
    /// Window, zoom and position in the view go to the other images, too.
    pub fn propagates(&self) -> bool {
        self.sync_window && self.sync_zoom
    }

    pub fn level(&self) -> Annotations {
        match () {
            _ if !self.annotations => Annotations::None,
            _ if self.graphic_only => Annotations::Graphic,
            _ if self.simple => Annotations::Simple,
            _ if self.hide_identity => Annotations::Basic,
            _ => Annotations::Full,
        }
    }

    pub fn set_level(&mut self, level: Annotations) {
        self.annotations = level != Annotations::None;
        match level {
            Annotations::None => {}
            Annotations::Graphic => self.graphic_only = true,
            Annotations::Simple => {
                (self.graphic_only, self.simple) = (false, true);
                self.hide_identity = false;
            }
            Annotations::Basic | Annotations::Full => {
                (self.graphic_only, self.simple) = (false, false);
                self.hide_identity = level == Annotations::Basic;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_levels_of_text() {
        let mut s = Settings::default();
        assert_eq!(s.level(), Annotations::Simple);
        for level in [
            Annotations::Basic,
            Annotations::None,
            Annotations::Graphic,
            Annotations::Simple,
            Annotations::Full,
        ] {
            s.set_level(level);
            assert_eq!(s.level(), level);
        }
        let mut level = s.level();
        for _ in 0..5 {
            s.set_level(level.next());
            assert_eq!(s.level(), level.next());
            level = level.next();
        }
        assert_eq!(level, Annotations::Full);
        s.set_level(Annotations::Basic);
        s.set_level(Annotations::Graphic);
        // A name that was hidden stays hidden in the other windows.
        assert!(s.hide_identity);
    }
}
