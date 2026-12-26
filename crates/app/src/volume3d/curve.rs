//! How values become opacity and colour in volume rendering: two lists that can be edited,
//! both over the same range of values. No widgets.

use crate::mpr::look::CLUTS;
use serde::{Deserialize, Serialize};
use viewer_render::{Preset, RenderError, Shading, TransferFunction, TransferPoint, VolumeLook};
use viewer_types::Window;

/// Points closer than this, as a part of the range, would be one on the graphics device.
const GAP: f64 = 1e-3;
/// Nobody edits more by hand.
pub const MOST: usize = 24;

/// The light on surfaces, with the names of Horos.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub ambient: f32,
    pub diffuse: f32,
    pub specular: f32,
    pub power: f32,
}

impl Default for Light {
    fn default() -> Self {
        Self::PRESETS[0].1
    }
}

impl Light {
    /// The first is for the start. The others are those of Horos.
    pub const PRESETS: [(&str, Self); 5] = {
        const fn light(ambient: f32, diffuse: f32, specular: f32, power: f32) -> Light {
            Light {
                ambient,
                diffuse,
                specular,
                power,
            }
        }
        [
            ("Standard", light(0.25, 0.75, 0.2, 16.0)),
            ("Bright", light(0.15, 0.9, 0.3, 15.0)),
            ("Glossy Bone", light(0.15, 0.24, 1.17, 6.98)),
            ("Glossy Vascular", light(0.15, 0.28, 1.42, 50.0)),
            ("Endoscopy", light(0.12, 0.64, 0.73, 50.0)),
        ]
    };

    /// Of the four numbers.
    pub const RANGES: [std::ops::RangeInclusive<f32>; 4] =
        [0.0..=1.0, 0.0..=1.0, 0.0..=2.0, 1.0..=100.0];

    fn numbers(&self) -> [f32; 4] {
        [self.ambient, self.diffuse, self.specular, self.power]
    }

    fn is_usable(&self) -> bool {
        let numbers = self.numbers();
        Self::RANGES
            .iter()
            .zip(&numbers)
            .all(|(r, n)| r.contains(n))
    }

    pub fn shading(&self) -> Shading {
        Shading {
            ambient: self.ambient,
            diffuse: self.diffuse,
            specular: self.specular,
            power: self.power,
        }
    }
}

/// The opacity of 1 mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Knot {
    /// 0 to 1 over the range.
    pub at: f64,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    pub at: f64,
    pub color: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    /// The values from the first to the last point, as a window.
    center: f64,
    width: f64,
    opacity: Vec<Knot>,
    colors: Vec<Stop>,
    pub shading: bool,
    #[serde(default)]
    pub light: Light,
    /// Of the preset it comes from, as long as only its window was changed.
    #[serde(default)]
    pub name: String,
}

/// Something with a place on the range.
trait Point: Copy {
    fn at(&self) -> f64;
    fn moved(self, at: f64) -> Self;
    fn between(a: &Self, b: &Self, part: f64) -> Self;
}

fn mix(a: f32, b: f32, part: f64) -> f32 {
    (f64::from(a) + (f64::from(b) - f64::from(a)) * part) as f32
}

impl Point for Knot {
    fn at(&self) -> f64 {
        self.at
    }

    fn moved(self, at: f64) -> Self {
        Self { at, ..self }
    }

    fn between(a: &Self, b: &Self, part: f64) -> Self {
        Self {
            at: a.at + (b.at - a.at) * part,
            opacity: mix(a.opacity, b.opacity, part),
        }
    }
}

impl Point for Stop {
    fn at(&self) -> f64 {
        self.at
    }

    fn moved(self, at: f64) -> Self {
        Self { at, ..self }
    }

    fn between(a: &Self, b: &Self, part: f64) -> Self {
        Self {
            at: a.at + (b.at - a.at) * part,
            color: std::array::from_fn(|i| mix(a.color[i], b.color[i], part)),
        }
    }
}

/// Straight lines between the points, level beyond them.
fn read<P: Point>(points: &[P], at: f64) -> P {
    let next = points.partition_point(|p| p.at() <= at);
    match (next.checked_sub(1).map(|i| points[i]), points.get(next)) {
        (Some(a), Some(b)) => P::between(&a, b, (at - a.at()) / (b.at() - a.at())),
        (Some(p), None) => p.moved(at),
        (None, Some(p)) => p.moved(at),
        (None, None) => unreachable!("a curve always has points"),
    }
}

/// Adds the point that the lines already go through. `None` when there is no room.
fn add<P: Point>(points: &mut Vec<P>, at: f64) -> Option<usize> {
    let at = at.clamp(0.0, 1.0);
    let free = points.iter().all(|p| (p.at() - at).abs() >= GAP);
    if !free || points.len() >= MOST {
        return None;
    }
    let i = points.partition_point(|p| p.at() < at);
    points.insert(i, read(points, at));
    Some(i)
}

/// Keeps the order.
fn shift<P: Point>(points: &mut [P], i: usize, to: f64) {
    if !to.is_finite() || i >= points.len() {
        return;
    }
    let low = if i == 0 {
        0.0
    } else {
        points[i - 1].at() + GAP
    };
    let high = points.get(i + 1).map_or(1.0, |p| p.at() - GAP);
    if low <= high {
        points[i] = points[i].moved(to.clamp(low, high));
    }
}

fn is_ordered<P: Point>(points: &[P]) -> bool {
    (1..=MOST).contains(&points.len())
        && points.iter().all(|p| (0.0..=1.0).contains(&p.at()))
        && points.windows(2).all(|p| p[0].at() < p[1].at())
}

impl Curve {
    /// Those for MR follow the window of the slices.
    pub fn of(preset: Preset, window: Window) -> Result<Self, RenderError> {
        let look = preset.look(window)?;
        let points = look.transfer.points();
        let ends = [points[0], points[points.len() - 1]].map(|p| f64::from(p.value));
        let width = (ends[1] - ends[0]).max(1e-9);
        let at = |p: &TransferPoint| ((f64::from(p.value) - ends[0]) / width).clamp(0.0, 1.0);
        Ok(Self {
            center: (ends[0] + ends[1]) / 2.0,
            width,
            opacity: points
                .iter()
                .map(|p| Knot {
                    at: at(p),
                    opacity: p.opacity,
                })
                .collect(),
            colors: points
                .iter()
                .map(|p| Stop {
                    at: at(p),
                    color: p.color,
                })
                .collect(),
            shading: look.shading.is_some(),
            // With its colours Horos has this light.
            light: match preset {
                Preset::CtMuscles => Light::PRESETS[1].1,
                _ => Light::default(),
            },
            name: preset_name(preset).into(),
        })
    }

    /// Of points in the order of their places.
    pub(super) fn from_points(
        window: Window,
        (opacity, colors): (Vec<Knot>, Vec<Stop>),
        light: Option<Light>,
    ) -> Self {
        Self {
            center: window.center,
            width: window.width,
            opacity,
            colors,
            shading: light.is_some(),
            light: light.unwrap_or_default(),
            name: String::new(),
        }
    }

    /// For an eye inside: what is within is clear, and the wall is dense from the middle of
    /// `wall` on. The inside is darker than the wall, or brighter.
    pub fn of_wall(wall: Window, dark_inside: bool) -> Self {
        let knots = [(0.0, 0.0), (0.35, 0.04), (0.65, 0.5), (1.0, 0.98)];
        let colors = if dark_inside {
            // As the lining of an organ is seen.
            [[0.56, 0.2, 0.16], [0.86, 0.48, 0.38], [0.98, 0.8, 0.68]]
        } else {
            [[0.5, 0.1, 0.08], [0.82, 0.3, 0.2], [0.98, 0.66, 0.5]]
        };
        let stops = [0.0, 0.6, 1.0].into_iter().zip(colors);
        let mut made = Self {
            center: wall.center,
            width: wall.width,
            opacity: knots.map(|(at, opacity)| Knot { at, opacity }).to_vec(),
            colors: stops.map(|(at, color)| Stop { at, color }).collect(),
            shading: true,
            light: Light::default(),
            name: String::new(),
        };
        if !dark_inside {
            for knot in &mut made.opacity {
                knot.at = 1.0 - knot.at;
            }
            for stop in &mut made.colors {
                stop.at = 1.0 - stop.at;
            }
            made.opacity.reverse();
            made.colors.reverse();
        }
        made
    }

    /// Between the second and the third of four curves, as `number` mixes four numbers. Curves
    /// with another number of points cannot be mixed: then it is `now`, moved to its place.
    pub fn between(around: [&Self; 4], now: &Self, number: impl Fn([f64; 4]) -> f64) -> Self {
        let mut mixed = now.clone();
        mixed.center = number(around.map(|c| c.center));
        mixed.width = number(around.map(|c| c.width));
        let lights = around.map(|c| c.light.numbers());
        let [ambient, diffuse, specular, power] = std::array::from_fn(|i| {
            let [low, high] = [Light::RANGES[i].start(), Light::RANGES[i].end()];
            (number(lights.map(|l| l[i].into())) as f32).clamp(*low, *high)
        });
        mixed.light = Light {
            ambient,
            diffuse,
            specular,
            power,
        };
        let same =
            |c: &&Self| c.opacity.len() == now.opacity.len() && c.colors.len() == now.colors.len();
        if !around.iter().all(same) {
            return mixed;
        }
        for (i, knot) in mixed.opacity.iter_mut().enumerate() {
            knot.at = number(around.map(|c| c.opacity[i].at));
            knot.opacity = number(around.map(|c| c.opacity[i].opacity.into())) as f32;
        }
        for (i, stop) in mixed.colors.iter_mut().enumerate() {
            stop.at = number(around.map(|c| c.colors[i].at));
            for (k, part) in stop.color.iter_mut().enumerate() {
                *part = number(around.map(|c| c.colors[i].color[k].into())) as f32;
            }
        }
        // Two points can meet on their ways. Then the picture stays as it is known to work.
        if mixed.is_usable() {
            mixed
        } else {
            now.clone()
        }
    }

    pub fn window(&self) -> Window {
        Window {
            center: self.center,
            width: self.width,
        }
    }

    /// Moves and stretches everything.
    pub fn set_window(&mut self, w: Window) {
        if w.center.is_finite() && w.width.is_finite() && w.width > 0.0 {
            (self.center, self.width) = (w.center, w.width);
        }
    }

    /// As with the window of images: right widens, up raises the level.
    pub fn drag(&mut self, dx: f64, dy: f64) {
        let speed = self.width / 256.0;
        self.set_window(Window {
            center: self.center - dy * speed,
            width: (self.width + dx * speed).max(1e-6),
        });
    }

    pub fn value(&self, at: f64) -> f64 {
        self.center + (at - 0.5) * self.width
    }

    pub fn place(&self, value: f64) -> f64 {
        (value - self.center) / self.width + 0.5
    }

    pub fn opacity(&self) -> &[Knot] {
        &self.opacity
    }

    pub fn colors(&self) -> &[Stop] {
        &self.colors
    }

    pub fn opacity_at(&self, at: f64) -> f32 {
        read(&self.opacity, at).opacity
    }

    pub fn color_at(&self, at: f64) -> [f32; 3] {
        read(&self.colors, at).color
    }

    pub fn add_opacity(&mut self, at: f64) -> Option<usize> {
        self.name.clear();
        add(&mut self.opacity, at)
    }

    pub fn add_color(&mut self, at: f64) -> Option<usize> {
        self.name.clear();
        add(&mut self.colors, at)
    }

    pub fn move_opacity(&mut self, i: usize, at: f64, opacity: f32) {
        self.name.clear();
        shift(&mut self.opacity, i, at);
        if let Some(knot) = self.opacity.get_mut(i)
            && opacity.is_finite()
        {
            knot.opacity = opacity.clamp(0.0, 1.0);
        }
    }

    pub fn move_color(&mut self, i: usize, at: f64) {
        self.name.clear();
        shift(&mut self.colors, i, at);
    }

    pub fn set_color(&mut self, i: usize, color: [f32; 3]) {
        self.name.clear();
        if let Some(stop) = self.colors.get_mut(i) {
            stop.color = color.map(|c| {
                if c.is_finite() {
                    c.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            });
        }
    }

    /// Two stay, for a line between them.
    pub fn remove_opacity(&mut self, i: usize) {
        if self.opacity.len() > 2 && i < self.opacity.len() {
            self.opacity.remove(i);
            self.name.clear();
        }
    }

    pub fn remove_color(&mut self, i: usize) {
        if self.colors.len() > 1 && i < self.colors.len() {
            self.colors.remove(i);
            self.name.clear();
        }
    }

    /// The colours of a table for images, over the whole range. The opacity stays.
    pub fn use_table(&mut self, clut: usize) {
        const STOPS: usize = 13;
        self.name.clear();
        self.colors = (0..STOPS)
            .map(|i| {
                let color = CLUTS[clut].colour(i * 255 / (STOPS - 1));
                Stop {
                    at: i as f64 / (STOPS - 1) as f64,
                    color: color.map(|c| f32::from(c) / 255.0),
                }
            })
            .collect();
    }

    /// For the ray caster, which has one list for both.
    pub fn look(&self) -> Result<VolumeLook, RenderError> {
        let mut all: Vec<f64> = self
            .opacity
            .iter()
            .map(|p| p.at)
            .chain(self.colors.iter().map(|p| p.at))
            .collect();
        all.sort_by(f64::total_cmp);
        all.dedup();
        let points = all.into_iter().map(|at| TransferPoint {
            value: self.value(at) as f32,
            color: self.color_at(at),
            opacity: self.opacity_at(at),
        });
        Ok(VolumeLook {
            transfer: TransferFunction::new(points.collect())?,
            shading: self.shading.then(|| self.light.shading()),
            background: [0.0; 3],
        })
    }

    /// For saved ones, which can be anything.
    pub fn is_usable(&self) -> bool {
        is_ordered(&self.opacity)
            && is_ordered(&self.colors)
            && self.center.is_finite()
            && self.width.is_finite()
            && self.width > 0.0
            && self.light.is_usable()
            && self.look().is_ok()
    }
}

/// Curves that the user has named. They are for all patients.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnPreset {
    pub name: String,
    hounsfield: bool,
    /// Its range is in HU, or as with the ready-made ones for MR and PET relative to the window
    /// of the images: 0 is the level and 1 the width.
    curve: Curve,
}

impl OwnPreset {
    /// Of its name, in characters.
    pub const LONGEST: usize = 40;

    pub fn new(name: &str, curve: &Curve, hounsfield: bool, images: Window) -> Option<Self> {
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let name: String = name.trim().chars().take(Self::LONGEST).collect();
        let mut curve = curve.clone();
        if !hounsfield {
            curve.center = (curve.center - images.center) / images.width;
            curve.width /= images.width;
        }
        (!name.is_empty() && curve.is_usable()).then_some(Self {
            name,
            hounsfield,
            curve,
        })
    }

    pub fn is_for(&self, hounsfield: bool) -> bool {
        self.hounsfield == hounsfield
    }

    pub fn replaces(&self, other: &Self) -> bool {
        self.name == other.name && self.hounsfield == other.hounsfield
    }

    /// `None` when it was damaged in the file.
    pub fn curve(&self, images: Window) -> Option<Curve> {
        let mut curve = self.curve.clone();
        curve.name.clone_from(&self.name);
        if !self.hounsfield {
            curve.center = images.center + curve.center * images.width;
            curve.width *= images.width;
        }
        curve.is_usable().then_some(curve)
    }
}

/// The ready-made looks that fit to a volume. The first one is for the start. Values of CT
/// mean the same everywhere; all others are used over the window of the images.
pub fn presets(hounsfield: bool) -> &'static [Preset] {
    if hounsfield {
        &[
            Preset::CtMuscles,
            Preset::CtBone,
            Preset::CtVessels,
            Preset::CtSkin,
            Preset::CtLungs,
        ]
    } else {
        &[Preset::MrSurface, Preset::MrVessels]
    }
}

/// Without the modality, because those of MR are also offered for PET and others.
pub fn preset_name(preset: Preset) -> &'static str {
    match preset {
        Preset::CtMuscles => "Muscles, vessels, bone",
        Preset::CtBone => "Bone",
        Preset::CtVessels => "Vessels and bone",
        Preset::CtSkin => "Skin",
        Preset::CtLungs => "Lungs",
        Preset::MrSurface => "Surface",
        Preset::MrVessels => "Bright vessels",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_presets_follow_the_window_except_in_hu() {
        let window = |center, width| Window { center, width };
        for hounsfield in [true, false] {
            let first = Curve::of(presets(hounsfield)[0], window(100.0, 400.0)).unwrap();
            let new = |name| OwnPreset::new(name, &first, hounsfield, window(100.0, 400.0));
            let own = new("  Mine\n").unwrap();
            assert_eq!((&*own.name, new(" \t")), ("Mine", None));
            let same = own.curve(window(100.0, 400.0)).unwrap().window();
            assert!((same.center - first.window().center).abs() < 1e-9);
            assert!((same.width - first.window().width).abs() < 1e-9);
            let other = own.curve(window(1000.0, 800.0)).unwrap().window();
            let stretch = if hounsfield { 1.0 } else { 2.0 };
            assert!((other.width - stretch * first.window().width).abs() < 1e-9);
            // Not in a file that was changed by hand, either.
            let mut broken = own.clone();
            broken.curve.opacity.clear();
            assert_eq!(broken.curve(window(0.0, 1.0)), None);
        }
    }

    const WINDOW: Window = Window {
        center: 300.0,
        width: 500.0,
    };

    /// Taking a preset apart and putting it together again changes nothing.
    #[test]
    fn presets_stay_what_they_are() {
        for preset in Preset::ALL {
            let look = preset.look(WINDOW).unwrap();
            let curve = Curve::of(preset, WINDOW).unwrap();
            assert!(curve.is_usable(), "{preset:?}");
            let again = curve.look().unwrap();
            assert_eq!(again.shading.is_some(), look.shading.is_some());
            for i in 0..400 {
                let value = -1100.0 + 7.0 * f64::from(i);
                let (a, b) = (look.transfer.at(value), again.transfer.at(value));
                for (a, b) in a.iter().zip(b) {
                    assert!((a - b).abs() < 1e-3, "{preset:?} at {value}");
                }
            }
        }
    }

    #[test]
    fn a_new_point_changes_nothing_until_it_is_moved() {
        let mut curve = Curve::of(Preset::CtBone, WINDOW).unwrap();
        let before = curve.look().unwrap().transfer;
        let i = curve.add_opacity(0.6).unwrap();
        let k = curve.add_color(0.7).unwrap();
        let after = curve.look().unwrap().transfer;
        for v in (100..1500).step_by(10).map(f64::from) {
            for (a, b) in before.at(v).iter().zip(after.at(v)) {
                assert!((a - b).abs() < 1e-5);
            }
        }
        assert_eq!(curve.add_opacity(0.6), None, "there is one already");
        curve.move_opacity(i, 0.6, 0.1);
        curve.set_color(k, [0.0, 1.0, 0.0]);
        let at = curve.value(0.6);
        assert!((curve.look().unwrap().transfer.at(at)[3] - 0.1).abs() < 1e-6);
        let [r, g, b, _] = curve.look().unwrap().transfer.at(curve.value(0.7));
        assert_eq!([r, g, b].map(|c| (c * 1000.0).round()), [0.0, 1000.0, 0.0]);
        // Never past its neighbours.
        let (left, right) = (curve.opacity()[i - 1].at, curve.opacity()[i + 1].at);
        curve.move_opacity(i, -3.0, 2.0);
        assert!(curve.opacity()[i].at > left && curve.opacity()[i].opacity == 1.0);
        curve.move_opacity(i, 3.0, -2.0);
        assert!(curve.opacity()[i].at < right && curve.opacity()[i].opacity == 0.0);
        for _ in 0..50 {
            curve.remove_opacity(0);
            curve.remove_color(0);
        }
        assert_eq!((curve.opacity().len(), curve.colors().len()), (2, 1));
        assert!(curve.is_usable());
        for n in 0..100 {
            curve.add_opacity(f64::from(n) / 100.0);
        }
        assert_eq!(curve.opacity().len(), MOST);
    }

    #[test]
    fn a_drag_moves_all_points_as_a_window() {
        let mut curve = Curve::of(Preset::CtBone, WINDOW).unwrap();
        // From 140 to 1400.
        assert_eq!((curve.value(0.0), curve.value(1.0)), (140.0, 1400.0));
        curve.drag(256.0, 0.0);
        assert!((curve.window().width - 2.0 * 1260.0).abs() < 1e-6);
        curve.drag(0.0, -128.0);
        assert!((curve.window().center - 770.0 - 1260.0).abs() < 1e-6);
        assert!((curve.place(curve.value(0.3)) - 0.3).abs() < 1e-12);
        for _ in 0..2000 {
            curve.drag(-500.0, 0.0);
        }
        assert!(curve.is_usable());
    }

    #[test]
    fn colour_tables_replace_colours_only() {
        let mut curve = Curve::of(Preset::MrSurface, WINDOW).unwrap();
        let opacity = curve.opacity().to_vec();
        for (clut, _) in CLUTS.offered() {
            curve.use_table(clut);
            assert_eq!(curve.opacity(), opacity);
            assert!(curve.is_usable(), "{clut}");
        }
        curve.use_table(0);
        for c in curve.color_at(0.5) {
            assert!((c - 0.5).abs() < 0.01);
        }
    }
}
