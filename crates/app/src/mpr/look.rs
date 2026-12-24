//! Windows, colours and units of a volume.

use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use viewer_engine::{PixelUnit, WindowPreset, color_table, color_table_names};
use viewer_mpr::{Sample, SeriesVolume, Warning};
use viewer_render::Clut;
use viewer_types::{VoiFunction, Window};

pub struct Colours {
    pub name: &'static str,
    colours: [[u8; 3]; 256],
}

impl Colours {
    fn made(name: &'static str, colour: impl Fn(usize) -> [u8; 3]) -> Self {
        let colours = std::array::from_fn(colour);
        Self { name, colours }
    }

    /// The lowest values of a volume `over` another one are transparent: where nothing is
    /// taken up, the base stays as it is.
    pub fn table(&self, over: bool) -> Clut {
        Clut(std::array::from_fn(|i| {
            let [r, g, b] = self.colours[i];
            let alpha = if over { (i * 8).min(255) as u8 } else { 255 };
            [r, g, b, alpha]
        }))
    }

    /// For the sample in the menu.
    pub fn colour(&self, i: usize) -> [u8; 3] {
        self.colours[i]
    }
}

fn ramp(i: usize, start: usize, length: usize) -> u8 {
    (i.saturating_sub(start) * 255 / length).min(255) as u8
}

/// Our own ones first, then those that the 2D viewer has too. The first one is plain grey
/// and needs no table when it is the base.
pub static CLUTS: LazyLock<Vec<Colours>> = LazyLock::new(|| {
    let mut all = vec![
        Colours::made(NO_CLUT, |i| [i as u8; 3]),
        Colours::made("Hot", |i| {
            [ramp(i, 0, 85), ramp(i, 85, 85), ramp(i, 170, 85)]
        }),
        Colours::made("Warm", |i| {
            [ramp(i, 0, 128), ramp(i, 64, 191), ramp(i, 192, 63)]
        }),
        Colours::made("Green", |i| {
            [ramp(i, 170, 85), ramp(i, 0, 170), ramp(i, 170, 85)]
        }),
    ];
    for name in color_table_names() {
        if let Some(table) = color_table(name) {
            all.push(Colours::made(name, |i| {
                let [r, g, b, _] = table[i];
                [r, g, b]
            }));
        }
    }
    all
});
/// As Horos calls plain grey.
const NO_CLUT: &str = "No CLUT";
pub const HOT: usize = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// In the values of the volume, whatever the unit on screen.
    pub window: Window,
    pub voi: VoiFunction,
    pub invert: bool,
    /// Into [`CLUTS`].
    pub clut: usize,
}

impl Default for Look {
    /// Until the first values are there.
    fn default() -> Self {
        Self {
            window: Window {
                center: 0.5,
                width: 1.0,
            },
            voi: VoiFunction::LinearExact,
            invert: false,
            clut: 0,
        }
    }
}

/// The part of a [`Look`] that is kept in files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLook {
    center: f64,
    width: f64,
    invert: bool,
    clut: String,
}

impl Look {
    pub fn of(volume: &SeriesVolume) -> Self {
        let from_file = volume.window().map(|w| (w, volume.voi_function()));
        let (window, voi) = from_file.unwrap_or((usual_range(volume), VoiFunction::LinearExact));
        Self {
            window,
            voi,
            invert: false,
            clut: 0,
        }
    }

    /// As in the 2D viewer: right widens, up raises the level, and the speed follows the
    /// width.
    pub fn drag(&mut self, dx: f64, dy: f64) {
        let speed = self.window.width.abs().max(1e-6) / 256.0;
        // The linear function of DICOM has no narrower one.
        let least = if self.voi == VoiFunction::Linear {
            1.0
        } else {
            1e-6
        };
        let window = Window {
            center: self.window.center - dy * speed,
            width: (self.window.width + dx * speed).max(least),
        };
        if window.center.is_finite() && window.width.is_finite() {
            self.window = window;
        }
    }

    pub fn save(&self) -> SavedLook {
        SavedLook {
            center: self.window.center,
            width: self.window.width,
            invert: self.invert,
            clut: CLUTS[self.clut].name.into(),
        }
    }

    pub fn restore(&mut self, saved: &SavedLook) {
        if saved.center.is_finite() && saved.width.is_finite() && saved.width > 0.0 {
            self.window = Window {
                center: saved.center,
                width: saved.width,
            };
        }
        self.invert = saved.invert;
        let clut = CLUTS.iter().position(|c| c.name == saved.clut);
        self.clut = clut.unwrap_or(0);
    }
}

pub fn full_range(volume: &SeriesVolume) -> Window {
    between(volume.range().map(f64::from))
}

/// For a series whose files name no window.
pub fn usual_range(volume: &SeriesVolume) -> Window {
    between(volume.usual_range())
}

fn between([min, max]: [f64; 2]) -> Window {
    Window {
        center: (min + max) / 2.0,
        width: (max - min).max(1e-6),
    }
}

/// The unit on screen: a factor to it, and its name.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub factor: f64,
    pub name: String,
}

/// Always names the kind of SUV.
const SUV: &str = "SUVbw";

impl Unit {
    pub fn of(volume: &SeriesVolume) -> Self {
        match volume.suv_factor() {
            Some(factor) => Self {
                factor,
                name: SUV.into(),
            },
            None => Self {
                factor: 1.0,
                name: volume.unit().label().into(),
            },
        }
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

/// Windows to choose from: usual ones for the modality, and those of the file.
pub fn presets(volume: &SeriesVolume) -> [Vec<WindowPreset>; 2] {
    let modality = volume.modality().unwrap_or_default();
    let mut usual = WindowPreset::for_modality(modality);
    if modality == "PT" {
        // These are in SUV.
        match volume.suv_factor() {
            Some(factor) => {
                for p in &mut usual {
                    (p.center, p.width) = (p.center / factor, p.width / factor);
                }
            }
            None => usual.clear(),
        }
    }
    [usual, volume.presets().to_vec()]
}

/// The value at a point, with SUV and stored value where there are both.
pub fn reading(sample: &Sample) -> String {
    let mut text = match (sample.suv, &sample.unit) {
        (Some(suv), PixelUnit::SuvBodyWeight) => format!("{suv:.2} {SUV}"),
        (Some(suv), unit) => format!("{suv:.2} {SUV} ({:.0} {})", sample.value, unit.label()),
        (None, unit) => format!("{:.1} {}", sample.value, unit.label()),
    };
    text.truncate(text.trim_end().len());
    if sample.interpolated {
        text += " (interpolated)";
    }
    text
}

/// What the reader has to know about a volume, in a few words each.
pub fn short_notes(volume: &SeriesVolume) -> Vec<&'static str> {
    let mut notes = Vec::new();
    for warning in volume.warnings() {
        let note = match warning {
            Warning::Resampled { .. } => "Uneven slices, partly interpolated",
            Warning::GapsBetweenSlices { .. } => "Gaps between slices",
            Warning::UnknownThickness { .. } => "Slice thickness unknown",
            Warning::Replaced(_) => "Missing values replaced",
            _ => continue,
        };
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    notes
}

/// The same in full sentences.
pub fn notes(volume: &SeriesVolume) -> Vec<String> {
    let warnings = volume.warnings().iter().map(Warning::to_string);
    warnings.chain(no_suv(volume)).collect()
}

/// Why a PET volume is not shown in SUV.
pub fn no_suv(volume: &SeriesVolume) -> Option<String> {
    let varies = volume.warnings().contains(&Warning::NoCommonSuvFactor);
    // That warning gives the reason itself.
    if volume.modality() != Some("PT") || volume.suv_factor().is_some() || varies {
        return None;
    }
    let unit = match volume.unit().label() {
        "" => "stored values without a unit",
        name => name,
    };
    Some(format!(
        "SUV cannot be computed: the files lack a usable unit, decay correction, weight, dose, \
         half-life or time. Shown in {unit}."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_written_in_the_unit_on_screen() {
        let suv = Unit {
            factor: 0.0005,
            name: SUV.into(),
        };
        let window = Window {
            center: 5000.0,
            width: 10000.0,
        };
        assert_eq!(suv.window(window), "WL: 2.50 WW: 5.00 SUVbw");
        let hu = Unit {
            factor: 1.0,
            name: "HU".into(),
        };
        let lung = Window {
            center: -500.0,
            width: 1400.0,
        };
        assert_eq!(hu.window(lung), "WL: -500 WW: 1400 HU");
        assert_eq!(number(-0.001, 10.0), "0.00");
    }

    #[test]
    fn colour_tables_start_clear_and_end_solid() {
        for c in CLUTS.iter() {
            assert!(c.table(false).0.iter().all(|e| e[3] == 255));
            let table = c.table(true).0;
            assert_eq!(table[0][3], 0, "{}", c.name);
            assert!(table[32..].iter().all(|e| e[3] == 255), "{}", c.name);
        }
        assert_eq!(CLUTS[0].colour(255), [255; 3]);
    }
}
