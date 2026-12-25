//! Two pictures for two eyes: beside each other, or over each other for red and cyan glasses.
//! No widgets.

use super::gpu::{Gfx, Picture, Wanted};
use super::scene::Scene;
use eframe::egui::{Context, ViewportId};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_render::{Quality, RenderError};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum How {
    #[default]
    Off,
    /// The left one for the left eye.
    SideBySide,
    RedCyan,
}

impl How {
    pub const ALL: [(Self, &'static str, &'static str); 3] = [
        (Self::Off, "Off", "One picture"),
        (
            Self::SideBySide,
            "Side by side",
            "Look straight ahead: the left picture is for the left eye",
        ),
        (
            Self::RedCyan,
            "Red/cyan",
            "For glasses with red on the left. The picture has no colours",
        ),
    ];
}

/// The usual angle between the eyes, as in Horos, and its limits. In degrees.
const DEGREES: f64 = 2.0;
pub const LIMITS: [f64; 2] = [0.2, 10.0];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stereo {
    pub how: How,
    /// Between the two eyes, seen from the point that both look at.
    pub degrees: f64,
}

impl Default for Stereo {
    fn default() -> Self {
        Self {
            how: How::Off,
            degrees: DEGREES,
        }
    }
}

impl Stereo {
    pub fn is_on(&self) -> bool {
        self.how != How::Off
    }

    pub fn is_usable(&self) -> bool {
        (LIMITS[0]..=LIMITS[1]).contains(&self.degrees)
    }

    /// How far apart the eyes are when they are `distance` from the point that they look at.
    pub fn eyes(&self, distance: f64) -> f64 {
        2.0 * distance * (self.degrees.to_radians() / 2.0).tan()
    }

    /// The angle for that.
    pub fn set_eyes(&mut self, mm: f64, distance: f64) {
        let degrees = 2.0 * (mm / 2.0 / distance).atan().to_degrees();
        if degrees.is_finite() {
            self.degrees = degrees.clamp(LIMITS[0], LIMITS[1]);
        }
    }
}

/// The picture of the right eye. That of the left one is the usual picture of the window.
#[derive(Default)]
pub struct Right {
    pub picture: Picture,
    /// Where it begins in the window when it is beside the other, in screen pixels.
    pub left: u32,
    /// What is being made now. Both eyes finish it before there is something newer, as they
    /// would never see the same during a movement.
    target: Option<[Wanted; 2]>,
}

/// More is better.
fn rank(quality: Option<Quality>) -> f64 {
    quality.map_or(0.0, |q| {
        1.0 / (f64::from(q.pixels) * f64::from(q.pixels) * f64::from(q.gap))
    })
}

impl Scene {
    pub fn set_stereo(&mut self, how: How) {
        if self.stereo.how == how {
            return;
        }
        self.stereo.how = how;
        self.outline = None;
        if self.stereo.is_on() {
            // Parallel rays look the same to both eyes.
            self.eye.perspective = true;
        } else {
            self.picture.show_ready();
            self.picture.paired = false;
            self.right = Right::default();
        }
    }

    /// Of one eye: -1 for the left one, 1 for the right one. The same for both without stereo.
    pub fn wanted_by(&self, gfx: &Gfx, eye: f64) -> Option<Wanted> {
        let mut wanted = self.wanted_middle(gfx)?;
        if self.stereo.is_on()
            && let Some([distance, _]) = wanted.camera.projection.eye()
        {
            let to = eye * self.stereo.eyes(distance) / 2.0;
            wanted.camera = wanted.camera.for_eye(to);
        }
        Some(wanted)
    }

    pub fn eye_distance(&self) -> Option<f64> {
        let [distance, _] = self.camera().projection.eye()?;
        Some(self.stereo.eyes(distance))
    }

    pub fn set_eye_distance(&mut self, mm: f64) {
        if let Some([distance, _]) = self.camera().projection.eye() {
            self.stereo.set_eyes(mm, distance);
        }
    }

    /// Brings both pictures closer to the present state: in each frame the one that is behind,
    /// so that a frame has no more work than with one picture.
    pub fn draw_pair(&mut self, gfx: &Arc<Gfx>, ctx: &Context) {
        let eyes = [-1.0, 1.0].map(|eye| self.wanted_by(gfx, eye));
        let [Some(left), Some(right)] = eyes else {
            return;
        };
        let now = [left, right];
        let Right {
            picture: other,
            target,
            ..
        } = &mut self.right;
        let mut pictures = [&mut self.picture, other];
        for picture in &mut pictures {
            picture.paired = true;
        }
        let failed = pictures.iter().any(|p| p.error().is_some());
        let done = |pictures: &[&mut Picture; 2], target: &[Wanted; 2]| {
            [0, 1].map(|i| rank(pictures[i].done_for(&target[i])))
        };
        let old = target.as_ref().is_none_or(|t| {
            let finished = done(&pictures, t).iter().all(|r| *r > 0.0);
            t[0].number != now[0].number || t[0].size != now[0].size || finished || failed
        });
        if old {
            *target = Some(now.clone());
        }
        let target = target.as_ref().unwrap_or(&now);
        let before = done(&pictures, target);
        let behind = usize::from(before[1] < before[0]);
        pictures[behind].update(gfx, target[behind].clone(), ctx);
        let after = done(&pictures, target);
        let there = after.iter().all(|r| *r > 0.0);
        // Not one eye sharp and the other one not, but rather that than the view before.
        let shown = pictures[0].shown().is_some_and(|s| s.wanted == target[0]);
        if there && (after[0] == after[1] || !shown) {
            for picture in &mut pictures {
                picture.show_ready();
            }
        }
        // The other eye, or what has changed meanwhile.
        if after != before && after[0] != after[1] || there && *target != now {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    /// For what is drawn over the picture of the right eye, and back again.
    pub fn swap_eyes(&mut self) {
        std::mem::swap(&mut self.picture, &mut self.right.picture);
    }

    /// Both eyes have their full picture.
    pub fn right_is_settled(&self) -> bool {
        !self.stereo.is_on() || self.right.picture.is_settled()
    }

    pub fn right_is_present(&self) -> bool {
        let wanted = self.on_gpu.as_ref();
        let wanted = wanted.and_then(|g| self.wanted_by(g.gfx(), 1.0));
        !self.stereo.is_on()
            || match (wanted, self.right.picture.shown()) {
                (Some(wanted), Some(shown)) => shown.wanted == wanted,
                _ => false,
            }
    }

    pub fn right_error(&self) -> Option<RenderError> {
        self.stereo
            .is_on()
            .then(|| self.right.picture.error())
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eyes_and_angle_are_the_same_thing() {
        let mut stereo = Stereo::default();
        // 2 * 750 * tan(1 degree), with a table for the tangent.
        assert!((stereo.eyes(750.0) - 1500.0 * 0.017_455_064_9).abs() < 1e-6);
        stereo.set_eyes(65.0, 750.0);
        assert!((stereo.eyes(750.0) - 65.0).abs() < 1e-9 && stereo.is_usable());
        stereo.set_eyes(1e9, 1.0);
        assert_eq!(stereo.degrees, LIMITS[1]);
        stereo.set_eyes(f64::NAN, 1.0);
        assert_eq!(stereo.degrees, LIMITS[1]);
    }
}
