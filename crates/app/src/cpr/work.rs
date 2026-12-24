//! Work on other threads: the values of curved pictures, and the search for a vessel.

use crate::mpr::gpu::{Gfx, next_number, plain_frame};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use viewer_cpr::{
    Centreline, CentrelineError, CentrelineOptions, ComputeError, CurvedSlab, CurvedView, Path,
    Straightened, StraightenedOptions, Stretched, StretchedOptions, ViewError, compute,
    find_centreline,
};
use viewer_mpr::{SeriesVolume, slab_samples};
use viewer_render::{GpuImage, RenderError, UploadOptions};
use viewer_types::Vec3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Straightened,
    Stretched,
}

/// How the tissue around the path is shown, apart from the size of the pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub kind: Kind,
    /// About the path, radians.
    pub turn: f64,
    /// Of the straightened view. In the stretched one half of it is on each side of the path.
    pub width_mm: f64,
    pub slab: CurvedSlab,
}

#[derive(Clone, Debug)]
pub enum Geometry {
    Straightened(Straightened),
    Stretched(Stretched),
}

impl Geometry {
    pub fn new(path: &Arc<Path>, shape: &Shape, pixel_mm: f64) -> Result<Self, ViewError> {
        let path = Arc::clone(path);
        Ok(match shape.kind {
            Kind::Straightened => Self::Straightened(Straightened::new(
                path,
                StraightenedOptions {
                    pixel_mm,
                    width_mm: shape.width_mm,
                    turn: shape.turn,
                    slab: shape.slab,
                },
            )?),
            Kind::Stretched => Self::Stretched(Stretched::new(
                Arc::clone(&path),
                StretchedOptions {
                    pixel_mm,
                    direction: path.projection_direction(shape.turn),
                    margin_mm: shape.width_mm / 2.0,
                    slab: shape.slab,
                },
            )?),
        })
    }

    pub fn view(&self) -> &dyn CurvedView {
        match self {
            Self::Straightened(v) => v,
            Self::Stretched(v) => v,
        }
    }

    pub fn path(&self) -> &Arc<Path> {
        match self {
            Self::Straightened(v) => v.path(),
            Self::Stretched(v) => v.path(),
        }
    }

    fn draft(&self) -> Self {
        match self {
            Self::Straightened(v) => Self::Straightened(v.draft()),
            Self::Stretched(v) => Self::Stretched(v.draft()),
        }
    }

    /// Of [`Self::view`] with the pixels of the picture.
    pub fn sheet(&self) -> Sheet {
        let view = self.view();
        let pixel = view.mm_per_pixel();
        Sheet {
            size: view.size(),
            pixel,
            top: -view.pixel_at(0.0)[1] * pixel,
        }
    }
}

/// Where the pixels of a picture are on the flat sheet that it shows. Places on the sheet are in
/// millimetres and do not depend on the size of the pixels: to the right from the middle, and
/// down from the start of the path, or of its shadow in a stretched view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    pub size: [u32; 2],
    pub pixel: f64,
    /// Row 0.
    top: f64,
}

impl Sheet {
    fn middle(&self) -> f64 {
        (f64::from(self.size[0]) - 1.0) / 2.0
    }

    pub fn place(&self, pixel: [f64; 2]) -> [f64; 2] {
        [
            (pixel[0] - self.middle()) * self.pixel,
            pixel[1] * self.pixel + self.top,
        ]
    }

    pub fn pixel_of(&self, place: [f64; 2]) -> [f64; 2] {
        [
            place[0] / self.pixel + self.middle(),
            (place[1] - self.top) / self.pixel,
        ]
    }

    /// The nearest pixel in the picture.
    pub fn nearest(&self, place: [f64; 2]) -> [f64; 2] {
        self.held(self.pixel_of(place))
    }

    pub fn held(&self, pixel: [f64; 2]) -> [f64; 2] {
        std::array::from_fn(|i| pixel[i].clamp(0.0, f64::from(self.size[i]) - 1.0))
    }
}

/// A picture to be computed.
#[derive(Clone)]
pub struct Order {
    pub path: Arc<Path>,
    pub volume: Arc<SeriesVolume>,
    pub shape: Shape,
    pub pixel_mm: f64,
}

impl PartialEq for Order {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.path, &other.path)
            && Arc::ptr_eq(&self.volume, &other.volume)
            && self.shape == other.shape
            && self.pixel_mm == other.pixel_mm
    }
}

impl Order {
    /// The same tissue in the same kind of view, perhaps along another path.
    pub fn is_like(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.volume, &other.volume) && self.shape.kind == other.shape.kind
    }
}

/// Samples of a picture that is computed at once, without a draft before it. A slow processor
/// needs about 50 ms.
const CHEAP: u64 = 1 << 20;

impl Order {
    /// Whether a draft is worth its while.
    pub fn is_costly(&self, size: [u32; 2]) -> bool {
        let grid = self.volume.grid();
        let through = slab_samples(grid, [0.0, 0.0, 1.0], self.shape.slab.thickness);
        u64::from(size[0]) * u64::from(size[1]) * u64::from(through) > CHEAP
    }
}

/// A part of a picture: its columns and rows, between the edges of pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub columns: [f64; 2],
    pub rows: [f64; 2],
}

/// A picture of the tissue around a path. Everything drawn over it has to come from its own
/// geometry, which can be a little older than the path on screen.
pub struct Made {
    pub order: Order,
    pub draft: bool,
    pub geometry: Geometry,
    pub sheet: Sheet,
    /// Row by row.
    pub values: Vec<f32>,
    /// Where the volume does not reach.
    pub outside: Vec<Part>,
    /// Of all pixels, 0 to 1.
    pub share_outside: f64,
    /// Beyond the centre of a bend. The tissue there is repeated the wrong way round.
    pub folded: Vec<Part>,
    pub image: Option<GpuImage>,
    /// Pictures cannot be compared, so each gets a number.
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    Cancelled,
    /// The view cannot be made, or not computed.
    Refused(String),
    Gpu(RenderError),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Refused(why) => f.write_str(why),
            Self::Gpu(e) => e.fmt(f),
        }
    }
}

/// Rows of parts that are drawn one by one. More are drawn in groups.
const FINEST: u32 = 2048;

fn outside(size: [u32; 2], is_inside: impl Fn(u32, u32) -> bool) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    // Those of the row before, which may go on.
    let mut open: Vec<usize> = Vec::new();
    for row in 0..size[1] {
        let mut now = Vec::new();
        let mut column = 0;
        while column < size[0] {
            let from = column;
            let inside = is_inside(column, row);
            while column < size[0] && is_inside(column, row) == inside {
                column += 1;
            }
            if inside {
                continue;
            }
            let columns = [f64::from(from) - 0.5, f64::from(column) - 0.5];
            let bottom = f64::from(row) + 0.5;
            let same = open.iter().copied().find(|i| parts[*i].columns == columns);
            now.push(match same {
                Some(i) => {
                    parts[i].rows[1] = bottom;
                    i
                }
                None => {
                    let rows = [bottom - 1.0, bottom];
                    parts.push(Part { columns, rows });
                    parts.len() - 1
                }
            });
        }
        open = now;
    }
    parts
}

/// The folded part of every row, up to the column where the scale is zero.
fn folded(view: &Straightened) -> Vec<Part> {
    let [columns, rows] = view.size();
    let last = f64::from(columns) - 1.0;
    let group = rows.div_ceil(FINEST).max(1);
    let mut parts = Vec::new();
    for range in view.folded_rows() {
        for row in range.clone().step_by(group as usize) {
            let at = |column| view.scale_beside([column, f64::from(row)]);
            let (Some(left), Some(right)) = (at(0.0), at(last)) else {
                continue;
            };
            // It changes evenly along a row.
            let zero = if left == right {
                0.0
            } else {
                (last * left / (left - right)).clamp(-0.5, last + 0.5)
            };
            let columns = if left < right {
                [-0.5, zero]
            } else {
                [zero, last + 0.5]
            };
            let bottom = (row + group).min(range.end);
            let rows = [f64::from(row) - 0.5, f64::from(bottom) - 0.5];
            parts.push(Part { columns, rows });
        }
    }
    parts
}

pub fn make(
    order: &Order,
    draft: bool,
    gfx: Option<&Gfx>,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Made, Trouble> {
    let refused = |e: String| Trouble::Refused(e);
    let geometry = Geometry::new(&order.path, &order.shape, order.pixel_mm);
    let mut geometry = geometry.map_err(|e| refused(e.to_string()))?;
    if draft {
        geometry = geometry.draft();
    }
    let volume = order.volume.volume();
    let without = order.volume.range()[0];
    let failed = |e| match e {
        ComputeError::Cancelled => Trouble::Cancelled,
        e => Trouble::Refused(e.to_string()),
    };
    // Both arms do the same with another type.
    macro_rules! picture {
        ($view:expr) => {{
            let made = compute($view, volume, without, cancelled).map_err(failed)?;
            let size = made.view().size();
            let parts = if made.pixels_outside() > 0 {
                outside(size, |c, r| made.value(c, r).is_some())
            } else {
                Vec::new()
            };
            (made.values().to_vec(), made.pixels_outside(), parts)
        }};
    }
    let (values, count, outside) = match &geometry {
        Geometry::Straightened(v) => picture!(v),
        Geometry::Stretched(v) => picture!(v),
    };
    let sheet = geometry.sheet();
    let image = match gfx {
        Some(gfx) => {
            let frame = plain_frame(sheet.size, values.clone());
            let options = UploadOptions::default();
            let image = GpuImage::upload(&gfx.device, &gfx.queue, &frame, options);
            Some(image.map_err(Trouble::Gpu)?)
        }
        None => None,
    };
    if cancelled() {
        return Err(Trouble::Cancelled);
    }
    Ok(Made {
        order: order.clone(),
        draft,
        share_outside: count as f64 / values.len().max(1) as f64,
        folded: match &geometry {
            Geometry::Straightened(v) => folded(v),
            Geometry::Stretched(_) => Vec::new(),
        },
        geometry,
        sheet,
        values,
        outside,
        image,
        number: next_number(),
    })
}

/// Dropping it ends the work soon, and nobody hears of its result.
pub struct Job<T> {
    stop: Arc<AtomicBool>,
    result: Receiver<T>,
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl<T: Send + 'static> Job<T> {
    fn start(
        name: &str,
        wake: impl Fn() + Send + 'static,
        on_panic: T,
        work: impl FnOnce(&AtomicBool) -> T + Send + 'static,
    ) -> Result<Self, String> {
        let (sender, result) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let told = Arc::clone(&stop);
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let done = catch_unwind(AssertUnwindSafe(|| work(&told))).unwrap_or(on_panic);
                let _ = sender.send(done);
                if !told.load(Ordering::Relaxed) {
                    wake();
                }
            })
            .map_err(|e| format!("could not start a thread: {}", e.kind()))?;
        Ok(Self { stop, result })
    }

    pub fn poll(&self) -> Option<T> {
        self.result.try_recv().ok()
    }
}

pub type Picture = Job<Result<Made, Trouble>>;

pub fn picture(
    order: Order,
    draft: bool,
    gfx: Option<Arc<Gfx>>,
    wake: impl Fn() + Send + 'static,
) -> Result<Picture, String> {
    let on_panic = Err(Trouble::Refused("the picture failed unexpectedly".into()));
    Job::start("cpr-picture", wake, on_panic, move |stop| {
        make(&order, draft, gfx.as_deref(), &|| {
            stop.load(Ordering::Relaxed)
        })
    })
}

/// Shared by a search and the window that waits for it.
#[derive(Default)]
struct Pause {
    paused: AtomicBool,
    /// How often the search has asked, which it does every few thousand voxels.
    asked: AtomicU64,
}

/// The search for a path through a vessel.
pub struct Search {
    job: Job<Result<Centreline, CentrelineError>>,
    pause: Arc<Pause>,
    /// Without the time in which it was paused.
    time: Mutex<(Duration, Option<Instant>)>,
}

impl Search {
    pub fn start(
        volume: Arc<SeriesVolume>,
        [from, to]: [Vec3; 2],
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let pause = Arc::<Pause>::default();
        let shared = Arc::clone(&pause);
        let on_panic = Err(CentrelineError::OutOfMemory);
        let job = Job::start("cpr-search", wake, on_panic, move |stop| {
            let options = CentrelineOptions::default();
            find_centreline(volume.volume(), from, to, &options, &|| {
                shared.asked.fetch_add(1, Ordering::Relaxed);
                while shared.paused.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                stop.load(Ordering::Relaxed)
            })
        })?;
        Ok(Self {
            job,
            pause,
            time: Mutex::new((Duration::ZERO, Some(Instant::now()))),
        })
    }

    pub fn poll(&self) -> Option<Result<Centreline, CentrelineError>> {
        self.job.poll()
    }

    /// While its tab is hidden it takes no time of the processor.
    pub fn pause(&self, paused: bool) {
        if self.pause.paused.swap(paused, Ordering::Relaxed) == paused {
            return;
        }
        let mut time = crate::tasks::lock(&self.time);
        match (paused, time.1) {
            (true, Some(since)) => *time = (time.0 + since.elapsed(), None),
            (false, None) => time.1 = Some(Instant::now()),
            _ => {}
        }
    }

    #[cfg(test)]
    pub fn asked(&self) -> u64 {
        self.pause.asked.load(Ordering::Relaxed)
    }

    pub fn seconds(&self) -> f64 {
        let time = crate::tasks::lock(&self.time);
        (time.0 + time.1.map_or(Duration::ZERO, |t| t.elapsed())).as_secs_f64()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_cover_what_is_outside() {
        let picture = ["..##", "..##", "#..#", "####", "...."];
        let inside = |c: u32, r: u32| picture[r as usize].as_bytes()[c as usize] == b'.';
        let parts = outside([4, 5], inside);
        for (r, row) in picture.iter().enumerate() {
            for (c, mark) in row.bytes().enumerate() {
                let (c, r) = (c as f64, r as f64);
                let holds = |p: &&Part| {
                    p.columns[0] < c && c < p.columns[1] && p.rows[0] < r && r < p.rows[1]
                };
                let count = parts.iter().filter(holds).count();
                assert_eq!(count, usize::from(mark == b'#'), "{c} {r}");
            }
        }
        // The first two rows are one part.
        assert_eq!(parts.len(), 4);
    }

    /// A half circle with a radius of 20 mm bends its inner side 20 mm beside the path.
    #[test]
    fn folds_begin_at_the_centre_of_the_bend() {
        let points: Vec<Vec3> = (0..=18)
            .map(|i| f64::from(i) * 10f64.to_radians())
            .map(|a| [20.0 * a.cos(), 20.0 * a.sin(), 0.0])
            .collect();
        let path = Arc::new(Path::new(&points, Some([1.0, 0.0, 0.0])).unwrap());
        let shape = Shape {
            kind: Kind::Straightened,
            turn: 0.0,
            width_mm: 60.0,
            slab: CurvedSlab::default(),
        };
        let geometry = Geometry::new(&path, &shape, 0.5).unwrap();
        let Geometry::Straightened(view) = &geometry else {
            panic!("another view");
        };
        let sheet = geometry.sheet();
        let parts = folded(view);
        assert!(parts.len() > 100);
        // Near its ends the spline is a little straighter than the circle.
        let rows = f64::from(sheet.size[1]);
        for part in parts {
            if !(rows * 0.2..rows * 0.8).contains(&part.rows[0]) {
                continue;
            }
            // The normal points outwards, so the inner side is on the left.
            assert_eq!(part.columns[0], -0.5);
            let edge = sheet.place([part.columns[1], 0.0])[0];
            assert!((edge + 20.0).abs() < 0.3, "{edge}");
        }
    }
}
