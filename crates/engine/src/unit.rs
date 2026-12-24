//! The unit in which windows are written.

use crate::{FrameHeader, WindowPreset};
use viewer_types::Window;

/// Always names the kind of SUV.
const SUV: &str = "SUVbw";

/// A factor from the values to the unit on screen, and its name.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayUnit {
    pub factor: f64,
    pub name: String,
}

impl DisplayUnit {
    /// SUV where the factor to it is known, and otherwise the unit of the values.
    pub fn new(suv_factor: Option<f64>, unit: &str) -> Self {
        match suv_factor.filter(|f| f.is_finite() && *f > 0.0) {
            Some(factor) => Self {
                factor,
                name: SUV.into(),
            },
            None => Self {
                factor: 1.0,
                name: unit.into(),
            },
        }
    }

    /// `None` for all but PET. There the same number means very different things.
    pub fn of_pet(header: &FrameHeader) -> Option<Self> {
        let pet = header.file.modality.as_deref() == Some("PT") && !header.color;
        pet.then(|| Self::new(header.suv_factor, header.unit.label()))
    }

    /// Level and width with the unit.
    pub fn window(&self, w: Window) -> String {
        let number = |v: f64| number(v * self.factor, w.width * self.factor);
        let text = format!(
            "WL: {} WW: {} {}",
            number(w.center),
            number(w.width),
            self.name
        );
        text.trim_end().to_owned()
    }

    pub fn preset(&self, p: &WindowPreset) -> String {
        let number = |v: f64| number(v * self.factor, p.width * self.factor);
        format!("{}   {} / {}", p.name, number(p.center), number(p.width))
    }
}

/// The usual windows, for values from which `suv_factor` leads to SUV. Those of PET are in SUV,
/// so there are none without the factor.
pub fn usual_presets(modality: &str, suv_factor: Option<f64>) -> Vec<WindowPreset> {
    let mut usual = WindowPreset::for_modality(modality);
    if modality == "PT" {
        let Some(factor) = suv_factor.filter(|f| f.is_finite() && *f > 0.0) else {
            return Vec::new();
        };
        for p in &mut usual {
            (p.center, p.width) = (p.center / factor, p.width / factor);
        }
    }
    usual
}

/// As many digits as the range of values needs.
fn number(value: f64, range: f64) -> String {
    let digits = match range.abs() {
        r if r >= 200.0 => 0,
        r if r >= 20.0 => 1,
        r if r >= 0.5 => 2,
        _ => 4,
    };
    let text = format!("{value:.digits$}");
    // No minus before a zero.
    let zero = text.strip_prefix('-').filter(|t| t.parse() == Ok(0.0));
    zero.map(str::to_owned).unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileHeader, PixelUnit};
    use std::sync::Arc;

    #[test]
    fn windows_are_written_in_the_unit_on_screen() {
        let window = Window {
            center: 5000.0,
            width: 10000.0,
        };
        let suv = DisplayUnit::new(Some(0.0005), "Bq/ml");
        assert_eq!(suv.window(window), "WL: 2.50 WW: 5.00 SUVbw");
        let lung = Window {
            center: -500.0,
            width: 1400.0,
        };
        let hu = DisplayUnit::new(None, "HU");
        assert_eq!(hu.window(lung), "WL: -500 WW: 1400 HU");
        assert_eq!(number(-0.001, 10.0), "0.00");
        // A factor that means nothing.
        assert_eq!(DisplayUnit::new(Some(0.0), "Bq/ml").name, "Bq/ml");
    }

    #[test]
    fn only_pet_names_its_unit() {
        let header = |modality: &str, suv_factor| FrameHeader {
            file: Arc::new(FileHeader {
                modality: Some(modality.into()),
                ..FileHeader::default()
            }),
            unit: PixelUnit::Other("Bq/ml".into()),
            suv_factor,
            ..FrameHeader::default()
        };
        let name = |h| DisplayUnit::of_pet(&h).map(|u| u.name);
        assert_eq!(name(header("PT", Some(0.001))).as_deref(), Some("SUVbw"));
        assert_eq!(name(header("PT", None)).as_deref(), Some("Bq/ml"));
        assert_eq!(name(header("CT", None)), None);
    }

    /// The names of these windows are promises about SUV.
    #[test]
    fn usual_windows_of_pet_are_in_suv() {
        let usual = usual_presets("PT", Some(0.0005));
        assert_eq!((usual[0].center, usual[0].width), (5000.0, 10000.0));
        let unit = DisplayUnit::new(Some(0.0005), "Bq/ml");
        assert_eq!(unit.preset(&usual[0]), "SUV 0-5   2.50 / 5.00");
        assert!(usual_presets("PT", None).is_empty());
        assert_eq!(usual_presets("CT", None), WindowPreset::for_modality("CT"));
    }
}
