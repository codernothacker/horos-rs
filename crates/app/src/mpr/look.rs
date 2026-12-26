//! Windows, colours and units of a volume.

use crate::viewer::pet::drag_upper;
use serde::{Deserialize, Serialize};
use std::ops::Index;
use std::sync::{PoisonError, RwLock};
pub use viewer_engine::DisplayUnit as Unit;
use viewer_engine::{
    PixelUnit, WindowPreset, Windowing, color_table, color_table_names, find_opacity_table,
    opacity_table, own_color_tables, own_windows, usual_presets,
};
use viewer_mpr::{Sample, SeriesVolume, Warning};
use viewer_render::Clut;
use viewer_types::{VoiFunction, Window};

#[derive(Clone, PartialEq)]
pub struct Colours {
    pub name: &'static str,
    colours: [[u8; 3]; 256],
}

impl Colours {
    fn made(name: &'static str, colour: impl Fn(usize) -> [u8; 3]) -> Self {
        let colours = std::array::from_fn(colour);
        Self { name, colours }
    }

    pub fn table(&self, opacity: Opacity) -> Clut {
        Clut(std::array::from_fn(|i| {
            let [r, g, b] = self.colours[i];
            let alpha = match opacity {
                Opacity::Solid => 255,
                Opacity::Even => (i * 8).min(255) as u8,
                Opacity::Rising => i as u8,
                Opacity::Falling => 255 - i as u8,
                Opacity::Table(n, falling) => {
                    let at = if falling { 255 - i } else { i };
                    opacity_table(n.into()).map_or(0, |t| t.1[at])
                }
            };
            [r, g, b, alpha]
        }))
    }

    /// For the sample in the menu.
    pub fn colour(&self, i: usize) -> [u8; 3] {
        self.colours[i]
    }
}

/// How opaque the steps of a colour table are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Opacity {
    /// Of a volume on its own.
    Solid,
    /// The same everywhere over another volume. Only the lowest steps are transparent: where
    /// nothing is taken up, the base stays as it is.
    Even,
    /// Over another volume, in proportion to the value: nothing at the lower end of the
    /// window, all at the upper end.
    Rising,
    /// The same where the grey is inverted, so that large values have the low steps.
    Falling,
    /// Over another volume, as a table says, see [`opacity_table`]. The second part is for
    /// inverted grey.
    Table(u16, bool),
}

fn ramp(i: usize, start: usize, length: usize) -> u8 {
    (i.saturating_sub(start) * 255 / length).min(255) as u8
}

/// Our own ones first, then those that the 2D viewer has too, and then those of the user. The
/// first one is plain grey and needs no table when it is the base.
pub static CLUTS: Cluts = Cluts(RwLock::new(Vec::new()));

/// More versions of the tables of a user than this are not offered until the next start, as
/// each window has a place for all of them.
pub const MOST_CLUTS: usize = 1024;

/// A number means the same colours until the end of the program. When the user changes a table,
/// the new one gets another number, and the old one is not offered any more.
pub struct Cluts(RwLock<Vec<&'static Colours>>);

impl Cluts {
    /// With those that the user has made since.
    fn all(&self) -> Vec<&'static Colours> {
        let own = own_color_tables();
        let same = |c: &Colours, table: &[[u8; 4]; 256]| {
            let pairs = c.colours.iter().zip(table);
            pairs.into_iter().all(|(a, b)| *a == b[..3])
        };
        let there = |all: &[&Colours]| {
            let found = |(name, table): &(&str, &[[u8; 4]; 256])| {
                all.iter().any(|c| c.name == *name && same(c, table))
            };
            !all.is_empty() && own.iter().all(found)
        };
        {
            let all = self.0.read().unwrap_or_else(PoisonError::into_inner);
            if there(&all) || all.len() >= MOST_CLUTS {
                return all.clone();
            }
        }
        let mut all = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if all.is_empty() {
            let usual = usual_cluts().into_iter();
            all.extend(usual.map(|c| &*Box::leak(Box::new(c))));
        }
        for (name, table) in &own {
            if all.len() < MOST_CLUTS && !all.iter().any(|c| c.name == *name && same(c, table)) {
                let made = Colours::made(name, |i| [table[i][0], table[i][1], table[i][2]]);
                all.push(Box::leak(Box::new(made)));
            }
        }
        all.clone()
    }

    /// What can be chosen, with its number.
    pub fn offered(&self) -> Vec<(usize, &'static Colours)> {
        let own = own_color_tables();
        let all: Vec<_> = self.all().into_iter().enumerate().collect();
        let usual = usual_count();
        let now = |(i, c): &(usize, &Colours)| {
            let same = |t: &(&str, &[[u8; 4]; 256])| {
                t.0 == c.name && c.colours.iter().zip(t.1).all(|(a, b)| *a == b[..3])
            };
            *i < usual || own.iter().any(same)
        };
        all.into_iter().filter(now).collect()
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        let offered = self.offered();
        offered.into_iter().find(|c| c.1.name == name).map(|c| c.0)
    }

    #[cfg(test)]
    pub fn iter(&self) -> impl Iterator<Item = &'static Colours> {
        self.all().into_iter()
    }
}

impl Index<usize> for Cluts {
    type Output = Colours;

    fn index(&self, i: usize) -> &Colours {
        let there = |i: usize| {
            let all = self.0.read().unwrap_or_else(PoisonError::into_inner);
            all.get(i).copied()
        };
        there(i).unwrap_or_else(|| self.all()[i])
    }
}

fn usual_count() -> usize {
    OWN_CLUTS + color_table_names().count()
}

/// Of [`usual_cluts`], those that only exist here.
const OWN_CLUTS: usize = 5;

fn usual_cluts() -> Vec<Colours> {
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
        // From black over red and yellow to white, as Horos lays PET over CT.
        Colours::made("PET", |i| {
            [ramp(i, 0, 128), ramp(i, 128, 64), ramp(i, 192, 63)]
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
}

/// As Horos calls plain grey.
const NO_CLUT: &str = "No CLUT";
pub const HOT: usize = 1;
pub const PET: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// In the values of the volume, whatever the unit on screen.
    pub window: Window,
    pub voi: VoiFunction,
    pub invert: bool,
    /// Into [`CLUTS`].
    pub clut: usize,
    /// Over another volume the opacity grows with the value, instead of being the same
    /// everywhere.
    pub by_value: bool,
    /// How it grows, as the number of an [`opacity_table`]; evenly without one. Only together
    /// with `by_value`.
    pub opacity_table: Option<u16>,
    /// The lower end of the window stays here while it is dragged. Not kept in files.
    pub least: Option<f64>,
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
            by_value: false,
            opacity_table: None,
            least: None,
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
    #[serde(default)]
    by_value: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opacity_table: Option<String>,
}

impl SavedLook {
    /// Between the second and the third of four looks, as `number` mixes four numbers. What
    /// cannot be mixed is that of `now`.
    pub fn between(around: [&Self; 4], now: &Self, number: impl Fn([f64; 4]) -> f64) -> Self {
        Self {
            center: number(around.map(|l| l.center)),
            width: number(around.map(|l| l.width)),
            ..now.clone()
        }
    }

    pub fn is_usable(&self) -> bool {
        self.center.is_finite() && self.width.is_finite() && self.width > 0.0
    }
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
            by_value: false,
            opacity_table: None,
            least: None,
        }
    }

    /// The start of a volume over another one, and its opacity.
    pub fn on_top(volume: &SeriesVolume, pet_over_ct: bool) -> Self {
        Self {
            clut: if pet_over_ct { PET } else { HOT },
            by_value: pet_over_ct,
            ..Self::of(volume)
        }
    }

    /// Of a volume over another one, whose own grey is `inverted`.
    pub fn opacity(&self, inverted: bool) -> Opacity {
        let falling = self.invert != inverted;
        match (self.by_value, self.opacity_table, falling) {
            (false, ..) => Opacity::Even,
            (true, Some(table), _) => Opacity::Table(table, falling),
            (true, None, false) => Opacity::Rising,
            (true, None, true) => Opacity::Falling,
        }
    }

    /// By its name, or evenly when there is none of this name.
    pub fn set_opacity_table(&mut self, name: Option<&str>) {
        let table = name.and_then(find_opacity_table);
        self.opacity_table = table.and_then(|n| n.try_into().ok());
        self.by_value |= self.opacity_table.is_some();
    }

    pub fn opacity_name(&self) -> Option<&'static str> {
        let table = self.opacity_table.filter(|_| self.by_value)?;
        Some(opacity_table(table.into())?.0)
    }

    /// The tables of the same names as they are now.
    pub fn renew(&mut self) {
        self.clut = CLUTS.find(CLUTS[self.clut].name).unwrap_or(self.clut);
        if let Some(name) = self.opacity_name()
            && let Some(table) = find_opacity_table(name)
        {
            self.opacity_table = table.try_into().ok();
        }
    }

    /// Whether what lies outside of a volume over another one is transparent as a very large
    /// value, not as a very small one.
    pub fn outside_is_high(&self, inverted: bool) -> bool {
        !self.by_value && self.invert != inverted
    }

    /// As in the 2D viewer: right widens, up raises the level, and the speed follows the
    /// width.
    pub fn drag(&mut self, dx: f64, dy: f64) {
        if let Some(least) = self.least {
            let exact = Windowing {
                window: self.window,
                function: self.voi,
            }
            .to_exact();
            self.window = drag_upper(exact.window, least, dy);
            self.voi = exact.function;
            return;
        }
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

    /// The colour table and the inversion of images. A table that is not there is grey.
    pub fn take_colours(&mut self, (table, invert): &(Option<String>, bool)) {
        let table = table.as_deref().and_then(|name| CLUTS.find(name));
        (self.clut, self.invert) = (table.unwrap_or(0), *invert);
    }

    pub fn save(&self) -> SavedLook {
        SavedLook {
            center: self.window.center,
            width: self.window.width,
            invert: self.invert,
            clut: CLUTS[self.clut].name.into(),
            by_value: self.by_value,
            opacity_table: self.opacity_name().map(Into::into),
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
        self.clut = CLUTS.find(&saved.clut).unwrap_or(0);
        self.by_value = saved.by_value;
        self.set_opacity_table(saved.opacity_table.as_deref());
    }
}

pub fn is_pet_over_ct(top: &str, base: &str) -> bool {
    top == "PT" && base == "CT"
}

/// Opacity of a volume over another one at the start. Growing with the value it needs no
/// limit: the base is seen wherever little is taken up.
pub fn first_opacity(by_value: bool) -> f32 {
    if by_value { 1.0 } else { 0.5 }
}

/// The opacity in words, for the image.
pub fn opacity_text(opacity: f32, look: &Look) -> String {
    let percent = (opacity * 100.0).round();
    match (look.by_value, look.opacity_name()) {
        (true, Some(name)) => format!("up to {percent} % by \u{201c}{name}\u{201d}"),
        (true, None) => format!("up to {percent} % by value"),
        (false, _) => format!("{percent} % everywhere"),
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

/// The unit in which the values of a volume are shown.
pub fn unit_of(volume: &SeriesVolume) -> Unit {
    Unit::new(volume.suv_factor(), volume.unit().label())
}

/// Windows to choose from: usual ones for the modality and those of the user, and those of the
/// file.
pub fn presets(volume: &SeriesVolume) -> [Vec<WindowPreset>; 2] {
    let modality = volume.modality().unwrap_or_default();
    let mut usual = usual_presets(modality, volume.suv_factor());
    usual.extend(own_windows(modality, volume.unit(), volume.suv_factor()));
    [usual, volume.presets().to_vec()]
}

/// Always names the kind of SUV.
const SUV: &str = "SUVbw";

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
            Warning::ChangedValues { .. } => "Pixel values changed by hand",
            Warning::UnknownSides => "Sides of the patient unknown",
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
    fn colour_tables_start_clear_and_end_solid() {
        for c in CLUTS.iter() {
            assert!(c.table(Opacity::Solid).0.iter().all(|e| e[3] == 255));
            let table = c.table(Opacity::Even).0;
            assert_eq!(table[0][3], 0, "{}", c.name);
            assert!(table[32..].iter().all(|e| e[3] == 255), "{}", c.name);
        }
        assert_eq!(CLUTS[0].colour(255), [255; 3]);
        assert_eq!((CLUTS[HOT].name, CLUTS[PET].name), ("Hot", "PET"));
        let pet = [0, 64, 128, 160, 192, 255].map(|i| CLUTS[PET].colour(i));
        let [black, dark, red, orange, yellow, white] = pet;
        assert_eq!((black, dark, red), ([0; 3], [127, 0, 0], [255, 0, 0]));
        assert_eq!((orange, yellow), ([255, 127, 0], [255, 255, 0]));
        assert_eq!(white, [255; 3]);
    }

    /// By hand, on a base of 100: none at the lower end of the window, a fifth at a fifth of
    /// it, and all at the upper end. Also where the grey is inverted: large values are still
    /// the ones that are seen.
    #[test]
    fn opacity_grows_with_the_value() {
        use crate::mpr::gpu::{Looks, display, plain_frame};
        let window = Window {
            center: 127.5,
            width: 255.0,
        };
        let look = |clut, invert, by_value| Look {
            window,
            invert,
            clut,
            by_value,
            ..Look::default()
        };
        let size = [4, 1];
        let base = plain_frame(size, vec![100.0; 4]);
        let render = |top: Look, opacity: f32, inverted: bool| {
            let low = if top.outside_is_high(inverted) {
                1e30
            } else {
                -1e30
            };
            let frames = [base.clone(), plain_frame(size, vec![low, 0.0, 51.0, 255.0])];
            let looks = Looks {
                base: look(0, false, false),
                base_inverted: false,
                over: Some((top, inverted, opacity)),
            };
            let tables = looks.tables(|i, o| CLUTS[i].table(o));
            let clut = |i: usize, o: Opacity| tables.get(i, o);
            let params = display(&frames, size, &looks, clut).unwrap();
            let all = viewer_render::reference::render(&params, size).unwrap();
            all.into_iter()
                .map(|p| p.map(|v| (v * 255.0).round() as u8))
                .collect::<Vec<_>>()
        };
        let same = [100; 3];
        // Step 51 of the table is (101, 0, 0): 80 + 20.2 and 80.
        let rising = render(look(PET, false, true), 1.0, false);
        assert_eq!(rising, [same, same, [100, 80, 80], [255; 3]]);
        let half = render(look(PET, false, true), 0.5, false);
        assert_eq!(half, [same, same, [100, 90, 90], [178; 3]]);
        // Inverted, 51 has the grey 204 and 255 is black.
        for (invert, inverted) in [(true, false), (false, true)] {
            let falling = render(look(0, invert, true), 1.0, inverted);
            assert_eq!(falling, [same, same, [121; 3], [0; 3]]);
        }
        let even = render(look(PET, false, false), 0.5, false);
        assert_eq!(even, [same, same, [101, 50, 50], [178; 3]]);
        let even = render(look(0, true, false), 0.5, false);
        assert_eq!(even, [same, [178; 3], [152; 3], same]);
    }

    /// Those that were saved before this choice existed stay as they were.
    #[test]
    fn old_looks_have_the_same_opacity_everywhere() {
        let old = r#"{"center":1.0,"width":2.0,"invert":false,"clut":"Hot"}"#;
        let mut look = Look {
            by_value: true,
            ..Look::default()
        };
        look.restore(&serde_json::from_str(old).unwrap());
        assert_eq!((look.clut, look.by_value), (HOT, false));
        let new = Look {
            by_value: true,
            clut: PET,
            ..look
        };
        let text = serde_json::to_string(&new.save()).unwrap();
        let mut back = Look::default();
        back.restore(&serde_json::from_str(&text).unwrap());
        assert_eq!((back.clut, back.by_value), (PET, true));
    }
}
