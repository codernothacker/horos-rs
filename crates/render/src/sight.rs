//! How far along a ray lies what a reader sees at a pixel, and how certain that is. In f64 on the
//! processor and from all voxels, also when the picture has only some of them.

use crate::raycast::scene::{inverse, minus};
use crate::raycast::{MOST_BODIES, MOST_SURFACES};
use crate::{CropBox, Ray, RayMode, RenderError, SlabMode, Solids, VISIBLE_OPACITY, reference};
use viewer_types::{Vec3, Volume, Window, cross, dot};

/// The reader sees something from here on ...
const FAINT: f64 = 0.1;
/// ... and nothing that lies behind this.
const NEARLY_ALL: f64 = 0.9;
/// Values that differ by less than this part of the window look the same.
const ALIKE: f64 = 0.05;
/// Samples for the shortest side of a voxel.
const FINE: f64 = 4.0;
const MOST: usize = 1 << 16;

/// Places on a ray, in mm from its origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sight {
    /// As [`crate::Raycaster::pick`] finds it.
    pub at: f64,
    /// What is seen lies between these. In a volume rendering that is from where the first tenth
    /// of the light is taken to where nine tenths are, or to the last thing that takes any. In
    /// a projection it is all that looks the same as the largest or smallest value.
    pub from: f64,
    pub to: f64,
}

impl Sight {
    /// Of a thing that is as good as opaque: no thicker than two voxels of `side` mm. This is
    /// for a volume rendering only, as a projection never shows how deep something is.
    pub fn is_short(&self, side: f64) -> bool {
        self.to - self.from <= 2.0 * side
    }
}

/// The part of a ray inside a box with these half axes.
fn within(ray: &Ray, center: Vec3, half: [Vec3; 3], mut part: [f64; 2]) -> Option<[f64; 2]> {
    let away = minus(ray.origin, center);
    for i in 0..3 {
        let side = cross(half[(i + 1) % 3], half[(i + 2) % 3]);
        let reach = dot(side, half[i]).abs();
        let (height, speed) = (dot(side, away), dot(side, ray.direction));
        if speed.abs() < 1e-12 * reach {
            if height.abs() > reach {
                return None;
            }
            continue;
        }
        let (a, b) = ((-reach - height) / speed, (reach - height) / speed);
        part = [part[0].max(a.min(b)), part[1].min(a.max(b))];
    }
    (part[1] > part[0]).then_some(part)
}

/// The picture that somebody looks at.
#[derive(Clone, Copy)]
pub struct Seeing<'a> {
    /// False for parallel rays, which show what lies before their origin too.
    pub begins: bool,
    pub crop: Option<&'a CropBox>,
    pub mode: &'a RayMode,
    /// How the values of a projection are seen.
    pub window: Window,
    /// Bodies and surfaces, with how deep a place is inside of each body: above 0.
    pub solids: Option<(&'a Solids<'a>, Depth<'a>)>,
}

pub type Depth<'a> = &'a dyn Fn(Vec3) -> [f64; MOST_BODIES];

/// The opacity of the surfaces that a ray goes through from one sample to the next, as in
/// raycast_solid.wgsl.
struct Through<'a> {
    solids: &'a Solids<'a>,
    depth: Depth<'a>,
    body: [f64; MOST_BODIES],
    surface: [f64; MOST_SURFACES],
}

impl Through<'_> {
    /// How much light is left, from the place and the value there, which is `None` where the
    /// volume is hidden.
    fn left(&mut self, at: Vec3, value: Option<f64>) -> f64 {
        let body = (self.depth)(at);
        let surface = self.solids.surfaces.map(|s| match (s, value) {
            (Some(s), Some(value)) => value - f64::from(s.value),
            _ => -1.0,
        });
        let mut left = 1.0;
        for (i, paint) in self.solids.paints.iter().enumerate() {
            if (body[i] < 0.0) != (self.body[i] < 0.0) {
                left *= 1.0 - f64::from(paint.opacity);
            }
        }
        for (i, s) in self.solids.surfaces.iter().enumerate() {
            if let Some(s) = s.filter(|_| (surface[i] < 0.0) != (self.surface[i] < 0.0)) {
                left *= 1.0 - f64::from(s.paint.opacity);
            }
        }
        (self.body, self.surface) = (body, surface);
        left
    }
}

/// Looks along the ray of a pixel. `shown` says whether a voxel is not hidden. `None` where
/// nothing is.
pub fn look_along(
    volume: &Volume,
    ray: &Ray,
    shown: impl Fn([u32; 3]) -> bool,
    seeing: &Seeing,
) -> Result<Option<Sight>, RenderError> {
    let Seeing {
        begins,
        crop,
        mode,
        window,
        solids,
    } = *seeing;
    let g = &volume.first_slice;
    let axes = [
        g.row_dir.map(|v| v * g.col_spacing),
        g.col_dir.map(|v| v * g.row_spacing),
        volume.slice_step,
    ];
    let to_voxel = inverse(axes)?;
    let half = |a: Vec3, n: u32| a.map(|v| v * f64::from(n) / 2.0);
    let whole = std::array::from_fn(|i| half(axes[i], volume.dims[i]));
    let middle = std::array::from_fn(|k| {
        let along = |i: usize| axes[i][k] * (f64::from(volume.dims[i]) - 1.0) / 2.0;
        g.origin[k] + along(0) + along(1) + along(2)
    });
    let start = if begins { 0.0 } else { f64::NEG_INFINITY };
    let part = within(ray, middle, whole, [start, f64::INFINITY]);
    let part = match crop {
        Some(c) => part.and_then(|p| within(ray, c.center, c.half_axes, p)),
        None => part,
    };
    let Some([enter, leave]) = part else {
        return Ok(None);
    };
    let sides = axes.map(|a| dot(a, a).sqrt());
    let shortest = sides.into_iter().fold(f64::INFINITY, f64::min);
    let count = ((leave - enter) / shortest * FINE).ceil() as usize;
    let count = count.clamp(1, MOST);
    let gap = (leave - enter) / count as f64;
    let last = volume.dims.map(|n| f64::from(n) - 1.0);
    let samples = (0..count).map(|j| {
        let t = enter + (j as f64 + 0.5) * gap;
        let at: Vec3 = std::array::from_fn(|k| ray.origin[k] + t * ray.direction[k]);
        let from_first = minus(at, g.origin);
        let v = to_voxel.map(|row| dot(row, from_first));
        let near = |i: usize| (v[i] + 0.5).floor().clamp(0.0, last[i]) as u32;
        let value = shown([near(0), near(1), near(2)]).then(|| reference::trilinear(volume, v));
        (t, at, value)
    });
    Ok(match mode {
        RayMode::Volume(look) => {
            let (mut clear, mut from, mut at, mut to) = (1.0, None, None, None);
            let mut through = solids.map(|(solids, depth)| Through {
                solids,
                depth,
                body: [-1.0; MOST_BODIES],
                surface: [-1.0; MOST_SURFACES],
            });
            let alone = solids.is_some_and(|s| s.0.alone);
            for (t, at_mm, value) in samples {
                let surfaces = through.as_mut().map_or(1.0, |s| s.left(at_mm, value));
                let value = value.filter(|_| !alone);
                let opacity = value.map_or(0.0, |v| look.transfer.at(v)[3]);
                if opacity <= 0.0 && surfaces >= 1.0 {
                    continue;
                }
                clear *= surfaces * (1.0 - opacity).powf(gap);
                let taken = 1.0 - clear;
                to = Some(t);
                if taken >= FAINT {
                    from = from.or(Some(t));
                }
                if taken >= f64::from(VISIBLE_OPACITY) {
                    at = at.or(Some(t));
                }
                if taken >= NEARLY_ALL {
                    break;
                }
            }
            at.map(|at| Sight {
                at,
                from: from.unwrap_or(at),
                to: to.unwrap_or(at),
            })
        }
        RayMode::Projection {
            mode: SlabMode::Mean,
            ..
        } => {
            return Err(RenderError::Unsupported {
                what: "a position in a mean, which belongs to no single point",
            });
        }
        RayMode::Projection { mode, .. } => {
            let samples: Vec<_> = samples.filter_map(|s| Some((s.0, s.2?))).collect();
            let better = |a: f64, b: f64| match mode {
                SlabMode::Min => a < b,
                _ => a > b,
            };
            let best = samples.iter().copied();
            let best = best.reduce(|a, b| if better(b.1, a.1) { b } else { a });
            best.map(|(at, value)| {
                let low = window.center - window.width / 2.0;
                let grey = |v: f64| ((v - low) / window.width.max(1e-9)).clamp(0.0, 1.0);
                let alike = samples
                    .iter()
                    .filter(|s| (grey(s.1) - grey(value)).abs() <= ALIKE);
                let places = alike.map(|s| s.0);
                let [from, to] = places.fold([at; 2], |r, t| [r[0].min(t), r[1].max(t)]);
                Sight { at, from, to }
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Isosurface, Paint, Shading, TransferFunction, TransferPoint, VolumeLook};
    use viewer_types::PlaneGeometry;

    /// 40 x 3 x 3 voxels of 1 mm, with values along x.
    fn row(values: impl Fn(usize) -> f32) -> Volume {
        let first_slice = PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        };
        Volume {
            dims: [40, 3, 3],
            voxels: (0..360).map(|i| values(i % 40)).collect(),
            first_slice,
            slice_step: [0.0, 0.0, 1.0],
        }
    }

    const RAY: Ray = Ray {
        origin: [-10.0, 1.0, 1.0],
        direction: [1.0, 0.0, 0.0],
    };
    const WINDOW: Window = Window {
        center: 50.0,
        width: 100.0,
    };

    /// 1 mm of the value 100 has this opacity, and 0 is air.
    fn rendering(opacity: f32) -> RayMode {
        let point = |value, opacity| TransferPoint {
            value,
            color: [1.0; 3],
            opacity,
        };
        let points = vec![point(99.0, 0.0), point(99.0, opacity)];
        RayMode::Volume(VolumeLook {
            transfer: TransferFunction::new(points).unwrap(),
            shading: None,
            background: [0.0; 3],
        })
    }

    fn seeing<'a>(begins: bool, crop: Option<&'a CropBox>, mode: &'a RayMode) -> Seeing<'a> {
        Seeing {
            begins,
            crop,
            mode,
            window: WINDOW,
            solids: None,
        }
    }

    fn see(volume: &Volume, mode: &RayMode, crop: Option<&CropBox>) -> Option<Sight> {
        look_along(volume, &RAY, |_| true, &seeing(true, crop, mode)).unwrap()
    }

    /// By hand: after d mm of the opacity p the light that is left is (1 - p) ^ d. With p = 0.2
    /// a tenth is taken after ln 0.9 / ln 0.8 = 0.47 mm, half after 3.11 and nine tenths after
    /// 10.32. The thing begins at the voxel with x = 10, which is 20 mm from the origin.
    #[test]
    fn a_transparent_thing_is_uncertain_as_far_as_light_goes() {
        let volume = row(|x| if (10..35).contains(&x) { 100.0 } else { 0.0 });
        let thin = see(&volume, &rendering(0.2), None).unwrap();
        for (found, wanted) in [(thin.from, 20.47), (thin.at, 23.11), (thin.to, 30.32)] {
            assert!((found - wanted).abs() < 0.3, "{thin:?}, {wanted}");
        }
        assert!(!thin.is_short(1.0));
        // Nine tenths are never taken by 4 mm of it: then to its last part.
        let volume = row(|x| if (10..15).contains(&x) { 100.0 } else { 0.0 });
        let thin = see(&volume, &rendering(0.2), None).unwrap();
        assert!((thin.to - 24.0).abs() < 0.3, "{thin:?}");
        // Bone.
        let mode = rendering(0.95);
        let hard = see(&volume, &mode, None).unwrap();
        assert!((hard.at - 20.2).abs() < 0.3 && hard.to - hard.from < 1.0);
        assert!(hard.is_short(1.0));
        // Too thin to be a place at all.
        assert_eq!(see(&volume, &rendering(0.05), None), None);
    }

    /// Skin before bone: the reader sees both, and the point is on one of them.
    #[test]
    fn something_transparent_in_front_makes_the_place_uncertain() {
        let volume = row(|x| match x {
            5 | 6 => 60.0,
            20..=24 => 100.0,
            _ => 0.0,
        });
        let point = |value, opacity| TransferPoint {
            value,
            color: [1.0; 3],
            opacity,
        };
        let points = vec![
            point(50.0, 0.0),
            point(50.0, 0.12),
            point(70.0, 0.12),
            point(99.0, 0.95),
        ];
        let mode = RayMode::Volume(VolumeLook {
            transfer: TransferFunction::new(points).unwrap(),
            shading: None,
            background: [0.0; 3],
        });
        let sight = see(&volume, &mode, None).unwrap();
        assert!(sight.from < 17.0 && sight.at > 29.0, "{sight:?}");
        assert!(!sight.is_short(1.0));
    }

    #[test]
    fn a_projection_has_the_place_of_the_value_and_all_that_looks_alike() {
        let mode = |mode| RayMode::Projection { mode, outside: 0.0 };
        let volume = row(|x| match x {
            8 => 97.0,
            20 => 99.0,
            30 => 90.0,
            _ => 10.0,
        });
        let sight = see(&volume, &mode(SlabMode::Max), None).unwrap();
        assert!((sight.at - 30.0).abs() < 0.2);
        // 97 looks like 99, and 90 does not.
        assert!(
            (sight.from - 18.0).abs() < 0.2 && sight.to < 30.2,
            "{sight:?}"
        );
        // White is white, whatever is behind it.
        let bright = row(|x| match x {
            8 => 200.0,
            20 => 900.0,
            _ => 10.0,
        });
        let sight = see(&bright, &mode(SlabMode::Max), None).unwrap();
        assert!(
            (sight.at - 30.0).abs() < 0.2 && sight.from < 18.2,
            "{sight:?}"
        );
        let sight = see(&volume, &mode(SlabMode::Min), None).unwrap();
        assert!(sight.at < 10.0 && sight.to > 49.0, "{sight:?}");
        assert!(
            look_along(
                &volume,
                &RAY,
                |_| true,
                &seeing(true, None, &mode(SlabMode::Mean))
            )
            .is_err()
        );
    }

    /// What is cropped, hidden or behind the eye is not seen.
    #[test]
    fn only_what_is_shown_counts() {
        let volume = row(|x| if x == 5 || x == 25 { 100.0 } else { 0.0 });
        let mode = RayMode::Projection {
            mode: SlabMode::Max,
            outside: 0.0,
        };
        let crop = CropBox {
            center: [25.0, 1.0, 1.0],
            half_axes: [[5.0, 0.0, 0.0], [0.0, 5.0, 0.0], [0.0, 0.0, 5.0]],
        };
        let sight = see(&volume, &mode, Some(&crop)).unwrap();
        assert!((sight.at - 35.0).abs() < 0.2 && (sight.from - 35.0).abs() < 0.2);
        let hidden = |v: [u32; 3]| v[0] > 10;
        let sight = look_along(&volume, &RAY, hidden, &seeing(true, None, &mode));
        assert!((sight.unwrap().unwrap().at - 35.0).abs() < 0.2);
        let inside = Ray {
            origin: [10.0, 1.0, 1.0],
            ..RAY
        };
        let at = |begins| look_along(&volume, &inside, |_| true, &seeing(begins, None, &mode));
        assert!((at(true).unwrap().unwrap().at - 15.0).abs() < 0.2);
        assert!((at(false).unwrap().unwrap().at + 5.0).abs() < 0.2);
        let beside = Ray {
            origin: [-10.0, 9.0, 1.0],
            ..RAY
        };
        let nothing = look_along(&volume, &beside, |_| true, &seeing(true, None, &mode));
        assert_eq!(nothing, Ok(None));
    }

    /// A body from x = 5 to 15 before bone at 20, and a surface around that. With 0.4 each, the
    /// first side takes 0.4 of the light, the second one 0.64 in all, and the bone the rest.
    #[test]
    fn bodies_and_surfaces_are_seen_too() {
        let volume = row(|x| if (20..30).contains(&x) { 100.0 } else { 0.0 });
        let depth = |p: Vec3| [-1.0, (p[0] - 5.0).min(15.0 - p[0]), -1.0, -1.0];
        let paint = |opacity| Paint {
            color: [1.0; 3],
            opacity,
        };
        let look = |body, surface: f32, alone, hidden: bool| {
            let mut paints = [Paint::default(); MOST_BODIES];
            paints[1] = paint(body);
            let solids = Solids {
                bodies: None,
                paints,
                surfaces: [
                    None,
                    Some(Isosurface {
                        value: 50.0,
                        paint: paint(surface),
                    }),
                ],
                light: Shading::default(),
                alone,
            };
            let mode = rendering(0.999);
            let seeing = Seeing {
                solids: Some((&solids, &depth)),
                ..seeing(true, None, &mode)
            };
            look_along(&volume, &RAY, |_| !hidden, &seeing).unwrap()
        };
        let near = |found: Sight, wanted: [f64; 3]| {
            let found = [found.from, found.at, found.to];
            let close = (0..3).all(|i| (found[i] - wanted[i]).abs() < 0.3);
            assert!(close, "{found:?} for {wanted:?}");
        };
        near(look(1.0, 0.0, false, false).unwrap(), [15.0; 3]);
        near(look(0.4, 0.0, false, false).unwrap(), [15.0, 25.0, 30.0]);
        near(look(0.4, 0.0, true, false).unwrap(), [15.0, 25.0, 25.0]);
        // The surface of the bone is where its values pass 50, and ends there again.
        near(look(0.0, 0.4, true, false).unwrap(), [29.5, 39.5, 39.5]);
        // Hiding parts of the volume leaves the bodies, but no surface of it.
        near(look(1.0, 1.0, false, true).unwrap(), [15.0; 3]);
        assert_eq!(look(0.0, 1.0, false, true), None);
        assert_eq!(look(0.1, 0.0, true, false), None);
    }
}
