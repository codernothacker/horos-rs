//! The curved picture on its way to the screen: drafts, full pictures, and what is dropped.

use super::work::{self, Geometry, Made, Order, Picture, Trouble};
use crate::mpr::gpu::{Gfx, ViewGpu};
use crate::tasks::lock;
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use viewer_cpr::Path;

/// Nothing has moved for this long: time for the full picture.
const QUIET: Duration = Duration::from_millis(150);

struct Running {
    order: Order,
    /// Done so soon that it may end when something else is wanted.
    quick: bool,
    job: Picture,
}

#[derive(Default)]
pub struct Curved {
    running: Option<Running>,
    pub made: Option<Made>,
    changed: Option<Instant>,
    failed: Option<(Order, Trouble)>,
    /// What was wanted last.
    wanted: Option<Order>,
    pub gpu: Arc<Mutex<ViewGpu>>,
}

impl Curved {
    /// What was computed so far is lost. It begins again when the picture is drawn.
    pub fn stop(&mut self) {
        self.running = None;
    }

    /// There is no path any more.
    pub fn clear(&mut self) {
        let gpu = std::mem::take(&mut self.gpu);
        *self = Self {
            gpu,
            ..Self::default()
        };
    }

    pub fn failure(&self) -> Option<Trouble> {
        let paint = || lock(&self.gpu).error.clone().map(Trouble::Gpu);
        self.failed.as_ref().map(|f| f.1.clone()).or_else(paint)
    }

    /// A view without a sheet cannot be ordered at all.
    pub fn refuse(&mut self) {
        self.running = None;
        self.made = None;
        self.wanted = None;
    }

    pub fn settled(&self) -> bool {
        let shown = self.made.as_ref().map(|m| &m.order);
        let done = self.running.is_none() && !self.is_behind() && shown == self.wanted.as_ref();
        done || self.failed.is_some()
    }

    /// What was asked for last is of another path. Nothing is asked for when it cannot be shown.
    pub fn is_of_another(&self, path: &Arc<Path>) -> bool {
        let wanted = self.wanted.as_ref();
        wanted.is_some_and(|w| !Arc::ptr_eq(&w.path, path))
    }

    /// The picture on screen is a draft, or that of a path that has moved since.
    pub fn is_behind(&self) -> bool {
        let made = self.made.as_ref();
        made.is_some_and(|m| m.draft || Some(&m.order) != self.wanted.as_ref())
    }

    /// What was asked for last.
    pub fn wanted(&self) -> Option<&Order> {
        self.wanted.as_ref()
    }

    #[cfg(test)]
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Takes over what is done, and starts what is wanted now. Never waits.
    pub fn update(&mut self, wanted: &Order, gfx: Option<&Arc<Gfx>>, ctx: &egui::Context) {
        if self.wanted.as_ref() != Some(wanted) {
            self.wanted = Some(wanted.clone());
            self.changed = Some(Instant::now());
        }
        // Never the picture of another phase, or of another kind of view.
        if self.made.as_ref().is_some_and(|m| !m.order.is_like(wanted)) {
            self.made = None;
        }
        if self.failed.as_ref().is_some_and(|f| f.0 != *wanted) {
            self.failed = None;
        }
        if let Some(running) = self.running.take() {
            // What is quick may end, so that a drag always shows something.
            let useful =
                running.order == *wanted || (running.quick && running.order.is_like(wanted));
            match running.job.poll() {
                _ if !useful => {}
                Some(result) => self.take(running.order, result, wanted),
                None => self.running = Some(running),
            }
        }
        let made = self.made.as_ref().filter(|m| m.order == *wanted);
        let (has_draft, has_full) = (made.is_some(), made.is_some_and(|m| !m.draft));
        if self.running.is_some() || self.failed.is_some() || has_full {
            return;
        }
        let geometry = Geometry::new(&wanted.path, &wanted.shape, wanted.pixel_mm);
        let costly = geometry.is_ok_and(|g| wanted.is_costly(g.view().size()));
        let quiet = self.changed.map_or(QUIET, |c| c.elapsed());
        if has_draft && quiet < QUIET {
            ctx.request_repaint_after(QUIET - quiet);
            return;
        }
        let draft = costly && !has_draft;
        let again = ctx.clone();
        let wake = move || again.request_repaint_of(egui::ViewportId::ROOT);
        match work::picture(wanted.clone(), draft, gfx.cloned(), wake) {
            Ok(job) => {
                self.running = Some(Running {
                    order: wanted.clone(),
                    quick: draft || !costly,
                    job,
                });
            }
            Err(e) => self.failed = Some((wanted.clone(), Trouble::Refused(e))),
        }
    }

    fn take(&mut self, order: Order, result: Result<Made, Trouble>, wanted: &Order) {
        match result {
            // One that is a little late is still newer than the one on the screen. It brings
            // its own geometry and is marked.
            Ok(made) => self.made = Some(made),
            Err(Trouble::Cancelled) => {}
            Err(e) if order == *wanted => {
                self.made = None;
                self.failed = Some((order, e));
            }
            Err(_) => {}
        }
    }
}
