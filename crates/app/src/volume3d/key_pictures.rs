//! Small pictures of the key positions of a flight.
//!
//! They are made on the processor, one after the other on one thread that lets all others go
//! first, so that the graphics device has nothing to do for them. Without a graphics card the
//! large picture needs the processor too: the thread waits as long as that is not complete, and
//! as long as something moves. Only those that can be seen in the panel are made, and only some
//! are kept.

use super::cuts::Seen;
use super::endo::Endo;
use super::fly::KeyState;
use super::gpu::display;
use super::scene::{Mode, Panel, Scene};
use crate::mpr::gpu::Looks;
use crate::mpr::look::{CLUTS, Opacity};
use eframe::egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Weak};
use std::time::Duration;
use viewer_flight::{Key, Pose};
use viewer_mpr::{Grid, SeriesVolume};
use viewer_render::{Camera, Clut, CropBox, RenderError, SlabMode, VolumeLook, reference};
use viewer_types::{Frame, Pixels, Vec3, VoiFunction, Volume, cross, dot};

/// Pixels in each direction, for 64 points.
pub const SIDE: usize = 96;
/// Of a long path, at most. All together less than 2 MB.
const MOST: usize = 48;
/// How often a waiting thread looks whether it may go on.
const NAP: Duration = Duration::from_millis(15);
/// How often the window looks whether a picture can be begun.
const LOOK_AGAIN: Duration = Duration::from_millis(200);
/// Entries of the table of colours.
const TABLE: usize = 1024;

/// What belongs to the window and not to a key.
#[derive(Clone)]
struct Around {
    volume: Weak<SeriesVolume>,
    background: [f32; 3],
    slab: Option<CropBox>,
    /// What is hidden.
    cuts: Option<u64>,
}

impl PartialEq for Around {
    fn eq(&self, other: &Self) -> bool {
        self.volume.ptr_eq(&other.volume)
            && self.background == other.background
            && self.slab == other.slab
            && self.cuts == other.cuts
    }
}

/// Everything that decides about a picture. Not the number of the key: when keys change their
/// places, the pictures go with them.
#[derive(Clone, PartialEq)]
struct Of {
    pose: Pose,
    state: KeyState,
    around: Around,
}

impl Of {
    fn is_same_key(&self, other: &Self) -> bool {
        self.pose == other.pose && self.state == other.state
    }
}

struct Made {
    of: Of,
    /// `None` when it cannot be made.
    texture: Option<TextureHandle>,
    /// Of [`KeyPictures::asked`].
    used: u64,
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    wait: AtomicBool,
}

impl Control {
    /// Waits as long as it has to. `false` when nobody wants the picture any more.
    fn go_on(&self) -> bool {
        while !self.stop.load(Ordering::Relaxed) {
            if !self.wait.load(Ordering::Relaxed) {
                return true;
            }
            std::thread::sleep(NAP);
        }
        false
    }
}

struct Job {
    of: Of,
    control: Arc<Control>,
    answer: Receiver<Option<Vec<u8>>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct KeyPictures {
    made: Vec<Made>,
    job: Option<Job>,
    asked: u64,
    /// One bit for each voxel that is shown, only while pictures are being made.
    shown: Option<(u64, Arc<[u64]>)>,
    /// All that were asked for last are there.
    complete: bool,
}

impl KeyPictures {
    /// All that can be seen in the panel are there. For the tests and `--flow`.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.made.iter().filter(|m| m.texture.is_some()).count()
    }

    #[cfg(test)]
    pub fn is_waiting(&self) -> bool {
        let job = self.job.as_ref();
        job.is_some_and(|j| j.control.wait.load(Ordering::Relaxed))
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(job) = &self.job else {
            return;
        };
        let rgb = match job.answer.try_recv() {
            Err(TryRecvError::Empty) => return,
            answer => answer.ok().flatten(),
        };
        let texture = rgb.map(|rgb| {
            let image = ColorImage::from_rgb([SIDE; 2], &rgb);
            ctx.load_texture("3d-key", image, TextureOptions::LINEAR)
        });
        if let Some(job) = self.job.take() {
            // The one before of the same key has been shown until now.
            self.made.retain(|m| !m.of.is_same_key(&job.of));
            self.made.push(Made {
                of: job.of.clone(),
                texture,
                used: self.asked,
            });
        }
        while self.made.len() > MOST {
            let oldest = (0..self.made.len()).min_by_key(|i| self.made[*i].used);
            self.made.swap_remove(oldest.unwrap_or(0));
        }
    }
}

impl Scene {
    /// Nobody waits for anything, and nothing moves.
    fn is_at_rest(&self, needs_gpu: bool) -> bool {
        self.grab.is_none()
            && !self.planes.is_held()
            && !self.turning.is_busy()
            && self.settled(needs_gpu)
    }

    /// Before each frame.
    pub(super) fn key_pictures_logic(&mut self) {
        if self.panel != Some(Panel::Fly) {
            (self.fly.small.job, self.fly.small.shown) = (None, None);
        }
        if let Some(job) = &self.fly.small.job {
            let wait = !self.is_at_rest(self.on_gpu.is_some());
            job.control.wait.store(wait, Ordering::Relaxed);
        }
    }

    fn picture_of(&self, key: &Key<KeyState>) -> Of {
        let slab = self.slab_box_for(&self.key_camera(&key.pose, &key.state));
        Of {
            pose: key.pose,
            state: key.state.clone(),
            around: Around {
                volume: Arc::downgrade(&self.volume),
                background: self.appearance.background,
                slab,
                cuts: self.cuts.hides().then(|| self.cuts.revision()),
            },
        }
    }

    fn key_camera(&self, pose: &Pose, state: &KeyState) -> Camera {
        let size = [SIDE as u32; 2];
        match &self.endo {
            Some(endo) => Endo {
                pose: *pose,
                ..*endo
            }
            .camera(size),
            None => {
                let mut eye = self.eye.bare();
                eye.set_pose(pose);
                eye.perspective = state.perspective;
                eye.camera(&self.body, size)
            }
        }
    }

    /// The pictures of these keys, as far as they are there. Begins the next one of them when
    /// nobody waits for something else.
    pub(super) fn key_pictures(
        &mut self,
        ctx: &Context,
        keys: &[usize],
        needs_gpu: bool,
    ) -> Vec<Option<TextureId>> {
        self.fly.small.poll(ctx);
        let wanted: Vec<Option<Of>> = keys
            .iter()
            .map(|i| Some(self.picture_of(self.fly.flight.keys.get(*i)?)))
            .collect();
        let small = &mut self.fly.small;
        small.asked += 1;
        let asked = small.asked;
        let mut missing = None;
        let mut shown = Vec::with_capacity(wanted.len());
        for of in &wanted {
            let made = of.as_ref().and_then(|of| {
                let mut made = small.made.iter_mut();
                made.find(|m| m.of.is_same_key(of))
            });
            if let Some(of) = of
                && made.as_ref().is_none_or(|m| m.of != *of)
            {
                missing.get_or_insert_with(|| of.clone());
            }
            shown.push(made.and_then(|made| {
                made.used = asked;
                Some(made.texture.as_ref()?.id())
            }));
        }
        // Scrolled away, or it looks different by now.
        let is_wanted = |job: &Job| wanted.iter().flatten().any(|of| *of == job.of);
        if small.job.as_ref().is_some_and(|job| !is_wanted(job)) {
            small.job = None;
        }
        small.complete = missing.is_none();
        match missing {
            None => small.shown = None,
            Some(_) if small.job.is_some() => {}
            Some(of) if self.is_at_rest(needs_gpu) => self.begin_key_picture(of),
            Some(_) => ctx.request_repaint_after(LOOK_AGAIN),
        }
        shown
    }

    fn begin_key_picture(&mut self, of: Of) {
        let mask = match of.around.cuts {
            None => None,
            Some(revision) => {
                if self.fly.small.shown.as_ref().map(|s| s.0) != Some(revision) {
                    let Some(edit) = self.cuts.edit() else {
                        return;
                    };
                    self.fly.small.shown = Some((revision, edit.bits().into()));
                }
                self.fly.small.shown.as_ref().map(|s| Arc::clone(&s.1))
            }
        };
        let view = self.view_of(&of);
        let how = self.how_of(&of.state);
        let volume = Arc::clone(&self.volume);
        let control = Arc::<Control>::default();
        let (sender, answer) = channel();
        let (go_on, wake) = (Arc::clone(&control), Arc::clone(&self.wake));
        let work = move || {
            crate::hero::lower_priority();
            let made = how.and_then(|how| picture(&volume, &view, &how, mask.as_deref(), &go_on));
            // The volume may be the last one of a window that is closed.
            drop(volume);
            if !go_on.stop.load(Ordering::Relaxed) {
                let _ = sender.send(made.ok().flatten());
                wake();
            }
        };
        let started = std::thread::Builder::new()
            .name("3d-key-pictures".into())
            .spawn(work);
        // Without the thread there are no pictures. The answer is then that it cannot be made.
        drop(started);
        self.fly.small.job = Some(Job {
            of,
            control,
            answer,
        });
    }

    /// The picture of a key, made now.
    #[cfg(test)]
    pub fn key_pixels(&self, key: usize) -> Vec<u8> {
        let of = self.picture_of(&self.fly.flight.keys[key]);
        let (view, how) = (self.view_of(&of), self.how_of(&of.state).unwrap());
        let made = picture(&self.volume, &view, &how, None, &Control::default());
        made.unwrap().unwrap()
    }

    fn view_of(&self, of: &Of) -> Seen {
        Seen {
            camera: self.key_camera(&of.pose, &of.state),
            size: [SIDE as u32; 2],
            crop: of.around.slab.or_else(|| of.state.crop_box(&self.whole)),
        }
    }

    fn how_of(&self, state: &KeyState) -> Result<How, RenderError> {
        let mode = match state.mode {
            Mode::Volume => {
                let mut look = state.curve.look()?;
                look.background = self.appearance.background;
                return Ok(How::Rendering(look));
            }
            Mode::Mip => SlabMode::Max,
            Mode::MinIp => SlabMode::Min,
            Mode::Mean => SlabMode::Mean,
        };
        let mut base = self.look.clone();
        base.restore(&state.look);
        Ok(How::Projection(
            mode,
            Box::new(Looks {
                base,
                base_inverted: self.volume.inverted(),
                over: None,
            }),
        ))
    }
}

enum How {
    Rendering(VolumeLook),
    Projection(SlabMode, Box<Looks>),
}

/// The part of `part` in which a value that begins with `start` and changes by `speed` is
/// between two others.
fn clip(start: f64, speed: f64, [low, high]: [f64; 2], part: [f64; 2]) -> [f64; 2] {
    if speed.abs() < 1e-9 {
        return match (low..=high).contains(&start) {
            true => part,
            false => [1.0, 0.0],
        };
    }
    let (a, b) = ((low - start) / speed, (high - start) / speed);
    [part[0].max(a.min(b)), part[1].min(a.max(b))]
}

/// The volume as a ray sees it.
struct Voxels<'a> {
    volume: &'a Volume,
    dims: [usize; 3],
    mask: Option<&'a [u64]>,
}

impl Voxels<'_> {
    /// Beside the volume that of the nearest voxel.
    fn at(&self, v: Vec3) -> f32 {
        let (mut low, mut high, mut part) = ([0; 3], [0; 3], [0.0; 3]);
        for i in 0..3 {
            let at = v[i].clamp(0.0, self.dims[i] as f64 - 1.0);
            low[i] = at as usize;
            high[i] = (low[i] + 1).min(self.dims[i] - 1);
            part[i] = (at - low[i] as f64) as f32;
        }
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let row = |y: usize, z: usize| {
            let start = self.dims[0] * (y + self.dims[1] * z);
            let [a, b] = [low[0], high[0]].map(|x| self.volume.voxels[start + x]);
            mix(a, b, part[0])
        };
        let slice = |z: usize| mix(row(low[1], z), row(high[1], z), part[1]);
        mix(slice(low[2]), slice(high[2]), part[2])
    }

    fn is_hidden(&self, v: Vec3) -> bool {
        let Some(mask) = self.mask else {
            return false;
        };
        let [x, y, z]: [usize; 3] = std::array::from_fn(|i| {
            let last = self.dims[i] as f64 - 1.0;
            v[i].round().clamp(0.0, last) as usize
        });
        let row = self.dims[0].div_ceil(64) * (y + self.dims[1] * z);
        mask.get(row + x / 64)
            .is_some_and(|w| w >> (x % 64) & 1 == 0)
    }
}

/// Red, green and blue of each pixel. `None` when nobody wants it any more. It follows
/// `raycast.wgsl` of `viewer-render`, with fewer samples when a pixel is large.
fn picture(
    volume: &SeriesVolume,
    view: &Seen,
    how: &How,
    mask: Option<&[u64]>,
    control: &Control,
) -> Result<Option<Vec<u8>>, RenderError> {
    let (grid, range) = (*volume.grid(), volume.range());
    render(volume.volume(), (&grid, range), view, how, mask, &|| {
        control.go_on()
    })
}

fn render(
    volume: &Volume,
    (grid, range): (&Grid, [f32; 2]),
    view: &Seen,
    how: &How,
    mask: Option<&[u64]>,
    go_on: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>, RenderError> {
    let voxels = Voxels {
        volume,
        dims: volume.dims.map(|n| n as usize),
        mask,
    };
    let side = grid.smallest_voxel_side();
    let pixel = view.camera.field[0] / f64::from(view.size[0]);
    let gap = (side / 2.0).max(pixel / 3.0);
    // From a place in the patient to one in the box, which reaches from -1 to 1.
    let rows = view.crop.map(|b| {
        std::array::from_fn::<_, 3, _>(|i| {
            let across = cross(b.half_axes[(i + 1) % 3], b.half_axes[(i + 2) % 3]);
            let reach = dot(across, b.half_axes[i]);
            (across.map(|v| v / reach), b.center)
        })
    });
    let caster = match how {
        How::Rendering(look) => Some(Caster::new(look, grid, range, side)),
        How::Projection(..) => None,
    };
    let [width, height] = view.size;
    let mut colours: Vec<[f64; 3]> = Vec::with_capacity((width * height) as usize);
    let mut values = Vec::new();
    for row in 0..height {
        if !go_on() {
            return Ok(None);
        }
        for column in 0..width {
            let at = [column, row].map(f64::from);
            let ray = view.camera.ray(view.size, at)?;
            let start = grid.to_voxel(ray.origin);
            let by = grid.voxels_along(ray.direction);
            // Parallel rays begin beside the focus, in the middle of the volume.
            let near = match view.camera.projection.eye() {
                Some(_) => 0.0,
                None => f64::NEG_INFINITY,
            };
            let mut part = [near, f64::INFINITY];
            for i in 0..3 {
                let ends = [-0.5, voxels.dims[i] as f64 - 0.5];
                part = clip(start[i], by[i], ends, part);
            }
            for (across, center) in rows.iter().flatten() {
                let from: Vec3 = std::array::from_fn(|i| ray.origin[i] - center[i]);
                let speed = dot(*across, ray.direction);
                part = clip(dot(*across, from), speed, [-1.0, 1.0], part);
            }
            let long = part[1] - part[0];
            let count = match long.is_finite() && long > 0.0 {
                true => (long / gap).ceil().max(1.0) as usize,
                false => 0,
            };
            let gap = long / count.max(1) as f64;
            let places = (0..count).map(|j| {
                let t = part[0] + (j as f64 + 0.5) * gap;
                std::array::from_fn(|i| start[i] + t * by[i])
            });
            let places = places.filter(|v| !voxels.is_hidden(*v));
            match (&caster, how) {
                (Some(caster), _) => {
                    colours.push(caster.colour(&voxels, places, ray.direction, gap));
                }
                (None, How::Projection(mode, looks)) => {
                    let found = projected(places.map(|v| voxels.at(v)), *mode);
                    // Black, whatever the window.
                    let white = looks.base.invert ^ looks.base_inverted;
                    values.push(found.unwrap_or(if white { 1e30 } else { -1e30 }));
                }
                (None, How::Rendering(_)) => {}
            }
        }
    }
    if let How::Projection(_, looks) = how {
        colours = windowed(values, view.size, looks)?;
    }
    let bytes = colours.into_iter().flatten();
    let bytes = bytes.map(|c| (c * 255.0).round().clamp(0.0, 255.0) as u8);
    Ok(Some(bytes.collect()))
}

fn projected(values: impl Iterator<Item = f32>, mode: SlabMode) -> Option<f32> {
    match mode {
        SlabMode::Max => values.reduce(f32::max),
        SlabMode::Min => values.reduce(f32::min),
        SlabMode::Mean => {
            let (sum, count) = values.fold((0.0, 0), |(s, n), v| (s + f64::from(v), n + 1));
            (count > 0).then(|| (sum / f64::from(count)) as f32)
        }
    }
}

/// Values with the colours of the window.
fn windowed(values: Vec<f32>, size: [u32; 2], looks: &Looks) -> Result<Vec<[f64; 3]>, RenderError> {
    let frames = [Frame {
        width: size[0],
        height: size[1],
        pixels: Pixels::Gray(values.into()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    }];
    let tables = looks.tables(|i, opacity| -> Clut { CLUTS[i].table(opacity) });
    let clut = |i: usize, opacity: Opacity| tables.get(i, opacity);
    let shown = display(&frames, size, size.map(f64::from), looks, clut);
    let shown = shown.ok_or(RenderError::Empty([0; 3]))?;
    reference::render(&shown, size)
}

/// What a volume rendering needs for every ray.
struct Caster<'a> {
    look: &'a VolumeLook,
    /// Colour, and the opacity of 1 mm.
    table: Vec<[f64; 4]>,
    first: f64,
    scale: f64,
    /// Voxels along each direction of the patient.
    ways: [Vec3; 3],
    steep: f64,
}

impl<'a> Caster<'a> {
    fn new(look: &'a VolumeLook, grid: &Grid, [min, max]: [f32; 2], side: f64) -> Self {
        let points = look.transfer.points();
        let end = |p: Option<&viewer_render::TransferPoint>| p.map_or(0.0, |p| p.value.into());
        let (first, last): (f64, f64) = (end(points.first()), end(points.last()));
        let range = (last - first).max((first.abs() * 1e-6).max(1e-6));
        let part = |i: usize| first + range * i as f64 / (TABLE - 1) as f64;
        // As in `viewer-render`: from here on a change is a surface.
        let steep = (f64::from(max) - f64::from(min)) * 1e-3;
        Self {
            look,
            table: (0..TABLE).map(|i| look.transfer.at(part(i))).collect(),
            first,
            scale: (TABLE - 1) as f64 / range,
            ways: std::array::from_fn(|i| {
                grid.voxels_along(std::array::from_fn(|k| if i == k { 1.0 } else { 0.0 }))
            }),
            steep: steep.max(1e-30) / side,
        }
    }

    fn colour(
        &self,
        voxels: &Voxels,
        places: impl Iterator<Item = Vec3>,
        direction: Vec3,
        gap: f64,
    ) -> [f64; 3] {
        let (mut color, mut clear) = ([0.0; 3], 1.0);
        for v in places {
            let at = (f64::from(voxels.at(v)) - self.first) * self.scale;
            let [r, g, b, opacity] = self.table[at.clamp(0.0, (TABLE - 1) as f64) as usize];
            if opacity <= 0.0 {
                continue;
            }
            let lit = self.lit([r, g, b], voxels, v, direction);
            let opaque = match opacity < 1.0 {
                true => 1.0 - (1.0 - opacity).powf(gap),
                false => 1.0,
            };
            for (sum, c) in color.iter_mut().zip(lit) {
                *sum += clear * opaque * c;
            }
            clear *= 1.0 - opaque;
            if clear < 4e-3 {
                break;
            }
        }
        let back = self.look.background;
        std::array::from_fn(|i| color[i] + clear * f64::from(back[i]))
    }

    /// With a light at the viewer.
    fn lit(&self, color: Vec3, voxels: &Voxels, v: Vec3, direction: Vec3) -> Vec3 {
        let Some(light) = self.look.shading else {
            return color;
        };
        let change: Vec3 = std::array::from_fn(|axis| {
            let beside = |by: f64| {
                let there = std::array::from_fn(|i| v[i] + if i == axis { by } else { 0.0 });
                f64::from(voxels.at(there))
            };
            beside(1.0) - beside(-1.0)
        });
        let slope: Vec3 = self.ways.map(|way| dot(way, change));
        let size = dot(slope, slope).sqrt();
        if size == 0.0 {
            return color;
        }
        let facing = (dot(slope, direction) / size).abs().min(1.0);
        let there = (size / self.steep).min(1.0);
        let [ambient, diffuse, specular, power] =
            [light.ambient, light.diffuse, light.specular, light.power].map(f64::from);
        let shine = specular * facing.max(1e-6).powf(power);
        color.map(|c| {
            let lit = (c * (ambient + diffuse * facing) + shine).min(1.0);
            c + (lit - c) * there
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpr::look::Look;
    use viewer_render::{Projection, TransferFunction, TransferPoint, ViewFrom};
    use viewer_types::{PlaneGeometry, Window};

    const N: usize = 40;

    /// 40 mm of air with a ball of bone 10 mm to the left of the patient and 10 mm to the head.
    fn ball() -> Volume {
        let far = |x: usize, y: usize, z: usize| {
            let by = [x as f64 - 29.5, y as f64 - 19.5, z as f64 - 29.5];
            dot(by, by).sqrt()
        };
        let voxel = |i: usize| match far(i % N, i / N % N, i / N / N) < 6.0 {
            true => 700.0,
            false => -1000.0,
        };
        Volume {
            dims: [N as u32; 3],
            voxels: (0..N * N * N).map(voxel).collect(),
            first_slice: PlaneGeometry {
                origin: [-19.5; 3],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: 1.0,
                row_spacing: 1.0,
            },
            slice_step: [0.0, 0.0, 1.0],
        }
    }

    fn red() -> How {
        let point = |value, opacity| TransferPoint {
            value,
            color: [1.0, 0.0, 0.0],
            opacity,
        };
        How::Rendering(VolumeLook {
            transfer: TransferFunction::new(vec![point(0.0, 0.0), point(100.0, 1.0)]).unwrap(),
            shading: None,
            background: [0.0, 0.0, 1.0],
        })
    }

    fn view(from: ViewFrom, projection: Projection) -> Seen {
        let [direction, up] = from.axes();
        Seen {
            camera: Camera {
                focus: [0.0; 3],
                direction,
                up,
                field: [40.0; 2],
                projection,
            },
            size: [40; 2],
            crop: None,
        }
    }

    fn made(volume: &Volume, view: &Seen, how: &How, mask: Option<&[u64]>) -> Vec<u8> {
        let grid = Grid::of(volume).unwrap();
        let range = [-1000.0, 700.0];
        let rgb = render(volume, (&grid, range), view, how, mask, &|| true);
        rgb.unwrap().unwrap()
    }

    fn at(rgb: &[u8], x: usize, y: usize) -> [u8; 3] {
        let i = 3 * (y * 40 + x);
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    }

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    /// A pixel is a millimetre, and the middle of the ball is 10 of them from that of the picture.
    #[test]
    fn it_is_seen_from_where_the_camera_is() {
        let volume = ball();
        let eye = Projection::Perspective { distance: 1000.0 };
        for projection in [Projection::Orthographic, eye] {
            // From the front the left of the patient is at the right, and from behind at the left.
            for (from, x) in [(ViewFrom::Anterior, 29), (ViewFrom::Posterior, 10)] {
                let rgb = made(&volume, &view(from, projection), &red(), None);
                assert_eq!(at(&rgb, x, 10), RED);
                assert_eq!(at(&rgb, 39 - x, 10), BLUE);
                assert_eq!(at(&rgb, x, 29), BLUE);
            }
        }
        // An eye behind the ball does not see it: it looks to the feet from 5 mm below.
        let mut inside = view(ViewFrom::Head, Projection::Perspective { distance: 10.0 });
        inside.camera.focus = [9.5, 0.0, -15.0];
        let rgb = made(&volume, &inside, &red(), None);
        assert!(rgb.as_chunks::<3>().0.iter().all(|p| *p == BLUE));
        inside.camera.focus[2] = 20.0;
        let rgb = made(&volume, &inside, &red(), None);
        assert_eq!(at(&rgb, 20, 20), RED);
    }

    #[test]
    fn what_is_hidden_is_not_in_it() {
        let volume = ball();
        let mut view = view(ViewFrom::Anterior, Projection::Orthographic);
        // Only the right half of the patient.
        view.crop = Some(CropBox {
            center: [-10.0, 0.0, 0.0],
            half_axes: [[10.0, 0.0, 0.0], [0.0, 20.0, 0.0], [0.0, 0.0, 20.0]],
        });
        let rgb = made(&volume, &view, &red(), None);
        assert!(rgb.as_chunks::<3>().0.iter().all(|p| *p == BLUE));
        view.crop = None;
        // One word for each row of 40 voxels. The upper slices of the ball are cut away.
        let mask: Vec<u64> = (0..N * N)
            .map(|row| if row / N >= 30 { 0 } else { u64::MAX })
            .collect();
        let rgb = made(&volume, &view, &red(), Some(&mask));
        assert_eq!(at(&rgb, 29, 12), RED);
        assert_eq!(at(&rgb, 29, 7), BLUE);
    }

    #[test]
    fn projections_have_the_colours_of_the_window() {
        let volume = ball();
        let view = view(ViewFrom::Anterior, Projection::Orthographic);
        let with = |mode, invert| {
            let base = Look {
                window: Window {
                    center: -150.0,
                    width: 1700.0,
                },
                invert,
                ..Look::default()
            };
            How::Projection(
                mode,
                Box::new(Looks {
                    base,
                    base_inverted: false,
                    over: None,
                }),
            )
        };
        let rgb = made(&volume, &view, &with(SlabMode::Max, false), None);
        assert_eq!([at(&rgb, 29, 10), at(&rgb, 10, 10)], [[255; 3], [0; 3]]);
        let rgb = made(&volume, &view, &with(SlabMode::Max, true), None);
        assert_eq!([at(&rgb, 29, 10), at(&rgb, 10, 10)], [[0; 3], [255; 3]]);
        let rgb = made(&volume, &view, &with(SlabMode::Min, false), None);
        assert_eq!(at(&rgb, 29, 10), [0; 3]);
        // 12 of 40 mm are bone.
        let rgb = made(&volume, &view, &with(SlabMode::Mean, false), None);
        let mean = at(&rgb, 29, 10)[0];
        assert!((70..85).contains(&mean), "{mean}");
    }

    #[test]
    fn nobody_waits_for_a_picture_that_is_not_wanted() {
        let volume = ball();
        let grid = Grid::of(&volume).unwrap();
        let view = view(ViewFrom::Anterior, Projection::Orthographic);
        let rows = std::cell::Cell::new(0);
        let stop = || {
            rows.set(rows.get() + 1);
            rows.get() < 5
        };
        let made = render(&volume, (&grid, [0.0, 1.0]), &view, &red(), None, &stop);
        assert!(made.unwrap().is_none() && rows.get() == 5);
    }
}
