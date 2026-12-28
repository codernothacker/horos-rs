//! The ready-made looks for CT that Horos has, and small pictures of the volume with each of
//! them.
//!
//! The pictures are made once, on the processor and from a coarse copy of the volume, so that
//! the graphics device has nothing to do for them.

use super::curve::{Curve, Knot, Light, Stop, preset_name, presets};
use crate::mpr::look::CLUTS;
use crate::theme;
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Color32, ColorImage, Context, Pos2, Rect, Response, Role, Sense, TextureHandle,
    TextureOptions, Ui, WidgetInfo, pos2,
};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Weak};
use viewer_engine::PixelUnit;
use viewer_mpr::{Grid, SeriesVolume};
use viewer_types::{Vec3, Volume, Window, dot};

#[derive(Clone, Copy)]
enum Colours {
    Grey,
    Muscles,
    Red,
    Bones,
    Stern,
}
use Colours::{Bones, Grey, Muscles, Red, Stern};

/// The opacity over the window.
#[derive(Clone, Copy)]
enum Rise {
    Linear,
    Log,
    LogInverse,
    Smooth,
}
use Rise::{Linear, Log, LogInverse, Smooth};

#[derive(Clone, Copy)]
enum Look {
    /// Over a window: its middle and its width in HU.
    Table(Colours, Rise, f64, f64),
    /// HU, colour, and opacity of 1 mm.
    Points(&'static [(f64, [f32; 3], f32)]),
}

pub struct Ready {
    pub group: &'static str,
    pub name: &'static str,
    look: Look,
    /// One of [`Light::PRESETS`].
    light: Option<&'static str>,
    /// With less grain.
    pub smooth: bool,
    pub background: [f32; 3],
}

const fn ready(
    group: &'static str,
    name: &'static str,
    look: Look,
    light: Option<&'static str>,
    smooth: bool,
    background: [f32; 3],
) -> Ready {
    Ready {
        group,
        name,
        look,
        light,
        smooth,
        background,
    }
}

/// Place from 0 to 255, and the colour there.
type Table = &'static [(u8, [u8; 3])];
const GREY: Table = &[(0, [0; 3]), (255, [255; 3])];
const MUSCLES: Table = &[
    (0, [0, 0, 0]),
    (95, [255, 21, 27]),
    (147, [255, 176, 9]),
    (201, [255, 241, 39]),
    (255, [255, 254, 251]),
];
const RED: Table = &[
    (0, [0, 0, 0]),
    (154, [198, 1, 1]),
    (207, [255, 91, 55]),
    (240, [255, 158, 128]),
    (255, [255, 248, 247]),
];
const BONES: Table = &[
    (0, [0, 0, 0]),
    (124, [217, 152, 36]),
    (202, [255, 204, 53]),
    (245, [255, 250, 67]),
    (255, [255, 254, 237]),
];

fn stops(colours: Colours) -> Vec<Stop> {
    let of = |table: Table| {
        let stop = |&(at, color): &(u8, [u8; 3])| Stop {
            at: f64::from(at) / 255.0,
            color: color.map(|c| f32::from(c) / 255.0),
        };
        table.iter().map(stop).collect()
    };
    match colours {
        Colours::Grey => of(GREY),
        Colours::Muscles => of(MUSCLES),
        Colours::Red => of(RED),
        Colours::Bones => of(BONES),
        // It has too many corners to be written down here.
        Colours::Stern => {
            const STOPS: usize = 18;
            let table = CLUTS.find("Stern").unwrap_or(0);
            (0..STOPS)
                .map(|i| Stop {
                    at: i as f64 / (STOPS - 1) as f64,
                    color: CLUTS[table]
                        .colour(i * 255 / (STOPS - 1))
                        .map(|c| f32::from(c) / 255.0),
                })
                .collect()
        }
    }
}

fn knots(rise: Rise) -> Vec<Knot> {
    let formula: fn(f64) -> f64 = match rise {
        Rise::Linear => |x| x,
        Rise::Log => |x| (1.0 + 9.0 * x).log10(),
        Rise::LogInverse => |x| 1.0 - (1.0 + 9.0 * (1.0 - x)).log10(),
        // 5 % at 180 of 255.
        Rise::Smooth => |x| {
            let corner = 180.0 / 255.0;
            match x <= corner {
                true => x / corner * 0.05,
                false => 0.05 + (x - corner) / (1.0 - corner) * 0.95,
            }
        },
    };
    let places: &[f64] = match rise {
        Rise::Linear => &[0.0, 1.0],
        Rise::Smooth => &[0.0, 180.0 / 255.0, 1.0],
        Rise::Log => &[0.0, 0.06, 0.13, 0.25, 0.4, 0.6, 0.8, 1.0],
        Rise::LogInverse => &[0.0, 0.2, 0.4, 0.6, 0.75, 0.87, 0.94, 1.0],
    };
    let knot = |&at: &f64| Knot {
        at,
        opacity: formula(at) as f32,
    };
    places.iter().map(knot).collect()
}

impl Ready {
    pub fn curve(&self) -> Curve {
        let (center, width, opacity, colors) = match self.look {
            Look::Table(colours, rise, center, width) => {
                (center, width, knots(rise), stops(colours))
            }
            Look::Points(points) => {
                let [low, high] = [points[0].0, points[points.len() - 1].0];
                let at = |value: f64| (value - low) / (high - low);
                (
                    (low + high) / 2.0,
                    high - low,
                    points
                        .iter()
                        .map(|p| Knot {
                            at: at(p.0),
                            opacity: p.2,
                        })
                        .collect(),
                    points
                        .iter()
                        .map(|p| Stop {
                            at: at(p.0),
                            color: p.1,
                        })
                        .collect(),
                )
            }
        };
        let light = self.light.map(|name| {
            let mut all = Light::PRESETS.iter();
            all.find(|l| l.0 == name).map(|l| l.1).unwrap_or_default()
        });
        let window = Window { center, width };
        let mut curve = Curve::from_points(window, (opacity, colors), light);
        curve.name = self.name.into();
        curve
    }
}

/// What is offered for a volume: name, group and look.
pub struct Offered {
    pub group: &'static str,
    pub name: &'static str,
    pub curve: Curve,
    pub background: [f32; 3],
    pub smooth: bool,
}

/// First those of this program, then, for CT, those of Horos.
pub fn offered(hounsfield: bool, images: Window) -> Vec<Offered> {
    let own = presets(hounsfield).iter().filter_map(|p| {
        Some(Offered {
            group: "",
            name: preset_name(*p),
            curve: Curve::of(*p, images).ok()?,
            background: [0.0; 3],
            smooth: false,
        })
    });
    let theirs = READY.iter().filter(|_| hounsfield).map(|r| Offered {
        group: r.group,
        name: r.name,
        curve: r.curve(),
        background: r.background,
        smooth: r.smooth,
    });
    own.chain(theirs).collect()
}

/// The width of a preset, and of its picture.
pub const TILE: f32 = 116.0;
/// Two lines of a name.
const NAME: f32 = 34.0;

/// A button with the picture and the name, and a frame when it is `on`.
pub fn tile(ui: &mut Ui, preset: &Offered, picture: Option<&TextureHandle>, on: bool) -> Response {
    let size = egui::vec2(TILE, TILE + NAME);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, preset.name));
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect.expand(3.0), theme::RADIUS, theme::PRESSED);
    }
    let place = rect.with_max_y(rect.top() + TILE);
    match picture {
        Some(picture) => {
            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            ui.painter()
                .image(picture.id(), place, whole, Color32::WHITE);
        }
        None => {
            ui.painter().rect_filled(place, 0.0, theme::IMAGE);
        }
    }
    if on {
        let stroke = egui::Stroke::new(2.0, theme::ACCENT);
        let outside = egui::StrokeKind::Outside;
        ui.painter().rect_stroke(place, 2.0, stroke, outside);
    }
    let font = theme::font(theme::BODY);
    let mut words = LayoutJob::simple(preset.name.into(), font, theme::TEXT, TILE);
    words.halign = egui::Align::Center;
    let galley = ui.painter().layout_job(words);
    let at = pos2(rect.center().x, place.bottom() + 2.0);
    ui.painter().galley(at, galley, theme::TEXT);
    response
}

/// Pixels of a small picture in each direction.
const SIDE: usize = 116;
/// So many steps are as long as the picture is wide.
const STEPS: f64 = 72.0;
/// Voxels of the copy in each direction, at most.
const COARSE: usize = 96;

/// The mean of blocks of voxels.
struct Coarse {
    dims: [usize; 3],
    values: Vec<f32>,
    /// Voxels of the volume for one of these.
    step: [f64; 3],
}

impl Coarse {
    fn of(volume: &Volume) -> Self {
        let full = volume.dims.map(|n| n as usize);
        let voxels = &volume.voxels;
        let block = full.map(|n| n.div_ceil(COARSE).max(1));
        let dims: [usize; 3] = std::array::from_fn(|i| full[i].div_ceil(block[i]));
        // Of a large block some voxels are enough.
        let skip = block.map(|b| b.div_ceil(3));
        let mut values = Vec::with_capacity(dims.iter().product());
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let (mut sum, mut count) = (0.0, 0);
                    let range = |i: usize, at: usize| {
                        let begin = at * block[i];
                        (begin..(begin + block[i]).min(full[i])).step_by(skip[i])
                    };
                    for k in range(2, z) {
                        for j in range(1, y) {
                            for i in range(0, x) {
                                sum += f64::from(voxels[i + full[0] * (j + full[1] * k)]);
                                count += 1;
                            }
                        }
                    }
                    values.push((sum / f64::from(count.max(1))) as f32);
                }
            }
        }
        Self {
            dims,
            values,
            step: block.map(|b| b as f64),
        }
    }

    /// Between the eight around it, so that no steps are seen. `None` outside.
    fn at(&self, voxel: Vec3) -> Option<f32> {
        let (mut low, mut next, mut part) = ([0; 3], [0; 3], [0.0; 3]);
        let mut along = 1;
        for i in 0..3 {
            let n = (voxel[i] + 0.5) / self.step[i];
            if !(0.0..self.dims[i] as f64).contains(&n) {
                return None;
            }
            let from = (n - 0.5).clamp(0.0, (self.dims[i] - 1) as f64);
            let index = from as usize;
            (low[i], part[i]) = (index * along, (from - index as f64) as f32);
            next[i] = if index + 1 < self.dims[i] { along } else { 0 };
            along *= self.dims[i];
        }
        let mix = |a: f32, b: f32, part: f32| a + (b - a) * part;
        let row = |at: usize| mix(self.values[at], self.values[at + next[0]], part[0]);
        let plane = |at: usize| mix(row(at), row(at + next[1]), part[1]);
        let at = low[0] + low[1] + low[2];
        Some(mix(plane(at), plane(at + next[2]), part[2]))
    }
}

/// From the front, the whole volume, with light from the viewer as in the large picture.
fn picture(volume: &Coarse, grid: &Grid, of: &Offered) -> Option<Vec<u8>> {
    let look = of.curve.look().ok()?;
    let corners = grid.corners();
    let center = grid.center();
    let radius = corners.iter().fold(0.0f64, |far, c| {
        let [x, _, z]: Vec3 = std::array::from_fn(|i| (c[i] - center[i]).abs());
        far.max(x).max(z)
    });
    let deep = corners.iter().map(|c| (c[1] - center[1]).abs());
    let deep = deep.fold(0.0, f64::max);
    let pixel = 2.0 * radius / SIDE as f64;
    let step = (2.0 * radius / STEPS).min(2.0 * deep.max(pixel) / 24.0);
    let steps = (2.0 * deep / step).ceil() as usize;
    // Of the voxels at these ways in patient space.
    let ways =
        [[pixel, 0.0, 0.0], [0.0, step, 0.0], [0.0, 0.0, -pixel]].map(|way| grid.voxels_along(way));
    let back = of.background.map(f64::from);
    let mut rgb = Vec::with_capacity(SIDE * SIDE * 3);
    for row in 0..SIDE {
        for column in 0..SIDE {
            let from = |n: usize| (n as f64 + 0.5 - SIDE as f64 / 2.0) * pixel;
            let begin = [
                center[0] + from(column),
                center[1] - deep,
                center[2] - from(row),
            ];
            let mut at = grid.to_voxel(begin);
            let (mut color, mut clear) = ([0.0; 3], 1.0);
            for _ in 0..steps {
                if let Some(value) = volume.at(at) {
                    let [r, g, b, opacity] = look.transfer.at(f64::from(value));
                    if opacity > 0.0 {
                        let opaque = 1.0 - (1.0 - opacity.min(0.9999)).powf(step);
                        let lit = light(volume, at, &ways, [pixel, step, pixel], &look);
                        for (sum, c) in color.iter_mut().zip([r, g, b]) {
                            let c = c * lit[0] + lit[1];
                            *sum += clear * opaque * c.min(1.0);
                        }
                        clear *= 1.0 - opaque;
                        if clear < 0.01 {
                            break;
                        }
                    }
                }
                at = std::array::from_fn(|i| at[i] + ways[1][i]);
            }
            rgb.extend((0..3).map(|i| {
                let c = color[i] + clear * back[i];
                (c * 255.0).round().clamp(0.0, 255.0) as u8
            }));
        }
    }
    Some(rgb)
}

/// What a colour is multiplied with, and what is added.
fn light(
    volume: &Coarse,
    at: Vec3,
    ways: &[Vec3; 3],
    mm: [f64; 3],
    look: &viewer_render::VolumeLook,
) -> [f64; 2] {
    let Some(shading) = look.shading else {
        return [1.0, 0.0];
    };
    let slope: Vec3 = std::array::from_fn(|k| {
        let beside = |side: f64| {
            let there = std::array::from_fn(|i| at[i] + side * ways[k][i]);
            f64::from(volume.at(there).unwrap_or_default())
        };
        (beside(1.0) - beside(-1.0)) / mm[k]
    });
    let length = dot(slope, slope).sqrt();
    let facing = if length > 1e-6 {
        (slope[1] / length).abs()
    } else {
        0.0
    };
    let s = [
        shading.ambient,
        shading.diffuse,
        shading.specular,
        shading.power,
    ]
    .map(f64::from);
    [s[0] + s[1] * facing, s[2] * facing.powf(s[3])]
}

type Made = (usize, Option<Vec<u8>>);

/// The small pictures of a volume, once they were asked for.
#[derive(Default)]
pub struct Pictures {
    of: Option<(Weak<SeriesVolume>, Window)>,
    job: Option<Receiver<Made>>,
    shown: Vec<Option<TextureHandle>>,
}

impl Pictures {
    /// In the order of [`offered`], as many as there are already.
    pub fn get(
        &mut self,
        ctx: &Context,
        volume: &Arc<SeriesVolume>,
        images: Window,
        wake: &Arc<dyn Fn() + Send + Sync>,
    ) -> &[Option<TextureHandle>] {
        let same = |of: &(Weak<SeriesVolume>, Window)| {
            std::ptr::eq(of.0.as_ptr(), Arc::as_ptr(volume)) && of.1 == images
        };
        // Those of another window or phase stay until each has its next one.
        if self.job.is_none() && !self.of.as_ref().is_some_and(same) {
            self.of = Some((Arc::downgrade(volume), images));
            self.job = Some(start(Arc::clone(volume), images, Arc::clone(wake)));
        }
        while let Some(job) = &self.job {
            match job.try_recv() {
                Ok((i, rgb)) => {
                    let texture = rgb.map(|rgb| {
                        let image = ColorImage::from_rgb([SIDE, SIDE], &rgb);
                        ctx.load_texture("3d-preset", image, TextureOptions::LINEAR)
                    });
                    if self.shown.len() <= i {
                        self.shown.resize_with(i + 1, || None);
                    }
                    self.shown[i] = texture;
                }
                Err(TryRecvError::Empty) => break,
                // All are there. The presets work without a picture too.
                Err(TryRecvError::Disconnected) => self.job = None,
            }
        }
        &self.shown
    }

    /// For the tests and `--flow`.
    pub fn shown(&self) -> &[Option<TextureHandle>] {
        &self.shown
    }

    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }
}

/// Ends when nobody waits for them any more.
fn start(
    volume: Arc<SeriesVolume>,
    images: Window,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Receiver<Made> {
    let (sender, answer) = channel();
    let work = move || {
        let hounsfield = *volume.unit() == PixelUnit::Hounsfield;
        let (coarse, grid) = (Coarse::of(volume.volume()), *volume.grid());
        drop(volume);
        for (i, preset) in offered(hounsfield, images).iter().enumerate() {
            if sender.send((i, picture(&coarse, &grid, preset))).is_err() {
                return;
            }
            wake();
        }
    };
    // Without the thread there are no pictures.
    let _ = std::thread::Builder::new()
        .name("3d-presets".into())
        .spawn(work);
    answer
}

/// Values of Horos, <https://github.com/horosproject/horos>, `Resources/3DPRESETS`. It takes
/// the square of the opacities of points, which is done here already.
#[rustfmt::skip]
pub const READY: [Ready; 29] = [
    ready("Basic", "High Contrast", Look::Table(Muscles, Log, 304.2, 269.9), Some("Bright"), false, [0.0, 0.0, 0.0]),
    ready("Basic", "Low Contrast", Look::Table(Muscles, LogInverse, 304.2, 269.9), Some("Bright"), false, [0.0, 0.0, 0.0]),
    ready("Basic", "Mid Contrast", Look::Table(Muscles, Linear, 257.1, 296.3), Some("Bright"), false, [0.0, 0.0, 0.0]),
    ready("Basic", "No Shading", Look::Table(Muscles, Linear, 257.1, 296.3), None, false, [0.0, 0.0, 0.0]),
    ready("Bone CT", "Black & White", Look::Table(Grey, LogInverse, 166.3, 176.7), Some("Bright"), true, [1.0, 1.0, 0.99]),
    ready("Bone CT", "Bone + Skin", Look::Points(&[(-713.8, [0.0, 0.428, 0.0], 0.0), (-654.0, [0.0, 0.428, 0.0], 0.0437), (-640.2, [0.0, 0.428, 0.0], 0.0841), (-590.3, [0.0, 0.428, 0.0], 0.0437), (-544.6, [0.0, 0.428, 0.0], 0.0437), (72.3, [0.0, 0.0, 0.0], 0.0), (164.6, [1.0, 0.0, 0.0], 0.1116), (262.7, [1.0, 0.999, 0.0], 0.1116), (333.1, [1.0, 1.0, 1.0], 0.1116)]), None, true, [0.0, 0.0, 0.0]),
    ready("Bone CT", "Bone + Skin II", Look::Points(&[(-713.8, [0.072, 0.994, 1.0], 0.0), (-654.0, [0.072, 0.994, 1.0], 0.0437), (-640.2, [0.072, 0.994, 1.0], 0.0841), (-590.3, [0.072, 0.994, 1.0], 0.0437), (-544.6, [0.072, 0.994, 1.0], 0.0437), (66.7, [0.0, 0.0, 0.0], 0.0), (84.3, [1.0, 0.0, 0.0], 0.0357), (366.8, [1.0, 0.999, 0.0], 0.416), (1585.4, [1.0, 1.0, 1.0], 0.6225)]), None, true, [0.0, 0.0, 0.0]),
    ready("Bone CT", "Dark Bone", Look::Points(&[(-812.0, [0.0, 1.0, 1.0], 0.0), (-622.0, [0.0, 1.0, 1.0], 0.0269), (-420.0, [0.0, 1.0, 1.0], 0.1332), (-262.8, [0.0, 1.0, 1.0], 0.0), (46.7, [0.0, 0.0, 0.0], 0.0), (135.0, [1.0, 1.0, 1.0], 0.0676), (244.7, [0.2, 0.2, 0.2], 0.2809)]), None, false, [1.0, 1.0, 1.0]),
    ready("Bone CT", "Glossy", Look::Table(Bones, LogInverse, 163.5, 133.6), Some("Endoscopy"), true, [0.0, 0.0, 0.0]),
    ready("Bone CT", "Glossy II", Look::Table(Bones, Smooth, 145.9, 137.9), Some("Endoscopy"), true, [0.0, 0.0, 0.0]),
    ready("Bone CT", "Gold Bone", Look::Points(&[(-812.0, [0.0, 1.0, 1.0], 0.0), (-622.0, [0.0, 1.0, 1.0], 0.0269), (-420.0, [0.0, 1.0, 1.0], 0.1332), (-262.8, [0.0, 1.0, 1.0], 0.0), (-104.6, [0.0, 0.0, 0.0], 0.0), (266.5, [1.0, 0.999, 0.0], 0.0676), (728.1, [1.0, 0.999, 0.0], 0.2809)]), Some("Glossy Bone"), true, [0.0, 0.0, 0.0]),
    ready("Bone CT", "Pencil", Look::Table(Grey, LogInverse, 381.5, 640.5), Some("Glossy Bone"), false, [1.0, 0.99, 0.99]),
    ready("Bone CT", "Soft", Look::Table(Bones, LogInverse, 163.5, 133.6), Some("Bright"), true, [0.0, 0.0, 0.0]),
    ready("Bone CT", "Yellow Bone", Look::Points(&[(-812.0, [0.0, 1.0, 1.0], 0.0), (-622.0, [0.0, 1.0, 1.0], 0.0269), (-420.0, [0.0, 1.0, 1.0], 0.1332), (-262.8, [0.0, 1.0, 1.0], 0.0), (50.7, [0.0, 0.0, 0.0], 0.0), (123.5, [1.0, 0.999, 0.0], 0.0676), (214.0, [1.0, 0.999, 0.0], 0.2809)]), Some("Bright"), false, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Airways", Look::Points(&[(-643.8, [0.0, 0.605, 0.706], 0.0), (-584.7, [0.0, 0.605, 0.706], 0.0724), (-382.7, [0.0, 0.605, 0.706], 0.2209), (-235.2, [0.0, 0.605, 0.706], 0.0)]), None, true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Airways II", Look::Points(&[(-742.1, [0.0, 0.605, 0.706], 0.0), (-683.0, [0.0, 0.605, 0.706], 0.0024), (-481.0, [0.0, 0.605, 0.706], 0.0625), (-333.5, [0.0, 0.605, 0.706], 0.0)]), None, true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Red on White", Look::Table(Red, LogInverse, 372.8, 449.3), Some("Bright"), false, [1.0, 0.99, 0.99]),
    ready("Soft Tissue CT", "Skin On Blue", Look::Points(&[(-923.2, [0.988, 1.0, 1.0], 0.0), (-733.3, [0.988, 1.0, 1.0], 0.0076), (-531.3, [0.988, 1.0, 1.0], 0.0734), (-372.8, [0.988, 1.0, 1.0], 0.0), (142.3, [0.0, 0.0, 0.0], 0.0), (332.3, [1.0, 0.0, 0.0], 0.1318), (534.3, [1.0, 0.999, 0.0], 0.3181), (679.3, [1.0, 1.0, 1.0], 0.9409)]), Some("Bright"), true, [0.0, 0.98, 1.0]),
    ready("Soft Tissue CT", "Skin On Blue II", Look::Points(&[(-923.2, [0.988, 1.0, 1.0], 0.0), (-733.3, [0.988, 1.0, 1.0], 0.0076), (-531.3, [0.988, 1.0, 1.0], 0.0734), (-372.8, [0.988, 1.0, 1.0], 0.0), (142.3, [0.0, 0.0, 0.0], 0.0), (332.3, [1.0, 0.0, 0.0], 0.1318), (534.3, [1.0, 0.999, 0.0], 0.3181), (679.3, [1.0, 1.0, 1.0], 0.9409)]), None, true, [0.0, 0.98, 1.0]),
    ready("Soft Tissue CT", "Soft + Skin", Look::Points(&[(-643.8, [0.0, 0.0, 0.0], 0.0), (-584.7, [1.0, 0.0, 0.0], 0.0724), (-382.7, [1.0, 0.999, 0.0], 0.2209), (-237.7, [1.0, 1.0, 1.0], 0.2694), (-75.4, [0.0, 0.0, 0.0], 0.0), (114.6, [1.0, 0.0, 0.0], 0.0778), (316.6, [1.0, 0.999, 0.0], 0.0835), (461.6, [1.0, 1.0, 1.0], 0.0835)]), Some("Endoscopy"), true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Soft + Skin II", Look::Points(&[(-643.8, [0.0, 0.605, 0.706], 0.0), (-584.7, [0.0, 0.605, 0.706], 0.0724), (-382.7, [0.0, 0.605, 0.706], 0.2209), (-235.2, [0.0, 0.605, 0.706], 0.0), (-75.4, [0.0, 0.0, 0.0], 0.0), (114.6, [1.0, 0.0, 0.0], 0.0778), (316.6, [1.0, 0.999, 0.0], 0.0835), (461.6, [1.0, 1.0, 1.0], 0.0835)]), Some("Endoscopy"), true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Soft + Skin III", Look::Points(&[(-643.8, [0.0, 0.605, 0.706], 0.0), (-584.7, [0.0, 0.605, 0.706], 0.0724), (-382.7, [0.0, 0.605, 0.706], 0.2209), (-235.2, [0.0, 0.605, 0.706], 0.0), (-75.4, [0.0, 0.0, 0.0], 0.0), (114.6, [1.0, 0.0, 0.0], 0.0778), (316.6, [1.0, 0.999, 0.0], 0.0835), (461.6, [1.0, 1.0, 1.0], 0.0835)]), None, true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Soft On Blue", Look::Table(Muscles, Linear, 372.8, 449.3), Some("Bright"), true, [0.0, 0.28, 0.26]),
    ready("Soft Tissue CT", "Soft on White", Look::Table(Muscles, LogInverse, 372.8, 449.3), Some("Bright"), false, [1.0, 0.99, 0.99]),
    ready("Soft Tissue CT", "Standard", Look::Table(Muscles, LogInverse, 199.6, 243.7), Some("Bright"), false, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Vascular", Look::Table(Stern, LogInverse, 363.0, 388.8), Some("Endoscopy"), true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Vascular II", Look::Table(Red, LogInverse, 262.4, 189.6), Some("Endoscopy"), true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Vascular III", Look::Table(Muscles, LogInverse, 341.7, 284.5), Some("Glossy Vascular"), true, [0.0, 0.0, 0.0]),
    ready("Soft Tissue CT", "Vascular IV", Look::Table(Red, Linear, 311.0, 272.5), Some("Glossy Bone"), true, [0.0, 0.0, 0.0]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_looks_of_horos_work() {
        let images = Window {
            center: 40.0,
            width: 400.0,
        };
        let all = offered(true, images);
        assert_eq!(all.len(), presets(true).len() + 29);
        for o in &all {
            assert!(o.curve.is_usable(), "{}", o.name);
            let names = all
                .iter()
                .filter(|b| (b.group, b.name) == (o.group, o.name));
            assert_eq!(names.count(), 1, "{}", o.name);
        }
        assert_eq!(offered(false, images).len(), presets(false).len());
        // "Standard" by hand: 77.8 to 321.5 HU, and in the middle 1 - log10(5.5).
        let standard = all.iter().find(|o| o.name == "Standard").unwrap();
        let w = standard.curve.window();
        assert_eq!((w.center, w.width), (199.6, 243.7));
        let half = standard.curve.opacity_at(0.5);
        assert!((half - 0.26).abs() < 0.03, "{half}");
        // A curve of points: 0.29 squared at -640 HU, in green.
        let skin = all.iter().find(|o| o.name == "Bone + Skin").unwrap();
        let [r, g, b, opacity] = skin.curve.look().unwrap().transfer.at(-640.2);
        assert!((opacity - 0.0841).abs() < 1e-3);
        assert!(g > 0.4 && r < 0.01 && b < 0.01);
    }

    /// Bone of 700 HU in tissue of 40 HU, in air: each look shows it in its own way.
    #[test]
    fn the_small_pictures_tell_the_looks_apart() {
        let dims = [120u32, 100, 40];
        let mut voxels = Vec::new();
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let far = |c: [i32; 3], r: i32| {
                        let by = [x, y, z].map(|v| v as i32);
                        let by = [by[0] - c[0], by[1] - c[1], 2 * (by[2] - c[2])];
                        by.iter().map(|v| v * v).sum::<i32>() < r * r
                    };
                    voxels.push(match (far([80, 50, 20], 12), far([60, 50, 20], 38)) {
                        (true, _) => 700.0,
                        (_, true) => 40.0,
                        _ => -1000.0,
                    });
                }
            }
        }
        let volume = Volume {
            dims,
            voxels: voxels.into(),
            first_slice: viewer_types::PlaneGeometry {
                origin: [-59.5, -49.5, 0.0],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: 1.0,
                row_spacing: 1.0,
            },
            slice_step: [0.0, 0.0, 2.0],
        };
        let grid = Grid::of(&volume).unwrap();
        let coarse = Coarse::of(&volume);
        assert_eq!(coarse.dims, [60, 50, 40]);
        assert!((coarse.at([80.0, 50.0, 20.0]).unwrap() - 700.0).abs() < 1e-3);
        assert!(coarse.at([-2.0, 0.0, 0.0]).is_none());
        let all = offered(
            true,
            Window {
                center: 40.0,
                width: 400.0,
            },
        );
        let made: Vec<_> = all
            .iter()
            .map(|o| picture(&coarse, &grid, o).unwrap())
            .collect();
        let named = |name| &made[all.iter().position(|o| o.name == name).unwrap()];
        // 120 mm over all pixels, and the picture from the front has x to the right.
        let pixel = |rgb: &[u8], x: f64| -> [u8; 3] {
            let column = ((x / 120.0 + 0.5) * SIDE as f64) as usize;
            let i = 3 * (SIDE / 2 * SIDE + column);
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        // The bone is right of the middle, and only there.
        for name in ["Standard", "Glossy", "Soft"] {
            let rgb = named(name);
            let (bone, tissue) = (pixel(rgb, 20.0), pixel(rgb, -10.0));
            let apart = bone.iter().zip(tissue).map(|(a, b)| a.abs_diff(b)).max();
            assert!(apart.unwrap() > 100, "{name}: {bone:?} {tissue:?}");
        }
        assert_eq!(pixel(named("Dark Bone"), -55.0), [255; 3]);
        assert_eq!(pixel(named("Standard"), -55.0), [0; 3]);
        for (i, a) in made.iter().enumerate() {
            for (j, b) in made.iter().enumerate().skip(i + 1) {
                let names = [all[i].name, all[j].name];
                let differ = a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 3).count();
                // This volume has no lungs and no skin for their second versions.
                let same = [
                    ["Airways", "Airways II"],
                    ["Soft + Skin II", "Soft + Skin III"],
                ];
                assert!(differ > 20 || same.contains(&names), "{names:?}: {differ}");
            }
        }
    }
}
