//! How PET begins: its window, its colours alone and over other images, and what dragging with
//! the window tool does.

use super::StudyView;
use super::tile::{Content, Tile};
use crate::mpr::look::{CLUTS, Look};
use serde::{Deserialize, Serialize};
use viewer_engine::{Clut, Command, OpeningWindow, color_table};
use viewer_mpr::SeriesVolume;
use viewer_types::{VoiFunction, Window};

/// Grey as in all other images.
pub const GREY: &str = "Grey";
pub const INVERTED: &str = "Inverted grey";
/// For PET alone.
pub const ALONE: &[&str] = &[
    GREY,
    INVERTED,
    "HotIron",
    "HotMetal",
    "HotGreen",
    "GEcolor",
    "BlackBody",
    "Rainbow",
    "Perfusion",
];
/// For PET over other images. All of them begin with black.
pub const ON_TOP: &[&str] = &[
    "PET",
    "Hot",
    "Warm",
    "Green",
    "HotIron",
    "HotMetal",
    "HotGreen",
    "GEcolor",
    "BlackBody",
];
const BY_VALUE: &str = "With the value over CT, the same over others";
const EVERYWHERE: &str = "The same everywhere";
const LOGARITHMIC: &str = "Logarithmic Table";
pub const OPACITIES: &[&str] = &[
    BY_VALUE,
    EVERYWHERE,
    LOGARITHMIC,
    "Logarithmic Inverse Table",
    "Smooth Table",
    "High-Low-High Table",
    "Low-High-Low Table",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PetDefaults {
    /// Begins with [`Self::from`] to [`Self::to`], where SUV can be computed.
    pub in_suv: bool,
    pub from: f64,
    pub to: f64,
    /// One of [`ALONE`].
    pub alone: String,
    /// One of [`ON_TOP`].
    pub on_top: String,
    /// One of [`OPACITIES`].
    pub opacity: String,
    /// Dragging only moves the upper end of the window. The lower one is [`Self::from`].
    pub fixed_minimum: bool,
    /// A PET/CT opens with the PET over the CT.
    pub fuse: bool,
}

impl Default for PetDefaults {
    fn default() -> Self {
        Self {
            in_suv: false,
            from: 0.0,
            to: 6.0,
            alone: GREY.into(),
            on_top: ON_TOP[0].into(),
            opacity: BY_VALUE.into(),
            fixed_minimum: false,
            fuse: true,
        }
    }
}

impl PetDefaults {
    /// The three things in which Horos begins otherwise, and that it fuses.
    pub fn set_as_in_horos(&mut self) {
        self.fuse = true;
        self.alone = INVERTED.into();
        (self.fixed_minimum, self.from) = (true, 0.0);
        self.opacity = LOGARITHMIC.into();
    }

    pub fn is_as_in_horos(&self) -> bool {
        let mut other = self.clone();
        other.set_as_in_horos();
        *self == other
    }

    /// In SUV, when the numbers can be used.
    fn window(&self) -> Option<Window> {
        let (from, to) = (self.from, self.to);
        let usable = self.in_suv && from.is_finite() && to.is_finite() && from < to;
        usable.then(|| Window {
            center: (from + to) / 2.0,
            width: to - from,
        })
    }

    /// The lower end that stays, in the values of images with this factor to SUV. Without SUV
    /// it is 0, as no other number means anything there.
    fn least(&self, suv_factor: Option<f64>) -> Option<f64> {
        let factor = suv_factor.filter(|f| f.is_finite() && *f > 0.0);
        let from = if self.from.is_finite() {
            self.from
        } else {
            0.0
        };
        self.fixed_minimum.then(|| factor.map_or(0.0, |f| from / f))
    }

    pub fn least_of(&self, volume: &SeriesVolume) -> Option<f64> {
        let pet = volume.modality() == Some("PT");
        self.least(volume.suv_factor()).filter(|_| pet)
    }

    /// Of a volume, when nobody has changed its look yet. `over` is for one that lies on top.
    pub fn begin(&self, look: &mut Look, volume: &SeriesVolume, over: bool) {
        look.least = self.least_of(volume);
        if volume.modality() != Some("PT") {
            return;
        }
        let factor = volume.suv_factor().filter(|f| f.is_finite() && *f > 0.0);
        if let Some((window, factor)) = self.window().zip(factor) {
            look.window = Window {
                center: window.center / factor,
                width: window.width / factor,
            };
            look.voi = VoiFunction::LinearExact;
        }
        if !over {
            look.invert = self.alone == INVERTED;
            look.clut = CLUTS.find(&self.alone).unwrap_or(0);
            return;
        }
        if let Some(clut) = CLUTS.find(&self.on_top) {
            look.clut = clut;
        }
        match self.opacity.as_str() {
            BY_VALUE => {}
            EVERYWHERE => look.by_value = false,
            name => look.set_opacity_table(Some(name)),
        }
    }
}

/// A window after the mouse has moved: only its upper end follows, at the speed of all windows.
pub fn drag_upper(window: Window, least: f64, dy: f64) -> Window {
    let high = window.center + window.width / 2.0 - dy * window.width.abs().max(1e-6) / 256.0;
    let width = (high - least).max(1e-6);
    Window {
        center: least + width / 2.0,
        width,
    }
}

impl Content {
    fn is_pet(&self) -> bool {
        self.row.modality == "PT"
    }

    /// Once, when a series is opened. A hanging protocol has the last word about the window.
    fn begin_as_pet(&mut self, pet: &PetDefaults) {
        if !std::mem::take(&mut self.pet_soon) || !self.is_pet() {
            return;
        }
        if let (Some(w), None) = (pet.window(), self.window_soon) {
            self.window_soon = Some(OpeningWindow::Values {
                center: w.center,
                width: w.width,
            });
        }
        if pet.alone == INVERTED {
            self.viewport.apply_unrecorded(Command::SetInvert(true));
        } else if color_table(&pet.alone).is_some() {
            let clut = Clut::Named(pet.alone.clone());
            self.viewport.apply_unrecorded(Command::SetClut(clut));
        }
    }

    /// The lower end of the window that dragging leaves where it is.
    pub(super) fn drag_window(&self, dx: f64, dy: f64) -> Command {
        let shown = self.shown().map(|(_, f)| &f.header);
        // Products and differences are no uptake.
        let values = shown.filter(|h| h.joined.is_none() && !h.color);
        let least = values.and_then(|h| self.pet.as_ref()?.least(h.suv_factor));
        let window = self.viewport.windowing();
        match least.zip(window) {
            Some((least, w)) if w.function != VoiFunction::Lut => {
                Command::SetWindowValues(drag_upper(w.to_exact().window, least, dy))
            }
            _ => Command::DragWindow { dx, dy },
        }
    }
}

impl StudyView {
    /// Once in each frame, before the windows of a hanging protocol are used.
    pub(super) fn begin_pets(&mut self, pet: &PetDefaults) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.begin_as_pet(pet);
            if content.is_pet() && content.pet.as_ref() != Some(pet) {
                content.pet = Some(pet.clone());
            }
            if let Some(over) = content.over_mut() {
                over.begin_as_pet(pet);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_with_a_fixed_minimum_moves_the_upper_end() {
        let window = Window {
            center: 3.0,
            width: 6.0,
        };
        // 128 points up are half of the width.
        let up = drag_upper(window, 0.0, -128.0);
        assert_eq!((up.center, up.width), (4.5, 9.0));
        let from_one = drag_upper(window, 1.0, 64.0);
        assert_eq!((from_one.center, from_one.width), (2.75, 3.5));
        // It never turns around.
        let none = drag_upper(window, 0.0, 1e6);
        assert!(none.width > 0.0 && none.center >= 0.0);
    }

    #[test]
    fn the_lower_end_is_in_suv_where_there_is_one() {
        let pet = PetDefaults {
            from: 1.0,
            fixed_minimum: true,
            ..PetDefaults::default()
        };
        assert_eq!(pet.least(Some(0.0005)), Some(2000.0));
        assert_eq!(pet.least(None), Some(0.0));
        assert_eq!(PetDefaults::default().least(Some(0.0005)), None);
    }

    #[test]
    fn a_window_that_is_none_is_not_used() {
        let mut pet = PetDefaults::default();
        assert_eq!(pet.window(), None);
        pet.in_suv = true;
        let window = pet.window().unwrap();
        assert_eq!((window.center, window.width), (3.0, 6.0));
        pet.to = 0.0;
        assert_eq!(pet.window(), None);
        pet.to = f64::NAN;
        assert_eq!(pet.window(), None);
    }

    #[test]
    fn all_names_are_names_of_tables() {
        for name in &ALONE[2..] {
            assert!(color_table(name).is_some(), "{name}");
        }
        for name in ON_TOP {
            assert!(CLUTS.find(name).is_some(), "{name}");
        }
        for name in &OPACITIES[2..] {
            assert!(viewer_engine::find_opacity_table(name).is_some(), "{name}");
        }
    }
}
