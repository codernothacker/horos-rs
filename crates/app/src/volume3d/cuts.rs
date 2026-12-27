//! Hidden parts of the volume: scissor, bone removal, undo, and keeping them in a file.
//!
//! All work is done by [`VolumeEdit`] on a thread, which has it as long as that takes. The
//! picture gets its new mask only when that is complete: until then everything on the screen
//! belongs to the state before. An edit gets a mask of its own instead of a change in the one
//! that is there, because pictures that are being drawn in pieces still use that.

use super::gpu::Gfx;
use crate::settings::write_whole;
use std::io::Read;
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, OnceLock};
use viewer_mpr::SeriesVolume;
use viewer_render::{Camera, CropBox, GpuVolume, RenderError, VolumeMask};
use viewer_types::{Vec3, dot};
pub use viewer_volume_edit::Cut;
use viewer_volume_edit::grow::Criterion;
use viewer_volume_edit::{
    Action as Part, Change, Crop, EditError, PickOptions, Progress, Scissor, Stage, View,
    VolumeEdit,
};

/// The file for a new start is not larger than this.
const LARGEST_FILE: u64 = 64 << 20;
/// The view in which something was drawn or clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub camera: Camera,
    pub size: [u32; 2],
    pub crop: Option<CropBox>,
}

impl Seen {
    pub fn view(&self) -> Result<View, RenderError> {
        Ok(View {
            focus: self.camera.focus,
            axes: self.camera.axes()?,
            field: self.camera.field,
            size: self.size,
            // Nothing is drawn or clicked in the picture of one eye of a stereo pair.
            eye: self.camera.projection.eye().map(|e| e[0]),
        })
    }
}

fn crop(b: CropBox) -> Crop {
    Crop {
        center: b.center,
        half_axes: b.half_axes,
    }
}

/// What is connected to a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Connected {
    pub at: Vec3,
    /// Away from the viewer.
    pub ray: Vec3,
    /// The smallest value that belongs to it.
    pub low: f64,
    pub keep_only: bool,
    /// Leaves similar values in the margin that are not connected.
    pub spare_others: bool,
    pub crop: Option<CropBox>,
}

pub enum Action {
    Cut {
        seen: Seen,
        outline: Vec<[f64; 2]>,
        cut: Cut,
        /// Nothing behind this point.
        deepest: Option<Vec3>,
    },
    Connected(Connected),
    ShowAll,
    Undo,
    Redo,
    /// What could not be undone.
    Anyway(Change),
    Save(PathBuf),
    Load(PathBuf),
    /// Only the mask, for another volume on the GPU.
    Mask,
}

/// What is hidden now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    pub voxels: u64,
    pub ml: f64,
    pub undo: usize,
    pub redo: usize,
    revision: u64,
}

/// Of the file for a new start of the program.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Kept {
    #[default]
    Nothing,
    File,
    /// Why there is none.
    Lost(String),
}

struct Drawn {
    mask: VolumeMask,
    revision: u64,
    /// Of the volume on the GPU.
    number: u64,
}

struct Done {
    edit: Option<VolumeEdit>,
    /// What to tell the user, or what went wrong.
    text: Result<String, String>,
    ask: Option<Change>,
    mask: Option<Result<Drawn, RenderError>>,
    kept: Option<Kept>,
    found: Option<Vec3>,
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    percent: AtomicU32,
}

struct Job {
    control: Arc<Control>,
    done: Arc<OnceLock<()>>,
    result: Receiver<Done>,
    name: &'static str,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
    }
}

/// Where the mask goes. `None` in tests without a GPU, and until the volume is there.
#[derive(Clone)]
pub struct Target {
    pub gfx: Arc<Gfx>,
    pub volume: GpuVolume,
    pub number: u64,
    /// The series on top, which is not cut but needs its own shader beside a mask.
    pub top: Option<GpuVolume>,
}

#[derive(Default)]
pub struct Cuts {
    /// `None` until something is cut, and while a thread has it.
    edit: Option<VolumeEdit>,
    job: Option<Job>,
    pub state: State,
    drawn: Option<Drawn>,
    mask_error: Option<RenderError>,
    /// About the last action.
    pub said: Option<Result<String, String>>,
    /// The voxel that the last click on a connected part has found, until it is marked.
    pub found: Option<Vec3>,
    ask: Option<Change>,
    pub kept: Kept,
    /// For a new start of the program.
    file: Option<PathBuf>,
    /// Another file that they come from.
    pub from: Option<PathBuf>,
    /// The cuts of before the restart are not there yet, so there must be no picture.
    restoring: bool,
}

impl Cuts {
    pub fn new(file: Option<PathBuf>) -> Self {
        Self {
            file,
            ..Self::default()
        }
    }

    /// Brings back what [`Kept::File`] stands for.
    pub fn restore(&mut self, volume: &Arc<SeriesVolume>, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Some(file) = self.from.take().or_else(|| self.file.clone()) {
            self.restoring = true;
            self.start(Action::Load(file), volume, None, wake);
        }
    }

    pub fn hides(&self) -> bool {
        self.state.voxels > 0
    }

    /// Another one for each state of what is hidden.
    pub fn revision(&self) -> u64 {
        self.state.revision
    }

    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    /// What is being done, and how much of it, 0 to 1.
    pub fn progress(&self) -> Option<(&'static str, Option<f32>)> {
        let job = self.job.as_ref()?;
        let percent = job.control.percent.load(Ordering::Relaxed);
        Some((job.name, (percent > 0).then(|| percent as f32 / 100.0)))
    }

    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.control.stop.store(true, Ordering::Relaxed);
        }
    }

    /// The question whether to do what cannot be undone.
    pub fn asks(&self) -> bool {
        self.ask.is_some()
    }

    pub fn answer(&mut self, yes: bool) -> Option<Action> {
        let change = self.ask.take()?;
        yes.then_some(Action::Anyway(change))
    }

    pub fn mask_error(&self) -> Option<&RenderError> {
        self.mask_error.as_ref()
    }

    pub fn try_mask_again(&mut self) {
        self.mask_error = None;
    }

    /// One bit for each voxel that is shown. `None` when all are, and while a thread has them.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn edit(&self) -> Option<&VolumeEdit> {
        self.edit.as_ref()
    }

    /// The mask for a volume on the GPU with this number, and what tells it from others. An
    /// error means that there can be no picture now, as it would show what is hidden.
    pub fn mask(&self, number: u64) -> Result<Option<(VolumeMask, u64)>, ()> {
        if self.restoring || self.mask_error.is_some() {
            return Err(());
        }
        if !self.hides() {
            return Ok(None);
        }
        let current = |d: &&Drawn| d.revision == self.state.revision && d.number == number;
        let drawn = self.drawn.as_ref().filter(current).ok_or(())?;
        Ok(Some((drawn.mask.clone(), drawn.revision)))
    }

    /// Before each frame. Makes the mask again when there is another volume on the GPU.
    pub fn logic(
        &mut self,
        volume: &Arc<SeriesVolume>,
        target: Option<Target>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) {
        let ended = self.job.as_ref().is_some_and(|j| j.done.get().is_some());
        if ended && let Some(job) = self.job.take() {
            match job.result.try_recv() {
                Ok(done) => self.take(done),
                // It could not even begin, or came to an end that should not be possible.
                Err(_) => self.lost_edit(),
            }
        }
        let Some(target) = target.filter(|_| self.job.is_none() && self.hides()) else {
            return;
        };
        if self.mask(target.number).is_err() && self.mask_error.is_none() {
            self.start(Action::Mask, volume, Some(target), wake);
        }
    }

    fn take(&mut self, done: Done) {
        self.edit = done.edit;
        self.state = self.edit.as_ref().map_or(State::default(), |e| State {
            voxels: e.hidden_voxels(),
            ml: e.hidden_ml(),
            undo: e.undo_steps(),
            redo: e.redo_steps(),
            revision: e.revision(),
        });
        match done.mask {
            Some(Ok(drawn)) => self.drawn = Some(drawn),
            Some(Err(e)) => (self.drawn, self.mask_error) = (None, Some(e)),
            None if !self.hides() => self.drawn = None,
            None => {}
        }
        if let Some(kept) = done.kept {
            self.kept = kept;
        }
        self.ask = done.ask;
        self.found = done.found;
        match done.text {
            Ok(text) if text.is_empty() => {}
            // Whoever comes back after a restart has to know that nothing is hidden any more.
            Err(e) if self.restoring => {
                self.said = Some(Err(format!("{e} Everything is shown again.")));
            }
            text => self.said = Some(text),
        }
        self.restoring = false;
    }

    fn lost_edit(&mut self) {
        let text = "The cuts were lost by a mistake of the program. Everything is shown again.";
        *self = Self {
            said: Some(Err(text.into())),
            file: self.file.take(),
            ..Self::default()
        };
    }

    /// Begins an action, unless another one goes on.
    pub fn start(
        &mut self,
        action: Action,
        volume: &Arc<SeriesVolume>,
        target: Option<Target>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) {
        if self.job.is_some() {
            return;
        }
        self.ask = None;
        self.mask_error = None;
        if !matches!(action, Action::Mask) {
            self.said = None;
        }
        let name = match &action {
            Action::Cut { .. } => "Cutting",
            Action::Connected(_) => "Finding what is connected",
            Action::Save(_) => "Saving the cuts",
            Action::Load(_) => "Opening the cuts",
            _ => "Changing what is hidden",
        };
        let (control, over) = (Arc::<Control>::default(), Arc::<OnceLock<()>>::default());
        let (sender, result) = channel();
        let edit = self.edit.take();
        let work = Work {
            volume: Arc::clone(volume),
            target,
            file: self.file.clone(),
            control: Arc::clone(&control),
        };
        let ended = Arc::clone(&over);
        // Without a thread the sender is dropped, and with it the edit.
        let started = std::thread::Builder::new()
            .name("3d-cuts".into())
            .spawn(move || {
                let _ = sender.send(work.run(edit, action));
                let _ = ended.set(());
                wake();
            });
        if started.is_err() {
            let _ = over.set(());
        }
        self.job = Some(Job {
            control,
            done: over,
            result,
            name,
        });
    }
}

struct Work {
    volume: Arc<SeriesVolume>,
    target: Option<Target>,
    file: Option<PathBuf>,
    control: Arc<Control>,
}

impl Work {
    fn run(&self, edit: Option<VolumeEdit>, action: Action) -> Done {
        let mut done = Done {
            edit,
            text: Ok(String::new()),
            ask: None,
            mask: None,
            kept: None,
            found: None,
        };
        let before = done.edit.as_ref().map(VolumeEdit::revision);
        // Changes happen at the end of an action, so after a panic the edit is as it was.
        let acted = catch_unwind(AssertUnwindSafe(|| self.act(&mut done, action)));
        done.text = match acted {
            Ok(Ok(text)) => Ok(text),
            Ok(Err(EditError::Cancelled)) => Ok("Stopped. Nothing was changed.".into()),
            Ok(Err(e)) => Err(explain(&e)),
            Err(_) => Err("It failed unexpectedly. Nothing was changed.".into()),
        };
        let Some(edit) = &done.edit else {
            return done;
        };
        if let Some(target) = self.target.as_ref().filter(|_| edit.hidden_voxels() > 0) {
            done.mask = Some(
                catch_unwind(AssertUnwindSafe(|| draw(target, edit)))
                    .unwrap_or(Err(RenderError::Gpu("it failed unexpectedly".into()))),
            );
        }
        if before != Some(edit.revision()) {
            done.kept = self.keep(edit);
        }
        done
    }

    fn progress(&self, p: Progress) -> ControlFlow<()> {
        // How much is connected is not known before the end.
        let percent = match p.stage {
            Stage::Growing => 0,
            _ => p.done * 100 / p.total.max(1),
        };
        self.control
            .percent
            .store(percent as u32, Ordering::Relaxed);
        if self.control.stop.load(Ordering::Relaxed) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }

    fn act(&self, done: &mut Done, action: Action) -> Result<String, EditError> {
        let volume = self.volume.volume();
        let mut progress = |p| self.progress(p);
        if let Action::Load(path) = &action {
            let bytes = read(path, volume.dims)?;
            let limit = VolumeEdit::DEFAULT_UNDO_BYTES;
            let edit = VolumeEdit::load(volume, limit, &bytes, &mut progress)?;
            let ml = edit.hidden_ml();
            done.edit = Some(edit);
            return Ok(format!(
                "The saved cuts are back: {} are hidden.",
                amount(ml)
            ));
        }
        let edit = match &mut done.edit {
            Some(edit) => edit,
            none => none.insert(VolumeEdit::new(volume, VolumeEdit::DEFAULT_UNDO_BYTES)?),
        };
        let mut more = String::new();
        let change = match action {
            Action::Cut {
                seen,
                outline,
                cut,
                deepest,
            } => {
                let view = seen.view().map_err(|_| EditError::InvalidView)?;
                let scissor = Scissor {
                    view,
                    outline: &outline,
                    cut,
                    deepest: deepest.map(|p| view.depth_of(p)),
                    crop: seen.crop.map(crop),
                };
                edit.cut(&scissor, &mut progress)?
            }
            Action::Connected(what) => {
                let seed = seed(&self.volume, edit, &what).ok_or(EditError::Grow(
                    viewer_volume_edit::grow::GrowError::SeedNotIncluded,
                ))?;
                done.found = Some(self.volume.grid().to_patient(seed.map(f64::from)));
                let range = Criterion::Range {
                    low: what.low,
                    high: f64::INFINITY,
                };
                let mut options = PickOptions::new(range, what.crop.map(crop));
                options.spare_others = what.spare_others;
                if what.keep_only {
                    options.action = Part::KeepOnly;
                }
                let picked = edit.pick(volume, seed, &options, &mut progress)?;
                more = format!(" The connected part has {}.", amount(picked.ml));
                if picked.others > 0 {
                    more += if what.spare_others {
                        " Similar values beside it were left."
                    } else {
                        " Similar values right beside it, perhaps vessels, went with it."
                    };
                }
                picked.change
            }
            Action::ShowAll => edit.restore_all()?,
            Action::Undo => {
                edit.undo();
                return Ok(String::new());
            }
            Action::Redo => {
                edit.redo();
                return Ok(String::new());
            }
            Action::Anyway(change) => {
                edit.apply_without_undo(change)?;
                return Ok("Done. It cannot be undone.".into());
            }
            Action::Save(path) => {
                let bytes = edit.save(volume, &mut progress)?;
                return Ok(match write_whole(&path, &bytes) {
                    Ok(()) => "The cuts are saved.".into(),
                    Err(e) => format!("The cuts could not be saved: {e}."),
                });
            }
            Action::Mask | Action::Load(_) => return Ok(String::new()),
        };
        if change.voxels() == 0 {
            return Ok("Nothing changes by that.".into());
        }
        let what = if change.hides() {
            "By this cut"
        } else {
            "Shown again"
        };
        // What is hidden in all is shown beside it.
        let text = match change.hides() && edit.hidden_voxels() == 0 {
            true => more.trim_start().to_owned(),
            false => format!("{what}: {}.{more}", amount(change.ml())),
        };
        if !edit.undo_cost(&change).fits {
            done.ask = Some(change);
            return Ok("This is too large to be undone later.".into());
        }
        let applied = edit.apply(change)?;
        Ok(match applied.forgotten {
            0 => text,
            n => format!("{text} The oldest {n} steps can no longer be undone."),
        })
    }

    /// The file for a new start of the program.
    fn keep(&self, edit: &VolumeEdit) -> Option<Kept> {
        let file = self.file.as_ref()?;
        if self.control.stop.load(Ordering::Relaxed) {
            // Perhaps the window is closed. What is there is from before.
            return None;
        }
        if edit.hidden_voxels() == 0 {
            let _ = std::fs::remove_file(file);
            return Some(Kept::Nothing);
        }
        let mut go_on = |_| ControlFlow::Continue(());
        let bytes = match edit.save(self.volume.volume(), &mut go_on) {
            Ok(bytes) if bytes.len() as u64 <= LARGEST_FILE => bytes,
            Ok(_) => return Some(lost(file, "they are too large".into())),
            Err(e) => return Some(lost(file, e.to_string())),
        };
        Some(match write_whole(file, &bytes) {
            Ok(()) => Kept::File,
            Err(e) => lost(file, e.to_string()),
        })
    }
}

/// An older state must not come back as if it were this one.
fn lost(file: &Path, why: String) -> Kept {
    let _ = std::fs::remove_file(file);
    Kept::Lost(why)
}

fn explain(e: &EditError) -> String {
    use viewer_volume_edit::grow::GrowError;
    match e {
        EditError::OtherVolume => {
            "These cuts belong to another series, or to another part of this one.".into()
        }
        EditError::Grow(GrowError::SeedNotIncluded) => {
            "Under the click nothing reaches the smallest value, at any depth.".into()
        }
        EditError::SeedHidden => "The clicked point is hidden already.".into(),
        e => e.to_string(),
    }
}

pub fn amount(ml: f64) -> String {
    match ml {
        n if n >= 100.0 => format!("{n:.0} ml"),
        n if n >= 1.0 => format!("{n:.1} ml"),
        n => format!("{n:.3} ml"),
    }
}

/// Never more than cuts of such a volume can have.
fn read(path: &Path, dims: [u32; 3]) -> Result<Vec<u8>, EditError> {
    let limit = VolumeEdit::largest_save(dims).ok_or(EditError::InvalidVolume)?;
    let file = std::fs::File::open(path).map_err(|_| EditError::Damaged)?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| EditError::Damaged)?;
    match bytes.len() as u64 > limit {
        true => Err(EditError::OtherVolume),
        false => Ok(bytes),
    }
}

/// The first voxel that belongs to it, from the clicked point on. As in Horos that can be far
/// behind it: what is in front, perhaps half transparent skin, has smaller values.
fn seed(volume: &SeriesVolume, edit: &VolumeEdit, what: &Connected) -> Option<[u32; 3]> {
    let (grid, voxels) = (volume.grid(), &volume.volume().voxels);
    let dims = grid.dims();
    let step = grid.smallest_voxel_side() * 0.25;
    let beyond = |corner: Vec3| dot(std::array::from_fn(|k| corner[k] - what.at[k]), what.ray);
    // To the end of the volume.
    let far = grid.corners().map(beyond).into_iter().fold(0.0, f64::max);
    let crop = what.crop.map(crop);
    (0..=(far / step).ceil() as usize)
        .filter_map(|i| {
            let at = std::array::from_fn(|k| what.at[k] + what.ray[k] * step * i as f64);
            let near = grid.to_voxel(at).map(f64::round);
            let inside = (0..3).all(|k| (0.0..f64::from(dims[k])).contains(&near[k]));
            inside.then(|| near.map(|v| v as u32))
        })
        .find(|v| {
            let [x, y, z] = v.map(|n| n as usize);
            let i = x + dims[0] as usize * (y + dims[1] as usize * z);
            f64::from(voxels[i]) >= what.low && edit.is_seen(*v, crop.as_ref())
        })
}

/// The mask on the GPU, with the shaders for it.
fn draw(target: &Target, edit: &VolumeEdit) -> Result<Drawn, RenderError> {
    let gfx = &target.gfx;
    let dims = target.volume.shape().dims;
    let mask = if dims == edit.dims() {
        VolumeMask::upload(&gfx.device, &gfx.queue, dims, edit.bits())?
    } else {
        VolumeMask::upload(&gfx.device, &gfx.queue, dims, &coarser(edit, dims))?
    };
    gfx.caster
        .prepare(&gfx.device, &gfx.queue, &target.volume, true)?;
    if let Some(top) = &target.top {
        // If this fails, the picture says why.
        let _ = gfx.prepare_pair(&target.volume, top, true);
    }
    Ok(Drawn {
        mask,
        revision: edit.revision(),
        number: target.number,
    })
}

/// For [`crate::mpr::coarse::coarser`]: there voxel `i` is voxel `2 i` of the original.
fn coarser(edit: &VolumeEdit, dims: [u32; 3]) -> Vec<u64> {
    let step: [u32; 3] = std::array::from_fn(|i| if edit.dims()[i] == dims[i] { 1 } else { 2 });
    let mut words = Vec::new();
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for first in (0..dims[0]).step_by(64) {
                let bits = (first..dims[0].min(first + 64)).enumerate();
                words.push(bits.fold(0, |word, (i, x)| {
                    let shown = edit.is_shown([x * step[0], y * step[1], z * step[2]]);
                    word | u64::from(shown) << i
                }));
            }
        }
    }
    words
}
