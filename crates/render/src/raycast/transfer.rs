//! How values become colour and opacity.

use crate::RenderError;
use viewer_types::Window;

/// Entries of the table on the GPU; also in raycast.wgsl. The smallest uniform buffer that an
/// adapter may allow has room for 1024.
pub(crate) const TABLE: usize = 1024;

/// Colour and opacity at one voxel value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransferPoint {
    pub value: f32,
    /// 0..=1, as shown on the screen.
    pub color: [f32; 3],
    /// 0..=1, of 1 mm of this material: 2 mm of opacity 0.5 have 0.75.
    pub opacity: f32,
}

/// Straight lines between points, and the first and last of them beyond the ends.
///
/// The GPU has a table of 1024 entries from the first to the last point, so details finer than
/// a thousandth of that range are rounded. A sharp dip or peak between two entries does not get
/// to its full depth: with a constant value exactly there, a colour was off by 6 of 255.
#[derive(Clone, Debug, PartialEq)]
pub struct TransferFunction(Vec<TransferPoint>);

impl TransferFunction {
    /// In the order of their values. Two points of the same value make a sudden change.
    pub fn new(points: Vec<TransferPoint>) -> Result<Self, RenderError> {
        let good = |p: &TransferPoint| {
            let fraction = |v: &f32| (0.0..=1.0).contains(v);
            p.value.is_finite() && p.color.iter().all(fraction) && fraction(&p.opacity)
        };
        if points.is_empty() || !points.iter().all(good) || !points.is_sorted_by_key(|p| p.value) {
            return Err(RenderError::InvalidRaycast(
                "a transfer function needs points in order, with fractions from 0 to 1",
            ));
        }
        Ok(Self(points))
    }

    /// White, and so thin that no ray ends in it.
    pub(crate) fn faint() -> Self {
        Self(vec![TransferPoint {
            value: 0.0,
            color: [1.0; 3],
            opacity: 1e-6,
        }])
    }

    pub fn points(&self) -> &[TransferPoint] {
        &self.0
    }

    /// Moved and stretched so that it reaches over the window, for dragging it with the mouse.
    pub fn over(&self, window: Window) -> Result<Self, RenderError> {
        let (first, last) = self.ends();
        let low = window.center - window.width / 2.0;
        let place = |v: f32| match last - first {
            0.0 => window.center,
            range => low + window.width * (f64::from(v) - first) / range,
        };
        if !(window.width >= 0.0 && window.center.is_finite() && window.width.is_finite()) {
            return Err(RenderError::InvalidWindow);
        }
        Self::new(
            self.0
                .iter()
                .map(|p| TransferPoint {
                    value: place(p.value) as f32,
                    ..*p
                })
                .collect(),
        )
    }

    fn ends(&self) -> (f64, f64) {
        let last = self.0.len() - 1;
        (f64::from(self.0[0].value), f64::from(self.0[last].value))
    }

    /// Red, green, blue and the opacity of 1 mm.
    pub fn at(&self, value: f64) -> [f64; 4] {
        let entry = |p: &TransferPoint| {
            let [r, g, b] = p.color;
            [r, g, b, p.opacity].map(f64::from)
        };
        let after = self.0.partition_point(|p| f64::from(p.value) <= value);
        if after == 0 {
            return entry(&self.0[0]);
        }
        let a = &self.0[after - 1];
        let Some(b) = self.0.get(after) else {
            return entry(a);
        };
        let from = f64::from(a.value);
        let f = (value - from) / (f64::from(b.value) - from);
        let (a, b) = (entry(a), entry(b));
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f)
    }

    /// The table, the value of its first entry, and entries per value.
    pub(crate) fn table(&self) -> (Vec<[f32; 4]>, f32, f32) {
        let (first, last) = self.ends();
        // A single value: a sudden change within a very short range.
        let range = (last - first).max((first.abs() * 1e-6).max(1e-6));
        let mut entries: Vec<_> = (0..TABLE)
            .map(|i| first + range * i as f64 / (TABLE - 1) as f64)
            .map(|v| self.at(v).map(|n| n as f32))
            .collect();
        // Not behind a sudden change at the first point.
        let [r, g, b] = self.0[0].color;
        entries[0] = [r, g, b, self.0[0].opacity];
        (entries, first as f32, ((TABLE - 1) as f64 / range) as f32)
    }
}

/// Light from the viewer on surfaces, which are where values change. Even material keeps its
/// colour. The first two are 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shading {
    /// Colour that is seen in any position.
    pub ambient: f32,
    /// More colour, the more a surface faces the viewer.
    pub diffuse: f32,
    /// White gloss on surfaces that face the viewer, up to 2: above 1 more of it is white.
    pub specular: f32,
    /// From 1; larger makes the gloss smaller.
    pub power: f32,
}

impl Shading {
    /// All four numbers for the shader, when they are in their ranges.
    pub(super) fn checked(&self) -> Result<[f32; 4], RenderError> {
        let fraction = |v: f32| (0.0..=1.0).contains(&v);
        if !fraction(self.ambient) || !fraction(self.diffuse) {
            return Err(RenderError::InvalidRaycast("light must be from 0 to 1"));
        }
        if !(0.0..=2.0).contains(&self.specular) {
            return Err(RenderError::InvalidRaycast("gloss must be from 0 to 2"));
        }
        if !(1.0..=1000.0).contains(&self.power) {
            return Err(RenderError::InvalidRaycast(
                "the power of the gloss must be from 1 to 1000",
            ));
        }
        Ok([self.ambient, self.diffuse, self.specular, self.power])
    }
}

impl Default for Shading {
    fn default() -> Self {
        Self {
            ambient: 0.25,
            diffuse: 0.75,
            specular: 0.2,
            power: 16.0,
        }
    }
}

/// Everything about volume rendering that is not geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct VolumeLook {
    pub transfer: TransferFunction,
    pub shading: Option<Shading>,
    pub background: [f32; 3],
}

/// Ready-made looks. They are starting points for the reader, not measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Muscles dark and nearly clear, vessels with contrast medium red to yellow, and bone
    /// white. The colours and the opacity with which volume rendering begins in Horos.
    CtMuscles,
    CtBone,
    /// Vessels with contrast medium, and bone.
    CtVessels,
    CtSkin,
    CtLungs,
    MrSurface,
    /// Bright vessels, such as time-of-flight angiography.
    MrVessels,
}

impl Preset {
    pub const ALL: [Self; 7] = [
        Self::CtBone,
        Self::CtVessels,
        Self::CtSkin,
        Self::CtLungs,
        Self::MrSurface,
        Self::MrVessels,
        Self::CtMuscles,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::CtMuscles => "CT muscles, vessels and bone",
            Self::CtBone => "CT bone",
            Self::CtVessels => "CT vessels",
            Self::CtSkin => "CT skin",
            Self::CtLungs => "CT lungs",
            Self::MrSurface => "MR surface",
            Self::MrVessels => "MR vessels",
        }
    }

    /// CT presets are in Hounsfield units and ignore the window. MR has no fixed scale, so
    /// those presets follow the window with which the slices look right.
    pub fn look(self, window: Window) -> Result<VolumeLook, RenderError> {
        // Value, colour, opacity of 1 mm.
        type Row = (f32, [f32; 3], f32);
        let rows: &[Row] = match self {
            Self::CtMuscles => &[
                // Fat is clear, and muscles and organs are a dark red veil.
                (20.0, [0.8, 0.12, 0.12], 0.0),
                (60.0, [0.8, 0.12, 0.12], 0.003),
                (110.0, [0.8, 0.12, 0.12], 0.006),
                (162.5, [0.336, 0.028, 0.036], 0.052),
                (225.0, [0.671, 0.055, 0.071], 0.111),
                (286.3, [1.0, 0.082, 0.106], 0.177),
                (350.0, [1.0, 0.462, 0.062], 0.26),
                (388.2, [1.0, 0.69, 0.035], 0.32),
                (450.0, [1.0, 0.839, 0.104], 0.432),
                (494.1, [1.0, 0.945, 0.153], 0.537),
                (540.0, [1.0, 0.967, 0.513], 0.682),
                (575.0, [1.0, 0.984, 0.788], 0.839),
                (600.0, [1.0, 0.996, 0.984], 1.0),
            ],
            Self::CtBone => &[
                (140.0, [0.62, 0.32, 0.22], 0.0),
                (260.0, [0.84, 0.62, 0.44], 0.12),
                (520.0, [0.95, 0.88, 0.74], 0.6),
                (1400.0, [1.0, 0.99, 0.95], 0.95),
            ],
            Self::CtVessels => &[
                (110.0, [0.45, 0.04, 0.04], 0.0),
                (190.0, [0.74, 0.12, 0.09], 0.22),
                (330.0, [0.93, 0.42, 0.28], 0.55),
                (650.0, [0.98, 0.9, 0.76], 0.8),
                (1400.0, [1.0, 1.0, 0.96], 0.95),
            ],
            Self::CtSkin => &[
                (-480.0, [0.72, 0.48, 0.38], 0.0),
                (-280.0, [0.84, 0.6, 0.48], 0.3),
                (20.0, [0.91, 0.7, 0.57], 0.6),
                (300.0, [0.98, 0.93, 0.85], 0.9),
            ],
            Self::CtLungs => &[
                (-960.0, [0.2, 0.3, 0.45], 0.0),
                (-870.0, [0.36, 0.52, 0.7], 0.012),
                (-650.0, [0.7, 0.8, 0.88], 0.05),
                (-450.0, [0.92, 0.7, 0.62], 0.12),
                (-250.0, [0.9, 0.6, 0.5], 0.0),
            ],
            // Fractions of the window.
            Self::MrSurface => &[
                (0.0, [0.3, 0.26, 0.24], 0.0),
                (0.18, [0.45, 0.38, 0.35], 0.0),
                (0.36, [0.72, 0.62, 0.56], 0.25),
                (1.0, [1.0, 0.97, 0.93], 0.85),
            ],
            Self::MrVessels => &[
                (0.0, [0.4, 0.05, 0.05], 0.0),
                (0.55, [0.6, 0.1, 0.08], 0.0),
                (0.75, [0.88, 0.36, 0.24], 0.35),
                (1.0, [1.0, 0.9, 0.78], 0.9),
            ],
        };
        let points = rows.iter().map(|&(value, color, opacity)| TransferPoint {
            value,
            color,
            opacity,
        });
        let transfer = TransferFunction::new(points.collect())?;
        Ok(VolumeLook {
            transfer: match self {
                Self::MrSurface | Self::MrVessels => transfer.over(window)?,
                _ => transfer,
            },
            shading: match self {
                // Thin layers, where shading is mostly noise.
                Self::CtLungs => None,
                _ => Some(Shading::default()),
            },
            background: [0.0; 3],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// By eye: muscle can hardly be seen, a vessel with contrast medium is red to orange, and
    /// bone is white. None of them can be taken for another.
    #[test]
    fn muscles_vessels_and_bone_are_told_apart() {
        let window = Window {
            center: 40.0,
            width: 400.0,
        };
        let look = Preset::CtMuscles.look(window).unwrap();
        // Hundreds of HU: tissue, contrast medium in the abdomen, compact bone.
        for hu in [-1000.0, -100.0, 0.0, 60.0, 90.0] {
            assert!(look.transfer.at(hu)[3] < 0.01, "{hu}");
        }
        // Fat hides nothing. A hundred millimetres of muscle are a veil.
        assert_eq!(look.transfer.at(-60.0)[3], 0.0);
        let clear = (1.0 - look.transfer.at(60.0)[3]).powi(100);
        assert!((0.6..0.85).contains(&clear), "{clear}");
        for hu in [250.0, 300.0, 350.0] {
            let [r, g, b, _] = look.transfer.at(hu);
            assert!(r > 1.5 * g && r > 3.0 * b, "{hu}: {r} {g} {b}");
        }
        for hu in [600.0, 1000.0, 3000.0] {
            let [r, g, b, opacity] = look.transfer.at(hu);
            assert!(r.min(g).min(b) > 0.95 && opacity > 0.95, "{hu}");
        }
    }

    fn point(value: f32, opacity: f32) -> TransferPoint {
        TransferPoint {
            value,
            color: [opacity; 3],
            opacity,
        }
    }

    #[test]
    fn lines_steps_and_ends() {
        let f = TransferFunction::new(vec![
            point(0.0, 0.0),
            point(10.0, 0.5),
            point(10.0, 1.0),
            point(20.0, 0.8),
        ])
        .unwrap();
        for (value, opacity) in [
            (-5.0, 0.0),
            (5.0, 0.25),
            (10.0, 1.0),
            (15.0, 0.9),
            (99.0, 0.8),
        ] {
            assert!((f.at(value)[3] - opacity).abs() < 1e-6, "{value}");
        }
        let moved = f
            .over(Window {
                center: 100.0,
                width: 40.0,
            })
            .unwrap();
        let values: Vec<f32> = moved.points().iter().map(|p| p.value).collect();
        assert_eq!(values, [80.0, 100.0, 100.0, 120.0]);
    }

    #[test]
    fn unusable_points_are_refused() {
        for bad in [
            vec![],
            vec![point(1.0, 0.0), point(0.0, 0.0)],
            vec![point(0.0, 1.1)],
            vec![point(f32::NAN, 0.5)],
            vec![point(0.0, f32::NAN)],
        ] {
            assert!(TransferFunction::new(bad).is_err());
        }
    }

    /// The table, read as the shader does, against the lines themselves.
    #[test]
    fn table_follows_the_points() {
        let window = Window {
            center: 300.0,
            width: 500.0,
        };
        for preset in Preset::ALL {
            let f = preset.look(window).unwrap().transfer;
            let (table, first, scale) = f.table();
            for i in 0..5000 {
                let value = -1200.0 + f64::from(i);
                let at = ((value - f64::from(first)) * f64::from(scale)).clamp(0.0, 1023.0);
                let (lo, part) = (at.floor() as usize, at.fract());
                let read = |c: usize| {
                    let [a, b] = [lo, (lo + 1).min(1023)].map(|k| f64::from(table[k][c]));
                    a + (b - a) * part
                };
                let exact = f.at(value);
                for (c, e) in exact.iter().enumerate() {
                    assert!((read(c) - e).abs() < 1e-3, "{preset:?} {value} {c}");
                }
            }
        }
    }

    #[test]
    fn light_has_ranges() {
        let of = |[ambient, diffuse, specular, power]: [f32; 4]| {
            let light = Shading {
                ambient,
                diffuse,
                specular,
                power,
            };
            light.checked()
        };
        let glossy = [0.15, 0.28, 1.42, 50.0];
        assert_eq!(of(glossy).unwrap(), glossy);
        for (i, wrong) in [(0, 1.1), (1, -0.1), (2, 2.1), (3, 0.5), (2, f32::NAN)] {
            let mut light = glossy;
            light[i] = wrong;
            assert!(of(light).is_err(), "{light:?}");
        }
    }
}
