//! One window for curved reformation: the series and its planes as in the MPR window, and the
//! path through it.

use super::curve::{Curve, SavedCurve};
use super::files::Files;
use super::save;
use crate::browser::date;
use crate::made::To;
use crate::mpr::Loaded;
use crate::mpr::bar;
use crate::mpr::gpu::OnGpu;
use crate::mpr::load::{Found, Opened};
use crate::mpr::scene::Scene;
use crate::mpr::window::{Env, SavedWindow as SavedPlanes, Stage, Window as Planes};
use crate::tasks::Services;
use eframe::egui::ViewportId;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_engine::person_name;
use viewer_library::SeriesId;
use viewer_mpr::Job;
use viewer_render::GpuVolume;

pub struct Window {
    /// The series on its way from the library to three planes, with all refusals.
    pub planes: Planes,
    pub curve: Curve,
    pub files: Files,
    /// The volume on the GPU, when an MPR window has sent it already.
    sent: Option<GpuVolume>,
    /// Number of the texture that came from there.
    shared: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedWindow {
    planes: SavedPlanes,
    #[serde(default)]
    curve: SavedCurve,
}

impl SavedWindow {
    pub fn tab(&self) -> u32 {
        self.planes.tab
    }
}

impl Window {
    /// The curved view for the page for paper or e-mail.
    pub fn hand_on(&mut self, to: To, services: Services) {
        if let Some(scene) = self.planes.scene_mut() {
            bar::hand_on(
                scene,
                save::curved_picture(scene, &self.curve),
                to,
                services,
            );
        }
    }

    pub fn open(tab: u32, series: SeriesId, env: &Env) -> Self {
        Self {
            planes: Planes::open(tab, series, None, env),
            curve: Curve::default(),
            files: Files::default(),
            sent: None,
            shared: None,
        }
    }

    pub fn again(saved: SavedWindow, env: &Env) -> Self {
        Self {
            planes: Planes::again(saved.planes, env),
            curve: Curve::restore(saved.curve),
            files: Files::default(),
            sent: None,
            shared: None,
        }
    }

    pub fn save(&self) -> SavedWindow {
        SavedWindow {
            planes: self.planes.save(),
            curve: self.curve.save(),
        }
    }

    /// Names the patient, so it is for the tab and not for the title of a window.
    pub fn title(&self) -> String {
        let Some(study) = &self.planes.study else {
            return super::NAME.into();
        };
        let name = person_name(&study.row.patient_name);
        let parts = [super::NAME, name.trim(), &date(&study.row.study_date)].map(str::to_owned);
        let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join("  ")
    }

    pub fn scene(&self) -> Option<&Scene> {
        self.planes.scene()
    }

    /// What is written on the curved view about its limits. For checks.
    pub fn marks(&self) -> Vec<String> {
        let scene = self.scene();
        scene.map_or(Vec::new(), |s| super::draw::marks(s, &self.curve))
    }

    /// The library has answered. A volume that an MPR window holds is not loaded again.
    pub fn found(
        &mut self,
        request: u64,
        found: Result<Box<Found>, String>,
        env: &Env,
        loaded: &[Loaded],
    ) {
        let known = loaded.iter().find(|l| l.series == self.planes.series);
        let (Ok(found), Some(known), Stage::Finding) = (&found, known, &self.planes.stage) else {
            self.planes.found(request, found, env);
            return;
        };
        self.planes.study.clone_from(&found.study);
        self.sent.clone_from(&known.on_gpu);
        // Shares the voxels.
        let volume = Box::new((*known.volume).clone());
        let ctx = env.services.tasks.bus.ctx().clone();
        self.planes.stage = Stage::Loading(Job::spawn(
            move |_, _| Ok(Opened::Volume(volume, None)),
            move || ctx.request_repaint_of(ViewportId::ROOT),
        ));
    }

    pub fn logic(&mut self, env: &Env) {
        let visible = self.planes.drawn || self.planes.was_drawn;
        if self.sent.is_some() {
            // The volume must not be sent once more.
            self.planes.logic(&Env { gfx: None, ..*env });
            if let Stage::Ready(scene) = &mut self.planes.stage {
                scene.base.on_gpu = self.sent.take().map(OnGpu::there);
                self.shared = scene.base.on_gpu.as_ref().map(|g| g.number);
            }
        } else {
            self.planes.logic(env);
        }
        self.planes.was_drawn = std::mem::take(&mut self.planes.drawn);
        self.files.logic(&mut self.curve, &mut self.planes);
        self.curve.logic(visible);
        if let Stage::Ready(scene) = &self.planes.stage {
            self.curve.starts_at(scene.planes.get().crosshair());
        }
    }

    /// Main memory of its volume, unless one of these windows has it, too.
    pub fn bytes(&self, loaded: &[Loaded]) -> u64 {
        let volume = self.scene().and_then(|s| s.base.volume.as_ref());
        let shared = volume.is_some_and(|v| {
            let same = |l: &Loaded| Arc::ptr_eq(&l.volume.volume().voxels, &v.volume().voxels);
            loaded.iter().any(same)
        });
        if shared { 0 } else { self.planes.bytes() }
    }

    /// Whether the planes are cut from the texture of an MPR window.
    pub fn shares_texture(&self) -> bool {
        let used = self.scene().and_then(|s| s.base.on_gpu.as_ref());
        used.is_some_and(|g| self.shared == Some(g.number))
    }

    /// Everything that can be shown is on screen. A tab behind another one shows nothing.
    pub fn settled(&self, needs_gpu: bool) -> bool {
        if self.files.is_busy() {
            return false;
        }
        let hidden = !(self.planes.drawn || self.planes.was_drawn);
        let Stage::Ready(scene) = &self.planes.stage else {
            return self.planes.settled(needs_gpu);
        };
        if hidden || scene.gpu_error().is_some() {
            return true;
        }
        let planes = match self.curve.layout {
            super::Layout::Curved => !needs_gpu || scene.upload_progress().is_none(),
            _ => scene.settled(needs_gpu),
        };
        planes && self.curve.settled(needs_gpu)
    }

    pub fn error(&self) -> Option<String> {
        self.planes.error().or_else(|| self.curve.error())
    }

    /// The program has to start again.
    pub fn lost_device(&self) -> bool {
        self.planes.lost_device() || self.curve.lost_device()
    }
}
