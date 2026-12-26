//! Another series on top, for example PET on CT: which one, whether it fits, and how it is
//! seen. No widgets.
//!
//! Both volumes are where their files say, in the coordinates of the patient. In a volume
//! rendering a ray goes through both, so that depth is true. In a projection each has its own
//! picture of the same kind from the same side, and one is laid over the other, as in MPR.

use super::gpu::{Gfx, How, OnGpu, OnTop, Picture};
use super::save::Referenced;
use super::scene::{Mode, Scene};
use super::window::{Env, Stage, Window, more_room, series_name};
use crate::mpr::Loaded;
use crate::mpr::gpu::Looks;
use crate::mpr::load::{Found, Loading, Opened, Study, find, load};
use crate::mpr::look::{
    CLUTS, Look, SavedLook, first_opacity, is_pet_over_ct, no_suv, opacity_text, short_notes,
    unit_of,
};
use crate::viewer::fusion::{PATIENTS, other_patient};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_engine::Refusal;
use viewer_library::SeriesId;
use viewer_mpr::{BuildError, Fusion, SeriesVolume};
use viewer_render::{GpuVolume, RayMode, RenderError, TransferFunction, TransferPoint};

/// The series that is on top.
pub struct Over {
    pub series: SeriesId,
    /// Modality and description, without the patient.
    pub name: String,
    /// Modality and number: nothing that somebody has typed.
    pub short: String,
    pub look: Look,
    pub opacity: f32,
    /// A drag changes its window and not that of the volume below.
    pub own_window: bool,
    pub fusion: Fusion,
    pub on_gpu: Option<OnGpu>,
    /// The same volume, sent by another window. Only until it is used.
    offered: Option<GpuVolume>,
}

/// A series that is read, before it is known whether it fits.
pub struct Layer {
    series: SeriesId,
    pub name: String,
    short: String,
    volume: Arc<SeriesVolume>,
    offered: Option<GpuVolume>,
}

/// The series to be laid over the volume.
#[derive(Default)]
pub enum Adding {
    #[default]
    Nothing,
    Finding(SeriesId, u64),
    Loading(SeriesId, Loading),
    /// It fits only when the user says so.
    Refused(Box<Layer>, Refusal),
    /// Why, and which one to try again when that can help.
    Failed(String, Option<SeriesId>),
    /// The graphics device has not taken it.
    NoRoom(Box<Over>, RenderError),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedOver {
    series: i64,
    look: SavedLook,
    opacity: f32,
    #[serde(default)]
    own_window: bool,
    /// The user has said that it fits.
    #[serde(default)]
    by_choice: bool,
}

impl SavedOver {
    pub fn series(&self) -> SeriesId {
        SeriesId(self.series)
    }
}

impl Layer {
    /// Fused with `base`, and how it looks at the start.
    fn over(self, fusion: Fusion) -> Over {
        let modality = |v: &SeriesVolume| v.modality().unwrap_or_default().to_owned();
        let pet_over_ct = is_pet_over_ct(&modality(&self.volume), &modality(fusion.base()));
        Over {
            series: self.series,
            name: self.name,
            short: self.short,
            look: Look::on_top(&self.volume, pet_over_ct),
            opacity: first_opacity(pet_over_ct),
            own_window: false,
            fusion,
            on_gpu: None,
            offered: self.offered,
        }
    }
}

/// Opacity of 1 mm at the upper end of the window when the slider is at its end, and what is
/// taken off everywhere, so that noise stays clear: those of Horos, which has
/// `alpha = 255 / 3 * x * slider - 8` of 255.
const MOST: f64 = 1.0 / 3.0;
const LESS: f64 = 8.0 / 255.0;

/// Colours of a series on top in a volume rendering. The opacity grows with the value.
fn transfer(look: &Look, inverted: bool, slider: f32) -> Result<TransferFunction, RenderError> {
    let colours = &CLUTS[look.clut];
    let low = look.window.center - look.window.width / 2.0;
    let points = (0..256).map(|i| {
        let part = i as f64 / 255.0;
        let step = if look.invert != inverted { 255 - i } else { i };
        TransferPoint {
            value: (low + look.window.width * part) as f32,
            color: colours.colour(step).map(|c| f32::from(c) / 255.0),
            opacity: (MOST * f64::from(slider) * part - LESS).clamp(0.0, 1.0) as f32,
        }
    });
    TransferFunction::new(points.collect())
}

impl Over {
    pub fn volume(&self) -> &Arc<SeriesVolume> {
        self.fusion.overlay()
    }

    fn save(&self) -> SavedOver {
        SavedOver {
            series: self.series.0,
            look: self.look.save(),
            opacity: self.opacity,
            own_window: self.own_window,
            by_choice: self.fusion.chosen_despite().is_some(),
        }
    }

    fn restore(&mut self, saved: &SavedOver) {
        self.look.restore(&saved.look);
        if (0.0..=1.0).contains(&saved.opacity) {
            self.opacity = saved.opacity;
        }
        self.own_window = saved.own_window;
    }

    /// For the ray caster, once it is on the GPU.
    pub fn wanted(&self, mode: &RayMode) -> Option<OnTop> {
        let on_gpu = self.on_gpu.as_ref()?;
        let inverted = self.volume().inverted();
        Some(OnTop {
            volume: on_gpu.sent()?.volume.clone(),
            number: on_gpu.number,
            how: match mode {
                RayMode::Volume(_) => {
                    How::Within(transfer(&self.look, inverted, self.opacity).ok()?)
                }
                RayMode::Projection { .. } => How::Over {
                    outside: match self.look.outside_is_high(inverted) {
                        true => 1e30,
                        false => -1e30,
                    },
                },
            },
        })
    }

    /// Window and opacity, for the picture.
    pub fn text(&self, mode: Mode) -> String {
        let window = unit_of(self.volume()).window(self.look.window);
        let opacity = match mode {
            Mode::Volume => format!("opacity {:.0} %, by value", self.opacity * 100.0),
            _ => opacity_text(self.opacity, &self.look),
        };
        format!("{}: {window}, {opacity}", self.short)
    }

    /// In few words, on the picture.
    fn marks(&self) -> Vec<String> {
        let refusal = self.fusion.chosen_despite();
        let chosen = refusal.map(|r| format!("Fused by user choice: {r}"));
        let notes = short_notes(self.volume());
        let notes = notes.into_iter().map(|n| format!("{}: {n}", self.short));
        chosen.into_iter().chain(notes).collect()
    }

    fn notices(&self) -> Vec<String> {
        let volume = self.volume();
        let own = volume.warnings().iter().map(|w| w.to_string());
        let own = own.chain(no_suv(volume));
        let own = own.map(|n| format!("{}: {n}", self.short));
        self.fusion.notice().into_iter().chain(own).collect()
    }
}

impl Scene {
    pub fn remove_over(&mut self) {
        self.over = None;
    }

    /// Before each frame, after that of the volume. Gives back what the graphics device has not
    /// taken.
    pub fn over_logic(&mut self, gfx: Option<&Arc<Gfx>>) -> Option<(Box<Over>, RenderError)> {
        let base_is_there = self.on_gpu.as_ref().is_some_and(|g| g.sent().is_some());
        let detail = self.detail;
        let over = self.over.as_mut()?;
        if over.on_gpu.as_ref().is_some_and(|g| g.detail != detail) {
            over.on_gpu = None;
        }
        if let (None, Some(gfx), true) = (&over.on_gpu, gfx, base_is_there) {
            let whole = detail == super::gpu::Detail::Full;
            let there = over.offered.take().filter(|_| whole);
            let volume = Arc::clone(over.volume());
            over.on_gpu = Some(OnGpu::start(gfx, &volume, detail, there));
        }
        let error = over.on_gpu.as_ref()?.error()?.clone();
        if error == RenderError::DeviceLost {
            return None;
        }
        let mut over = self.over.take()?;
        over.on_gpu = None;
        Some((over, error))
    }

    /// The series on top, when the picture has it.
    pub fn over_in(&self, picture: &Picture) -> Option<&Over> {
        let top = picture.shown()?.wanted.top.as_ref()?;
        let over = self.over.as_deref()?;
        (over.on_gpu.as_ref()?.number == top.number).then_some(over)
    }

    /// There is one, but the picture on the screen does not have it yet.
    pub fn over_is_missing(&self) -> bool {
        self.over.is_some() && self.over_in(&self.picture).is_none()
    }

    /// The colours of a picture.
    pub fn looks(&self, picture: &Picture) -> Looks {
        Looks {
            base: self.look.clone(),
            base_inverted: self.volume.inverted(),
            over: self.over_in(picture).map(|o| {
                let inverted = o.volume().inverted();
                (o.look.clone(), inverted, o.opacity)
            }),
        }
    }

    pub fn marks_of_over(&self) -> Vec<String> {
        self.over.as_deref().map(Over::marks).unwrap_or_default()
    }

    pub fn notices_of_over(&self) -> Vec<String> {
        self.over.as_deref().map(Over::notices).unwrap_or_default()
    }

    pub fn save_over(&self) -> Option<SavedOver> {
        self.over.as_deref().map(Over::save)
    }

    /// Both series, for a file: in words without anything that somebody has typed, and which one
    /// is on top.
    pub fn both(&self) -> Option<(String, Referenced)> {
        let over = self.over_in(&self.picture)?;
        let how = match self.seen_mode() {
            Mode::Volume => "in the same space",
            _ => "as a picture of the same kind over it",
        };
        let text = format!(
            "Two series: {}, and {} on top, {how}. {}",
            self.short,
            over.short,
            over.text(self.seen_mode())
        );
        Some((text, Referenced(over.series)))
    }
}

impl Window {
    /// Series that may be laid over this one: only those of the same patient.
    pub fn candidates(&self) -> Vec<(SeriesId, String)> {
        let series = self.study.iter().flat_map(|s| &s.series);
        // This one is of the patient of the study.
        let several = series
            .filter(|s| s.frame_count > 1 && s.id != self.series && other_patient(s).is_none());
        several.map(|s| (s.id, series_name(s))).collect()
    }

    pub fn fuse(&mut self, series: SeriesId, env: &Env) {
        if self.phases().is_some() {
            let text = "It can only lie over one phase, and not over a series in time.";
            self.adding = Adding::Failed(text.into(), None);
            return;
        }
        let Stage::Ready(scene) = &mut self.stage else {
            return;
        };
        scene.remove_over();
        // Not what is saved or asked for, but what the library says now.
        if !self.candidates().iter().any(|c| c.0 == series) {
            let text = "It is not in the study any more, or it is of another patient.";
            self.adding = Adding::Failed(text.into(), None);
            return;
        }
        self.requests += 1;
        self.adding = Adding::Finding(series, self.requests);
        let post = env.post.clone();
        find(env.services, series, self.tab, self.requests, post);
    }

    /// The answer to [`Self::fuse`]. Says whether it was one.
    pub fn found_on_top(
        &mut self,
        request: u64,
        found: &mut Option<Result<Box<Found>, String>>,
        env: &Env,
    ) -> bool {
        let Adding::Finding(series, wanted) = self.adding else {
            return false;
        };
        if wanted != request {
            return false;
        }
        let patient = |s: &Option<Study>| s.as_ref().map(|s| s.row.patient_in_files);
        self.adding = match found.take() {
            None => Adding::Nothing,
            Some(Err(e)) => Adding::Failed(e, Some(series)),
            Some(Ok(found))
                if patient(&found.study).is_none()
                    || patient(&found.study) != patient(&self.study) =>
            {
                Adding::Failed(PATIENTS.into(), None)
            }
            Some(Ok(mut found)) => {
                // One phase cannot stand for all, and a film over a still volume is not offered.
                found.phases.clear();
                match env.known.iter().find(|k| k.series == series) {
                    Some(Loaded { volume, on_gpu, .. }) => {
                        self.add(series, Arc::clone(volume), on_gpu.clone());
                        return true;
                    }
                    None => {
                        let work = load(env.services, &mut found, env.options(), env.wake());
                        Adding::Loading(series, work)
                    }
                }
            }
        };
        true
    }

    /// Before each frame.
    pub fn adding_logic(&mut self, env: &Env) {
        if let Adding::Loading(series, job) = &self.adding
            && let Some(result) = job.poll()
        {
            let series = *series;
            let failed = match result {
                Ok(Opened::Volume(volume, _)) => {
                    self.add(series, Arc::from(volume), None);
                    return;
                }
                Ok(Opened::Time(_)) => (
                    "A series in time cannot be laid over another one.".into(),
                    None,
                ),
                Ok(Opened::Stacks(split, _)) => (
                    format!(
                        "It holds several stacks, which differ in {}.",
                        split.dimension.attribute
                    ),
                    None,
                ),
                Ok(Opened::Refused(e)) => (e, None),
                Err(BuildError::Cancelled) => {
                    self.adding = Adding::Nothing;
                    return;
                }
                Err(e) => (format!("{e}.{}", more_room(&e)), Some(series)),
            };
            self.adding = Adding::Failed(failed.0, failed.1);
        }
        if let Stage::Ready(scene) = &mut self.stage
            && let Some((over, error)) = scene.over_logic(env.gfx)
        {
            self.adding = Adding::NoRoom(over, error);
        }
    }

    fn add(&mut self, series: SeriesId, volume: Arc<SeriesVolume>, offered: Option<GpuVolume>) {
        self.adding = Adding::Nothing;
        let row = self.study.as_ref().and_then(|s| s.series(series));
        let Stage::Ready(scene) = &mut self.stage else {
            return;
        };
        let layer = Layer {
            series,
            name: row.map(series_name).unwrap_or_else(|| "Series".into()),
            short: row.map(super::window::short_name).unwrap_or_default(),
            volume,
            offered,
        };
        let saved = self.saved_over.take().filter(|o| o.series == series.0);
        let (base, volume) = (Arc::clone(&scene.volume), Arc::clone(&layer.volume));
        let fusion = match Fusion::new(Arc::clone(&base), Arc::clone(&volume)) {
            Ok(fusion) => fusion,
            // Chosen before the program started again.
            Err(_) if saved.as_ref().is_some_and(|s| s.by_choice) => {
                Fusion::by_user_choice(base, volume)
            }
            Err(refusal) => {
                self.adding = Adding::Refused(Box::new(layer), refusal);
                return;
            }
        };
        let mut over = layer.over(fusion);
        if let Some(saved) = saved {
            over.restore(&saved);
        }
        scene.over = Some(Box::new(over));
    }

    /// The user has read why the series do not fit, and wants them all the same. They are of the
    /// same patient, or it would not have come so far.
    pub fn fuse_anyway(&mut self) {
        let Adding::Refused(layer, _) = std::mem::take(&mut self.adding) else {
            return;
        };
        if let Stage::Ready(scene) = &mut self.stage {
            let volumes = (Arc::clone(&scene.volume), Arc::clone(&layer.volume));
            let fusion = Fusion::by_user_choice(volumes.0, volumes.1);
            scene.over = Some(Box::new(layer.over(fusion)));
        }
    }

    /// Both volumes with less detail, or another try with the same.
    pub fn try_on_top_again(&mut self, detail: super::gpu::Detail) {
        let Adding::NoRoom(over, _) = std::mem::take(&mut self.adding) else {
            return;
        };
        if let Stage::Ready(scene) = &mut self.stage {
            if scene.detail != detail {
                scene.send_again(detail);
            }
            scene.over = Some(over);
        }
    }

    /// The other series is not in the same space, and the user has not answered yet.
    pub fn is_refused_on_top(&self) -> bool {
        matches!(self.adding, Adding::Refused(..))
    }

    pub fn stop_adding(&mut self) {
        self.adding = Adding::Nothing;
        self.saved_over = None;
    }

    /// The volumes on top, also one that waits for an answer of the user.
    pub fn volumes_on_top(&self) -> impl Iterator<Item = &Arc<SeriesVolume>> {
        let waiting = match &self.adding {
            Adding::Refused(layer, _) => Some(&layer.volume),
            Adding::NoRoom(over, _) => Some(over.volume()),
            _ => None,
        };
        let there = self.scene().and_then(|s| s.over.as_deref());
        there.map(Over::volume).into_iter().chain(waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpr::look::PET;
    use viewer_types::Window as Levels;

    /// By hand from the formula of Horos: with the slider at its end 255 / 3 - 8 = 77 of 255 at
    /// the upper end of the window, and nothing before 8 * 3 / 255 of it.
    #[test]
    fn opacity_on_top_is_that_of_horos() {
        let look = Look {
            window: Levels {
                center: 1000.0,
                width: 510.0,
            },
            clut: PET,
            ..Look::default()
        };
        let whole = transfer(&look, false, 1.0).unwrap();
        let opacity = |t: &TransferFunction, v: f64| t.at(v)[3] * 255.0;
        assert!((opacity(&whole, 1255.0) - 77.0).abs() < 1e-3);
        assert!((opacity(&whole, 9999.0) - 77.0).abs() < 1e-3);
        assert_eq!(opacity(&whole, 745.0 + 2.0 * 24.0), 0.0);
        // A step of the table is two units: 100 / 3 - 8.
        assert!((opacity(&whole, 745.0 + 200.0) - (100.0 / 3.0 - 8.0)).abs() < 1e-3);
        let half = transfer(&look, false, 0.5).unwrap();
        assert!((opacity(&half, 1255.0) - (127.5 / 3.0 - 8.0)).abs() < 1e-3);
        let none = transfer(&look, false, 0.0).unwrap();
        assert!(none.points().iter().all(|p| p.opacity == 0.0));
        // White at the end, and black when the grey is inverted. It is seen in both.
        assert_eq!(whole.at(1255.0)[..3], [1.0; 3]);
        let inverted = transfer(&look, true, 1.0).unwrap();
        assert_eq!(inverted.at(1255.0)[..3], [0.0; 3]);
        assert!((opacity(&inverted, 1255.0) - 77.0).abs() < 1e-3);
    }
}
