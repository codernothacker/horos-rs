//! Added for the viewer, see `vendor/README.md`.

use crate::Callback;
use egui::epaint::{ClippedPrimitive, Mesh, Primitive};
use std::time::{Duration, Instant};

/// After this time the same picture is given to the system again, if the window is drawn at all.
/// It costs next to nothing, and helps when the system has lost the last one.
pub const AGAIN: Duration = Duration::from_secs(1);

/// What a window shows.
#[derive(Default)]
pub struct Shown {
    window: Option<Window>,
    parts: Vec<Part>,
    since: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub size: [u32; 2],
    pub pixels_per_point: f32,
    pub clear_color: [f32; 4],
}

enum Part {
    Mesh(egui::Rect, Mesh),
    /// Where it is cut off, where it is, and [`crate::CallbackTrait::picture`].
    Picture(egui::Rect, egui::Rect, u64),
}

impl Shown {
    /// The window shows this already. Every callback has prepared its picture before.
    pub fn is(&self, window: &Window, new: &[ClippedPrimitive], now: Instant) -> bool {
        self.is_known(now)
            && self.window.as_ref() == Some(window)
            && self.parts.len() == new.len()
            && self.parts.iter().zip(new).all(|(old, new)| old.is(new))
    }

    /// Whether it is known what the window shows. It can be something else than the next frame.
    pub fn is_known(&self, now: Instant) -> bool {
        let recent = |since: Instant| now.saturating_duration_since(since) < AGAIN;
        self.since.is_some_and(recent)
    }

    /// This was given to the system.
    pub fn set(&mut self, window: Window, new: &[ClippedPrimitive], now: Instant) {
        self.parts.clear();
        for part in new {
            let Some(part) = Part::of(part) else {
                return self.forget();
            };
            self.parts.push(part);
        }
        (self.window, self.since) = (Some(window), Some(now));
    }

    /// Nobody knows what the window shows, so that the next frame is drawn.
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

impl Part {
    /// `None` when nobody can say later whether it is still the same.
    fn of(new: &ClippedPrimitive) -> Option<Self> {
        match &new.primitive {
            Primitive::Mesh(mesh) => Some(Self::Mesh(new.clip_rect, mesh.clone())),
            Primitive::Callback(c) => {
                let picture = c.callback.downcast_ref::<Callback>()?.picture()?;
                Some(Self::Picture(new.clip_rect, c.rect, picture))
            }
            Primitive::Clear(_) => None,
        }
    }

    fn is(&self, new: &ClippedPrimitive) -> bool {
        match (self, &new.primitive) {
            (Self::Mesh(clip, old), Primitive::Mesh(mesh)) => {
                *clip == new.clip_rect && old == mesh
            }
            (Self::Picture(clip, rect, old), Primitive::Callback(c)) => {
                let picture = c.callback.downcast_ref::<Callback>();
                *clip == new.clip_rect
                    && *rect == c.rect
                    && picture.and_then(Callback::picture) == Some(*old)
            }
            _ => false,
        }
    }
}
