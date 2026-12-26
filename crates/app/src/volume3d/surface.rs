//! A surface of the volume as triangles, and its file for other programs. All work is done by
//! `viewer-surface` on a thread. It is made from all voxels that are not hidden or cropped,
//! whatever the resolution of the picture.

use super::cuts::amount;
use super::save::with_extension;
use super::scene::Scene;
use crate::mpr::look::Unit;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use viewer_mpr::SeriesVolume;
use viewer_surface::{
    Axes, Control, Error, Format, Keep, Mesh, Options, Reduction, Side, Smoothing, Stats, extract,
};

/// Which connected parts stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parts {
    All,
    Largest,
    /// Of a millilitre and more.
    Large,
}

impl Parts {
    pub const ALL: [(Self, &str); 3] = [
        (Self::All, "All parts"),
        (Self::Largest, "The largest part"),
        (Self::Large, "Parts from 1 ml on"),
    ];
}

/// How a surface is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct How {
    /// Voxels from this value on are inside.
    pub value: f64,
    pub parts: Parts,
    pub smooth: bool,
    /// Fewer triangles, as far as the surface stays within so many mm.
    pub reduce: Option<f64>,
}

/// What a surface was made from. When any of it changes, the surface is of the past.
#[derive(Clone, Debug, PartialEq)]
pub struct Of {
    pub how: How,
    /// Columns, rows and slices that the crop box leaves.
    region: Option<[Range<u32>; 3]>,
    /// Of what is hidden.
    cuts: Option<u64>,
    phase: Option<usize>,
}

struct Input {
    volume: Arc<SeriesVolume>,
    of: Of,
    /// One bit for each voxel that is shown, as `viewer-volume-edit` has them.
    shown: Option<Vec<u64>>,
}

pub struct Made {
    pub mesh: Arc<Mesh>,
    pub of: Of,
    pub stats: Stats,
    /// Width, depth and height along the patient axes, mm.
    pub size: [f64; 3],
    /// Parts were hidden or cropped away.
    pub part: bool,
    pub removed: usize,
    /// How far reduction has moved it, mm.
    pub error: Option<f64>,
}

impl Made {
    pub fn is_exact(&self) -> bool {
        !self.of.how.smooth && self.of.how.reduce.is_none()
    }

    /// Bytes of a file. That of OBJ is text, so only about.
    pub fn bytes(&self, format: Format) -> u64 {
        let (triangles, vertices) = (self.stats.triangles as u64, self.stats.vertices as u64);
        match format {
            Format::Obj => vertices * 32 + triangles * 23,
            _ => 84 + 50 * triangles,
        }
    }

    /// For the panel, a line each.
    pub fn lines(&self, unit: &Unit) -> Vec<String> {
        let [x, y, z] = self.size;
        let mut lines = vec![
            format!("From {:.1} {}", self.of.how.value * unit.factor, unit.name),
            format!("{} triangles", self.stats.triangles),
            format!("{x:.1} x {y:.1} x {z:.1} mm"),
        ];
        lines.push(match self.stats.volume_mm3 {
            Some(mm3) => format!("Encloses {}", amount(mm3 / 1000.0)),
            None => "Not closed, so without a volume".into(),
        });
        if self.removed > 0 {
            lines.push(format!("{} smaller parts left out", self.removed));
        }
        if self.part {
            lines.push("Without what is hidden or cropped".into());
        }
        lines
    }

    pub fn warning(&self) -> String {
        let mut text = String::from(match (self.of.how.smooth, self.error.is_some()) {
            (false, false) => "Its size depends on the chosen value.",
            (true, false) => "Smoothed: not true to measure.",
            (false, true) => "Reduced: not true to measure.",
            (true, true) => "Smoothed and reduced: not true to measure.",
        });
        if let Some(mm) = self.error {
            text += &format!(" Reducing has moved it by up to {mm:.2} mm.");
        }
        text
    }
}

enum Done {
    Made(Box<Made>),
    Saved,
    /// No file was chosen.
    Nothing,
    Refused(String),
}

struct Job {
    stop: Arc<AtomicBool>,
    percent: Arc<AtomicU32>,
    result: Receiver<Result<Done, Error>>,
    name: &'static str,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Surface {
    pub made: Option<Made>,
    job: Option<Job>,
    pub said: Option<Result<String, String>>,
}

impl Surface {
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn progress(&self) -> Option<(&'static str, f32)> {
        let job = self.job.as_ref()?;
        Some((job.name, job.percent.load(Ordering::Relaxed) as f32 / 100.0))
    }

    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Before each frame.
    pub fn logic(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Error::OutOfMemory),
        };
        self.job = None;
        self.said = match result {
            Ok(Done::Made(made)) => {
                self.made = Some(*made);
                None
            }
            Ok(Done::Nothing) => None,
            Ok(Done::Refused(why)) => Some(Err(format!("The surface is not saved: {why}."))),
            Ok(Done::Saved) => Some(Ok("The surface is saved.".into())),
            Err(Error::Cancelled) => Some(Ok("Stopped.".into())),
            Err(e) => Some(Err(explain(&e))),
        };
    }

    fn start(
        &mut self,
        name: &'static str,
        wake: Arc<dyn Fn() + Send + Sync>,
        work: impl FnOnce(&Control) -> Result<Done, Error> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.said = None;
        let (sender, result) = channel();
        let (stop, percent) = (Arc::<AtomicBool>::default(), Arc::<AtomicU32>::default());
        let (ours, done) = (Arc::clone(&stop), Arc::clone(&percent));
        // Without a thread the sender is dropped, which is an answer too.
        let _ = std::thread::Builder::new()
            .name("3d-surface".into())
            .spawn(move || {
                let progress = |part: f32| {
                    let now = (part * 100.0) as u32;
                    if done.swap(now, Ordering::Relaxed) != now {
                        wake();
                    }
                };
                let control = Control {
                    cancel: Some(&ours),
                    progress: Some(&progress),
                };
                let result = catch_unwind(AssertUnwindSafe(|| work(&control)));
                let _ = sender.send(result.unwrap_or(Err(Error::InvalidMesh)));
                wake();
            });
        self.job = Some(Job {
            stop,
            percent,
            result,
            name,
        });
    }

    /// Asks for a file and writes the surface into it, in mm and in patient coordinates.
    pub fn save(&mut self, format: Format, wake: Arc<dyn Fn() + Send + Sync>) {
        let Some(made) = &self.made else {
            return;
        };
        let (name, ending) = match format {
            Format::Obj => ("OBJ, unit mm", "obj"),
            _ => ("STL, unit mm", "stl"),
        };
        // Made on this thread, as macOS demands, and awaited on another one. A name with the
        // unit, because many programs do not show what an STL file says about it.
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save the surface")
            .add_filter(name, &[ending])
            .set_file_name(format!("surface-mm.{ending}"))
            .save_file();
        let dialog: Pin<Box<dyn Future<Output = _> + Send>> = Box::pin(dialog);
        let mesh = Arc::clone(&made.mesh);
        self.start("Saving the surface", wake, move |control| {
            let Some(file) = pollster::block_on(dialog) else {
                return Ok(Done::Nothing);
            };
            match with_extension(file.path(), ending) {
                Ok(path) => mesh.export(&path, format, Axes::Lps, control)?,
                Err(why) => return Ok(Done::Refused(why)),
            }
            Ok(Done::Saved)
        });
    }
}

fn explain(e: &Error) -> String {
    match e {
        Error::MemoryLimit { .. } => format!(
            "This surface has {e}. Another value, a smaller crop box or hiding parts makes it \
             smaller."
        ),
        Error::Empty => "Nothing has such values.".into(),
        e => {
            let text = e.to_string();
            let (first, rest) = text.split_at(1);
            format!("{}{rest}.", first.to_uppercase())
        }
    }
}

impl Scene {
    fn surface_of(&self) -> Of {
        let shown = self.cuts.edit().filter(|e| e.hidden_voxels() > 0);
        Of {
            how: self.how,
            region: self.crop.hides().then(|| self.crop.voxels(self.dims())),
            cuts: shown.map(|e| e.revision()),
            phase: self.phases.as_ref().map(|p| p.shown()),
        }
    }

    /// Takes the surface away when it is not that of what is shown now any more, or somebody
    /// could save another one than the numbers beside it say.
    pub fn check_surface(&mut self) {
        if self.surface.is_busy() || self.cuts.is_busy() {
            return;
        }
        let now = self.surface_of();
        if self.surface.made.as_ref().is_some_and(|m| m.of != now) {
            self.surface.made = None;
            self.surface.said = Some(Ok("Something has changed: make the surface again.".into()));
        }
    }

    /// Begins to make the surface of what is shown now.
    pub fn make_surface(&mut self) {
        // While a thread changes the cuts it is not known what is hidden.
        if self.cuts.is_busy() {
            return;
        }
        let shown = self.cuts.edit().filter(|e| e.hidden_voxels() > 0);
        let input = Input {
            volume: Arc::clone(&self.volume),
            of: self.surface_of(),
            shown: shown.map(|e| e.bits().to_vec()),
        };
        let wake = Arc::clone(&self.wake);
        self.surface.made = None;
        self.surface
            .start("Making the surface", wake, move |control| {
                make(input, control).map(|m| Done::Made(Box::new(m)))
            });
    }
}

/// A part of the whole work.
fn part<R>(control: &Control, from: f32, to: f32, work: impl FnOnce(&Control) -> R) -> R {
    let progress = |p: f32| {
        if let Some(report) = control.progress {
            report(from + (to - from) * p);
        }
    };
    work(&Control {
        cancel: control.cancel,
        progress: Some(&progress),
    })
}

fn make(input: Input, control: &Control) -> Result<Made, Error> {
    let volume = input.volume.volume();
    let how = input.of.how;
    let part_only = input.of.region.is_some() || input.shown.is_some();
    let mask = input.shown.map(|bits| bytes(&bits, volume.dims));
    let mut mesh = part(control, 0.0, 0.5, |c| {
        let options = Options {
            region: input.of.region.clone(),
            mask: mask.as_deref(),
            ..Options::new(how.value as f32, Side::Above)
        };
        extract(volume, &options, c)
    })?;
    drop(mask);
    if mesh.triangles.is_empty() {
        return Err(Error::Empty);
    }
    let keep = match how.parts {
        Parts::All => None,
        Parts::Largest => Some(Keep::Largest(1)),
        Parts::Large => Some(Keep::MinVolume(1000.0)),
    };
    let removed = match keep {
        Some(keep) => mesh.keep_parts(keep)?.removed,
        None => 0,
    };
    if mesh.triangles.is_empty() {
        return Err(Error::Empty);
    }
    if how.smooth {
        part(control, 0.5, 0.65, |c| mesh.smooth(Smoothing::default(), c))?;
    }
    let mut error = None;
    if let Some(mm) = how.reduce {
        let how = Reduction {
            max_error_mm: Some(mm),
            ..Default::default()
        };
        error = Some(part(control, 0.65, 0.95, |c| mesh.reduce(&how, c))?.error_mm);
    }
    let stats = mesh.stats()?;
    let [low, high] = mesh.bounds().ok_or(Error::Empty)?;
    Ok(Made {
        size: std::array::from_fn(|i| f64::from(high[i]) - f64::from(low[i])),
        mesh: Arc::new(mesh),
        of: input.of,
        stats,
        part: part_only,
        removed,
        error,
    })
}

/// One byte for each voxel, from one bit. Every row begins with a new word.
fn bytes(bits: &[u64], dims: [u32; 3]) -> Vec<u8> {
    let width = dims[0] as usize;
    let mut out = Vec::with_capacity(bits.len() * 64);
    for row in bits.chunks_exact(width.div_ceil(64).max(1)) {
        out.extend((0..width).map(|x| (row[x / 64] >> (x % 64)) as u8 & 1));
    }
    out
}
