//! What the user has made: colour tables, opacity tables, windows, and the places of the texts
//! on the images. It is kept in the settings, whose files can come from anywhere, so nothing is
//! used without [`Own::checked`].
//!
//! Tables are used by name in all windows and on paper, so the program has one set of them, see
//! [`Own::install`]. A table that was in use once stays in memory: an image on the screen may
//! still have it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};
use viewer_types::Window;

use crate::annotation::{AnnotationField, AnnotationLayout};
use crate::color_table::{ColorTable, is_built_in};
use crate::source::PixelUnit;
use crate::viewport::WindowPreset;

/// Characters of a name.
pub const LONGEST_NAME: usize = 40;
/// Of each kind. More of them cannot be found in a menu.
pub const MOST_OWN: usize = 200;
/// Of a window, in the unit that it is written in.
const LARGEST: f64 = 1e9;

/// Without characters that cannot be seen, and not longer than a menu can show.
pub fn clean_name(name: &str) -> String {
    let seen = |c: &char| {
        // Marks of the writing direction could make a name look like another one.
        let turns = matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
        !c.is_control() && !turns
    };
    let seen: String = name
        .trim()
        .chars()
        .filter(seen)
        .take(LONGEST_NAME)
        .collect();
    seen.trim().to_owned()
}

/// A colour at a step of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorStop {
    pub at: u8,
    pub color: [u8; 3],
}

/// Between the stops the colours are mixed. Before the first and after the last one they stay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnColorTable {
    pub name: String,
    pub stops: Vec<ColorStop>,
}

impl OwnColorTable {
    /// From black to white.
    pub fn new() -> Self {
        let stop = |at| ColorStop { at, color: [at; 3] };
        Self {
            name: String::new(),
            stops: vec![stop(0), stop(255)],
        }
    }

    /// With as few stops as it takes to be at most `tolerance` steps of a colour away.
    pub fn of(name: &str, colors: &[[u8; 3]; 256], tolerance: u8) -> Self {
        let stop = |at: usize| ColorStop {
            at: at as u8,
            color: colors[at],
        };
        let mut stops = vec![stop(0)];
        let mut from = 0;
        while from < 255 {
            let fits = |to: usize| {
                (from + 1..to).all(|i| {
                    let mixed = mixed(stop(from), stop(to), i as u8);
                    let near = |c: usize| mixed[c].abs_diff(colors[i][c]) <= tolerance;
                    (0..3).all(near)
                })
            };
            let next = (from + 1..=255).take_while(|to| *to == from + 1 || fits(*to));
            from = next.last().unwrap_or(255);
            stops.push(stop(from));
        }
        Self {
            name: name.to_owned(),
            stops,
        }
    }

    pub fn colors(&self) -> [[u8; 3]; 256] {
        std::array::from_fn(|i| {
            let i = i as u8;
            let next = self.stops.iter().position(|s| s.at >= i);
            match next {
                None => self.stops.last().map_or([i; 3], |s| s.color),
                Some(0) => self.stops[0].color,
                Some(n) => mixed(self.stops[n - 1], self.stops[n], i),
            }
        })
    }

    pub fn table(&self) -> ColorTable {
        self.colors().map(|[r, g, b]| [r, g, b, 255])
    }

    /// Why it cannot be used.
    pub fn check(&self) -> Result<(), &'static str> {
        check_name(&self.name)?;
        if is_built_in(&self.name) || GRAY.contains(&self.name.as_str()) {
            return Err("The program has a table of this name. Please choose another one.");
        }
        let rising = self.stops.windows(2).all(|s| s[0].at < s[1].at);
        match self.stops.len() {
            0 | 1 => Err("A table needs two colours at least."),
            _ if !rising => Err("Two colours are at the same place."),
            _ => Ok(()),
        }
    }
}

impl Default for OwnColorTable {
    fn default() -> Self {
        Self::new()
    }
}

/// What plain grey is called, and the tables that only a series on top has.
const GRAY: [&str; 6] = ["No CLUT", "Gray", "Hot", "Warm", "Green", "PET"];

fn mixed(a: ColorStop, b: ColorStop, at: u8) -> [u8; 3] {
    let part = f64::from(at - a.at) / f64::from((b.at - a.at).max(1));
    std::array::from_fn(|c| {
        let [a, b] = [a, b].map(|s| f64::from(s.color[c]));
        (a + (b - a) * part).round() as u8
    })
}

fn check_name(name: &str) -> Result<(), &'static str> {
    match name {
        "" => Err("It needs a name."),
        n if clean_name(n) != n => Err("The name is too long or has characters that are not seen."),
        _ => Ok(()),
    }
}

/// How opaque the steps of a series on top are: points from the lowest step, 0, to the highest,
/// 255, with an opacity from 0 to 1.
///
/// As in Horos it is 0 at the lower end and 1 at the upper end where no point says something
/// else, and in between it goes straight from point to point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnOpacityTable {
    pub name: String,
    pub points: Vec<[f32; 2]>,
}

impl OwnOpacityTable {
    pub fn table(&self) -> [u8; 256] {
        let mut points = self.points.clone();
        if points.first().is_none_or(|p| p[0] > 0.0) {
            points.insert(0, [0.0, 0.0]);
        }
        if points.last().is_none_or(|p| p[0] < 255.0) {
            points.push([255.0, 1.0]);
        }
        let mut table = std::array::from_fn(|i| {
            let x = i as f32;
            let next = points.iter().position(|p| p[0] >= x);
            let next = next.unwrap_or(points.len() - 1).max(1);
            let ([x0, y0], [x1, y1]) = (points[next - 1], points[next]);
            let part = if x1 > x0 { (x - x0) / (x1 - x0) } else { 1.0 };
            let y = y0 + (y1 - y0) * part.clamp(0.0, 1.0);
            (y.clamp(0.0, 1.0) * 255.0).round() as u8
        });
        // The step of all that is outside of the series on top: nothing may be seen there.
        table[0] = 0;
        table
    }

    pub fn check(&self) -> Result<(), &'static str> {
        check_name(&self.name)?;
        if STANDARD.iter().any(|(name, _)| *name == self.name) {
            return Err("The program has a table of this name. Please choose another one.");
        }
        let inside = |p: &[f32; 2]| (0.0..=255.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]);
        if self.points.is_empty() || self.points.len() > 256 {
            return Err("A table needs between 1 and 256 points.");
        }
        if !self.points.iter().all(inside) {
            return Err("A point is outside of the table.");
        }
        if !self.points.windows(2).all(|p| p[0][0] < p[1][0]) {
            return Err("Two points are at the same place.");
        }
        Ok(())
    }
}

type Formula = fn(f64) -> f64;

/// Those of Horos, by their formulas.
const STANDARD: [(&str, Formula); 5] = [
    ("Logarithmic Table", |v| (1.0 + 9.0 * v).log10()),
    ("Logarithmic Inverse Table", |v| {
        1.0 - (1.0 + 9.0 * (1.0 - v)).log10()
    }),
    // One point at 180 with 5 %.
    ("Smooth Table", |v| {
        let x = v * 255.0;
        if x <= 180.0 {
            x / 180.0 * 0.05
        } else {
            0.05 + (x - 180.0) / 75.0 * 0.95
        }
    }),
    // The other two of the blending modes of the 2D viewer.
    ("High-Low-High Table", |v| (2.0 * v - 1.0).abs()),
    ("Low-High-Low Table", |v| 1.0 - (2.0 * v - 1.0).abs()),
];

/// A window with a name, for the images of one modality whose values have one unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnWindow {
    pub name: String,
    pub modality: String,
    /// `HU`, `SUV`, the unit of the file, or nothing where it names none. The same numbers mean
    /// something else in another one, so the window is not offered there.
    pub unit: String,
    pub center: f64,
    pub width: f64,
}

/// The unit in which windows of these images are kept. SUV where it can be computed: the factor
/// is another one for each patient.
fn window_unit(unit: &PixelUnit, suv_factor: Option<f64>) -> (String, f64) {
    match suv_factor.filter(|f| f.is_finite() && *f > 0.0) {
        Some(factor) => ("SUV".into(), factor),
        None => (unit.label().to_owned(), 1.0),
    }
}

impl OwnWindow {
    /// `window` is in the values of the images.
    pub fn new(
        name: &str,
        modality: &str,
        unit: &PixelUnit,
        suv_factor: Option<f64>,
        window: Window,
    ) -> Self {
        let (unit, factor) = window_unit(unit, suv_factor);
        Self {
            name: name.to_owned(),
            modality: modality.to_owned(),
            unit,
            center: window.center * factor,
            width: window.width * factor,
        }
    }

    pub fn check(&self) -> Result<(), &'static str> {
        check_name(&self.name)?;
        let small = |v: f64| v.is_finite() && v.abs() <= LARGEST;
        if !small(self.center) || !small(self.width) || self.width <= 0.0 {
            return Err("The width of a window has to be larger than 0.");
        }
        Ok(())
    }

    /// In the values of images, or nothing when it is not for them.
    pub fn preset(
        &self,
        modality: &str,
        unit: &PixelUnit,
        suv_factor: Option<f64>,
    ) -> Option<WindowPreset> {
        let (unit, factor) = window_unit(unit, suv_factor);
        (self.modality == modality && self.unit == unit).then(|| WindowPreset {
            name: self.name.clone(),
            center: self.center / factor,
            width: self.width / factor,
        })
    }
}

/// Which texts are in the corners, and where.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Texts {
    /// For every modality without own places. `None` is that of Horos.
    pub all: Option<AnnotationLayout>,
    pub by_modality: BTreeMap<String, AnnotationLayout>,
}

impl Texts {
    pub fn layout(&self, modality: Option<&str>) -> AnnotationLayout {
        let own = modality.and_then(|m| self.by_modality.get(m));
        own.or(self.all.as_ref()).cloned().unwrap_or_default()
    }
}

/// Everything that the user has made.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Own {
    pub colors: Vec<OwnColorTable>,
    pub opacities: Vec<OwnOpacityTable>,
    pub windows: Vec<OwnWindow>,
    pub texts: Texts,
}

impl Own {
    /// Without what cannot be used, and with the texts that are always there.
    pub fn checked(&self) -> Self {
        let mut names = BTreeSet::new();
        let mut colors = self.colors.clone();
        colors.retain(|t| t.check().is_ok() && names.insert(t.name.clone()));
        names.clear();
        let mut opacities = self.opacities.clone();
        opacities.retain(|t| t.check().is_ok() && names.insert(t.name.clone()));
        let mut windows = self.windows.clone();
        windows.retain(|w| w.check().is_ok());
        colors.truncate(MOST_OWN);
        opacities.truncate(MOST_OWN);
        windows.truncate(MOST_OWN);
        let texts = &self.texts;
        let by_modality = texts.by_modality.iter().take(MOST_OWN);
        let texts = Texts {
            all: texts.all.as_ref().map(AnnotationLayout::checked),
            by_modality: by_modality.map(|(m, l)| (m.clone(), l.checked())).collect(),
        };
        Self {
            colors,
            opacities,
            windows,
            texts,
        }
    }

    /// Makes it what all windows and the printer use.
    pub fn install(&self) {
        let own = self.checked();
        let mut kept = kept();
        kept.colors.now = own
            .colors
            .iter()
            .map(|t| kept.colors.keep(&t.name, t.table()))
            .collect();
        kept.opacities.now = own
            .opacities
            .iter()
            .map(|t| kept.opacities.keep(&t.name, t.table()))
            .collect();
        kept.own = Arc::new(own);
    }
}

/// What was installed last.
pub fn own() -> Arc<Own> {
    Arc::clone(&kept().own)
}

/// The windows of the user for these images, in their values.
pub fn own_windows(modality: &str, unit: &PixelUnit, suv_factor: Option<f64>) -> Vec<WindowPreset> {
    let own = own();
    let fits = |w: &OwnWindow| w.preset(modality, unit, suv_factor);
    own.windows.iter().filter_map(fits).collect()
}

/// Every version of the tables, and the place of those that are offered now.
struct Tables<T: 'static> {
    all: Vec<(&'static str, &'static T)>,
    now: Vec<usize>,
}

impl<T: PartialEq> Tables<T> {
    fn keep(&mut self, name: &str, table: T) -> usize {
        let there = self.all.iter().position(|t| t.0 == name && *t.1 == table);
        there.unwrap_or_else(|| {
            let name = Box::leak(name.to_owned().into_boxed_str());
            self.all.push((name, Box::leak(Box::new(table))));
            self.all.len() - 1
        })
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.now.iter().copied().find(|i| self.all[*i].0 == name)
    }
}

struct Kept {
    own: Arc<Own>,
    colors: Tables<ColorTable>,
    opacities: Tables<[u8; 256]>,
}

fn kept() -> std::sync::MutexGuard<'static, Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    let kept = KEPT.get_or_init(|| {
        let mut opacities = Tables {
            all: Vec::new(),
            now: Vec::new(),
        };
        for (name, formula) in STANDARD {
            let mut table = std::array::from_fn(|i| {
                let opacity = formula(i as f64 / 255.0);
                (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
            });
            table[0] = 0;
            opacities.keep(name, table);
        }
        Mutex::new(Kept {
            own: Arc::default(),
            colors: Tables {
                all: Vec::new(),
                now: Vec::new(),
            },
            opacities,
        })
    });
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The colour tables of the user, in their order.
pub fn own_color_tables() -> Vec<(&'static str, &'static ColorTable)> {
    let kept = kept();
    kept.colors
        .now
        .iter()
        .map(|i| kept.colors.all[*i])
        .collect()
}

/// Those of Horos and then those of the user, with the numbers for [`opacity_table`].
pub fn opacity_tables() -> Vec<(usize, &'static str)> {
    let kept = kept();
    let all = (0..STANDARD.len()).chain(kept.opacities.now.iter().copied());
    all.map(|i| (i, kept.opacities.all[i].0)).collect()
}

/// A number means the same table until the end of the program.
pub fn opacity_table(number: usize) -> Option<(&'static str, &'static [u8; 256])> {
    kept().opacities.all.get(number).copied()
}

pub fn find_opacity_table(name: &str) -> Option<usize> {
    let standard = STANDARD.iter().position(|t| t.0 == name);
    standard.or_else(|| kept().opacities.find(name))
}

impl AnnotationLayout {
    /// The corners in the order of [`crate::annotation_lines`].
    pub fn corners(&self) -> [&Vec<Vec<AnnotationField>>; 4] {
        [
            &self.top_left,
            &self.top_right,
            &self.bottom_left,
            &self.bottom_right,
        ]
    }

    pub fn corners_mut(&mut self) -> [&mut Vec<Vec<AnnotationField>>; 4] {
        [
            &mut self.top_left,
            &mut self.top_right,
            &mut self.bottom_left,
            &mut self.bottom_right,
        ]
    }

    pub fn retain(&mut self, keep: impl Fn(AnnotationField) -> bool) {
        for corner in self.corners_mut() {
            corner.iter_mut().for_each(|line| line.retain(|f| keep(*f)));
            corner.retain(|line| !line.is_empty());
        }
    }

    /// The corner of a field and its line.
    pub fn place(&self, field: AnnotationField) -> Option<[usize; 2]> {
        let corners = self.corners().into_iter().enumerate();
        let mut places = corners.filter_map(|(corner, lines)| {
            let line = lines.iter().position(|line| line.contains(&field))?;
            Some([corner, line])
        });
        places.next()
    }

    /// Every field once, and those that must not be missing at their usual place.
    pub fn checked(&self) -> Self {
        let mut made = self.clone();
        let mut there = BTreeSet::new();
        for corner in made.corners_mut() {
            for line in corner.iter_mut() {
                line.retain(|f| there.insert(*f));
            }
            corner.retain(|line| !line.is_empty());
        }
        let usual = Self::default();
        for field in AnnotationField::ALL {
            if field.is_fixed()
                && !there.contains(&field)
                && let Some([corner, _]) = usual.place(field)
            {
                made.corners_mut()[corner].push(vec![field]);
            }
        }
        made
    }

    /// Moves a field to the end of a corner, or takes it away. Those that must not be missing
    /// stay where they are then.
    pub fn put(&mut self, field: AnnotationField, corner: Option<usize>) {
        if corner.is_none() && field.is_fixed() {
            return;
        }
        self.retain(|f| f != field);
        if let Some(corner) = corner.filter(|c| *c < 4) {
            self.corners_mut()[corner].push(vec![field]);
        }
    }

    /// Moves the line of a field up or down in its corner.
    pub fn shift(&mut self, field: AnnotationField, down: bool) {
        let Some([corner, line]) = self.place(field) else {
            return;
        };
        let lines = &mut *self.corners_mut()[corner];
        let other = if down { line + 1 } else { line.wrapping_sub(1) };
        if other < lines.len() {
            lines.swap(line, other);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AnnotationField as F;

    fn stop(at: u8, color: [u8; 3]) -> ColorStop {
        ColorStop { at, color }
    }

    #[test]
    fn colours_are_mixed_between_the_stops() {
        let table = OwnColorTable {
            name: "Own".into(),
            stops: vec![
                stop(10, [0, 100, 200]),
                stop(20, [100, 100, 0]),
                stop(200, [10, 20, 30]),
            ],
        };
        assert_eq!(table.check(), Ok(()));
        let colors = table.colors();
        assert_eq!(colors[0], [0, 100, 200]);
        assert_eq!(colors[10], [0, 100, 200]);
        // By hand: 3 of 10 steps are 0.3 of the way.
        assert_eq!(colors[13], [30, 100, 140]);
        assert_eq!(colors[20], [100, 100, 0]);
        // Half of 180 steps.
        assert_eq!(colors[110], [55, 60, 15]);
        assert_eq!(colors[255], [10, 20, 30]);
        assert_eq!(table.table()[13], [30, 100, 140, 255]);
        let gray: Vec<_> = (0..=255_u8).map(|i| [i; 3]).collect();
        assert_eq!(OwnColorTable::new().colors().to_vec(), gray);
    }

    #[test]
    fn a_table_becomes_stops_and_stays_the_same() {
        for name in crate::color_table_names() {
            let table = crate::color_table(name).unwrap();
            let colors = table.map(|[r, g, b, _]| [r, g, b]);
            let exact = OwnColorTable::of("Copy", &colors, 0);
            assert_eq!(exact.colors(), colors, "{name}");
            let near = OwnColorTable::of("Copy", &colors, 4);
            let found = near.colors();
            let both = found.iter().flatten().zip(colors.iter().flatten());
            let worst = both.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 4, "{name}: {worst}");
            assert!(near.stops.len() <= exact.stops.len());
            assert_eq!(near.check(), Ok(()));
        }
        let gray: [[u8; 3]; 256] = std::array::from_fn(|i| [i as u8; 3]);
        assert_eq!(OwnColorTable::of("Copy", &gray, 0).stops.len(), 2);
    }

    #[test]
    fn what_cannot_be_used_is_said() {
        let table = |name: &str, stops: Vec<ColorStop>| OwnColorTable {
            name: name.into(),
            stops,
        };
        let two = vec![stop(0, [0; 3]), stop(255, [255; 3])];
        for name in ["", "Jet", "PET", "No CLUT", "two\nlines", &"x".repeat(41)] {
            assert!(table(name, two.clone()).check().is_err(), "{name}");
        }
        assert!(table("Own", vec![stop(3, [0; 3])]).check().is_err());
        let same = vec![stop(3, [0; 3]), stop(3, [9; 3])];
        assert!(table("Own", same).check().is_err());
        assert_eq!(clean_name("  A\u{202e}b\u{0}c \n"), "Abc");

        let opacity = |points: Vec<[f32; 2]>| OwnOpacityTable {
            name: "Own".into(),
            points,
        };
        assert_eq!(opacity(vec![[3.0, 0.5]]).check(), Ok(()));
        for points in [
            vec![],
            vec![[3.0, 1.5]],
            vec![[-1.0, 0.5]],
            vec![[f32::NAN, 0.5]],
            vec![[9.0, 0.1], [3.0, 0.5]],
        ] {
            assert!(opacity(points).check().is_err());
        }
    }

    /// By hand and by the formulas of Horos.
    #[test]
    fn opacity_goes_from_point_to_point() {
        let table = OwnOpacityTable {
            name: "Own".into(),
            points: vec![[100.0, 0.2], [200.0, 0.8]],
        }
        .table();
        assert_eq!(table[0], 0);
        // 0.1, 0.2, 0.5, 0.8 and 1 of 255.
        let some = [50, 100, 150, 200, 255].map(|i| table[i]);
        assert_eq!(some, [26, 51, 128, 204, 255]);
        let ends = OwnOpacityTable {
            name: "Own".into(),
            points: vec![[0.0, 1.0], [255.0, 0.0]],
        }
        .table();
        // Falling; but what is outside of the series is not seen.
        assert_eq!((ends[0], ends[1], ends[255]), (0, 254, 0));

        let of = |name| opacity_table(find_opacity_table(name).unwrap()).unwrap().1;
        // log10(1 + 9 * 51 / 255) = log10(2.8) = 0.4472.
        assert_eq!(of("Logarithmic Table")[51], 114);
        assert_eq!(of("Logarithmic Table")[255], 255);
        // 1 - log10(1 + 9 * 0.2) = 0.5528 at 204.
        assert_eq!(of("Logarithmic Inverse Table")[204], 141);
        // 0.025 at 90, and 0.05 + 0.95 / 75 * 25 = 0.3667 at 205.
        assert_eq!(of("Smooth Table")[90], 6);
        assert_eq!(of("Smooth Table")[205], 94);
        assert_eq!(find_opacity_table("nothing"), None);
    }

    #[test]
    fn a_window_is_only_for_its_modality_and_unit() {
        let window = |center, width| Window { center, width };
        let hu = PixelUnit::Hounsfield;
        let liver = OwnWindow::new("Liver", "CT", &hu, None, window(60.0, 150.0));
        assert_eq!((liver.unit.as_str(), liver.center), ("HU", 60.0));
        let found = liver.preset("CT", &hu, None).unwrap();
        assert_eq!((found.center, found.width), (60.0, 150.0));
        assert_eq!(liver.preset("MR", &hu, None), None);
        assert_eq!(liver.preset("CT", &PixelUnit::Unspecified, None), None);

        // SUV 2 and 4, with 0.0005 SUV for each Bq/ml, and at another patient 0.001.
        let bq = PixelUnit::Other("Bq/ml".into());
        let suv = OwnWindow::new("Low", "PT", &bq, Some(0.0005), window(4000.0, 8000.0));
        assert_eq!(
            (suv.unit.as_str(), suv.center, suv.width),
            ("SUV", 2.0, 4.0)
        );
        let other = suv.preset("PT", &bq, Some(0.001)).unwrap();
        assert_eq!((other.center, other.width), (2000.0, 4000.0));
        // Without the factor the numbers would mean something else.
        assert_eq!(suv.preset("PT", &bq, None), None);
        let raw = OwnWindow::new("Raw", "PT", &bq, None, window(4000.0, 8000.0));
        assert_eq!(raw.unit, "Bq/ml");
        assert_eq!(raw.preset("PT", &bq, Some(0.001)), None);
        assert!(raw.preset("PT", &bq, None).is_some());
        for width in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let bad = OwnWindow {
                width,
                ..raw.clone()
            };
            assert!(bad.check().is_err());
        }
    }

    #[test]
    fn some_texts_are_always_there() {
        let empty = AnnotationLayout {
            top_left: Vec::new(),
            top_right: vec![vec![F::Zoom, F::Modality], vec![F::Zoom]],
            bottom_left: vec![vec![]],
            bottom_right: Vec::new(),
        };
        let made = empty.checked();
        let always = [
            F::PatientName,
            F::Image,
            F::Instance,
            F::Window,
            F::Projection,
            F::Lossy,
        ];
        for field in always {
            assert!(field.is_fixed());
            assert_eq!(
                made.place(field).map(|p| p[0]),
                AnnotationLayout::default().place(field).map(|p| p[0])
            );
        }
        let count = made.corners().into_iter().flatten().flatten().count();
        assert_eq!(count, always.len() + 2);
        // The usual one has every field but the date of the study, which is in that of the
        // image, and is not changed.
        let usual = AnnotationLayout::default();
        assert_eq!(usual.checked(), usual);
        let missing = F::ALL.into_iter().filter(|f| usual.place(*f).is_none());
        assert_eq!(missing.collect::<Vec<_>>(), [F::StudyDate]);
    }

    #[test]
    fn texts_go_to_another_corner() {
        let mut layout = AnnotationLayout::default();
        layout.put(F::PatientName, None);
        assert_eq!(layout.place(F::PatientName), Some([1, 0]));
        layout.put(F::PatientName, Some(3));
        assert_eq!(layout.place(F::PatientName), Some([3, 1]));
        layout.shift(F::PatientName, false);
        layout.shift(F::PatientName, false);
        assert_eq!(layout.place(F::PatientName), Some([3, 0]));
        layout.shift(F::PatientName, true);
        assert_eq!(layout.place(F::PatientName), Some([3, 1]));
        layout.put(F::ImageSize, None);
        assert_eq!(layout.place(F::ImageSize), None);
        assert_eq!(layout.place(F::ViewSize), Some([0, 0]));
        // One of two on a line.
        layout.put(F::PatientSex, None);
        assert_eq!(layout.place(F::PatientBirthDate), Some([1, 1]));
        assert_eq!(layout.checked(), layout);

        let mut texts = Texts::default();
        assert_eq!(texts.layout(Some("CT")), AnnotationLayout::default());
        texts.by_modality.insert("CT".into(), layout.clone());
        assert_eq!(texts.layout(Some("CT")), layout);
        assert_eq!(texts.layout(Some("MR")), AnnotationLayout::default());
        assert_eq!(texts.layout(None), AnnotationLayout::default());
    }

    /// The only test that installs something, as all of them share it.
    #[test]
    fn a_changed_table_does_not_change_the_one_before() {
        let table = |color| OwnColorTable {
            name: "Of the test".into(),
            stops: vec![stop(0, [0; 3]), stop(255, color)],
        };
        let opacity = |y| OwnOpacityTable {
            name: "Of the test".into(),
            points: vec![[128.0, y]],
        };
        let bad = OwnColorTable {
            name: "Jet".into(),
            ..OwnColorTable::new()
        };
        let install = |color, y| {
            Own {
                colors: vec![table(color), bad.clone(), table([9; 3])],
                opacities: vec![opacity(y)],
                ..Own::default()
            }
            .install();
        };
        let built_in = *crate::color_table("Jet").unwrap();
        install([255, 0, 0], 0.5);
        assert_eq!(own_color_tables().len(), 1);
        let red = crate::color_table("Of the test").unwrap();
        let half = find_opacity_table("Of the test").unwrap();
        install([0, 0, 255], 0.25);
        let blue = crate::color_table("Of the test").unwrap();
        let quarter = find_opacity_table("Of the test").unwrap();
        assert_eq!((red[255], blue[255]), ([255, 0, 0, 255], [0, 0, 255, 255]));
        assert_eq!(opacity_table(half).unwrap().1[128], 128);
        assert_eq!(opacity_table(quarter).unwrap().1[128], 64);
        assert_eq!(opacity_tables().len(), STANDARD.len() + 1);
        // The same as before is the same again.
        install([255, 0, 0], 0.5);
        assert!(std::ptr::eq(
            crate::color_table("Of the test").unwrap(),
            red
        ));
        assert_eq!(find_opacity_table("Of the test"), Some(half));
        assert_eq!(*crate::color_table("Jet").unwrap(), built_in);
        Own::default().install();
        assert_eq!(crate::color_table("Of the test"), None);
        assert_eq!(find_opacity_table("Of the test"), None);
        assert_eq!(opacity_table(half).unwrap().0, "Of the test");
    }
}
