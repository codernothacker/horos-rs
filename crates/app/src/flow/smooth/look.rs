//! What a window shows, and what was asked of it.

use super::script::Scene;
use crate::app::App;
use crate::cpr;
use crate::feature::{FeatureTab, Kind};
use crate::flow::Stage;
use crate::mpr;
use crate::viewer::{Content, StudyView, Tile};
use crate::volume3d;
use eframe::egui::{self, Rect, pos2};
use std::hash::{Hash, Hasher};
use viewer_engine::ViewState;
use viewer_mpr::View;

/// Two are equal when they are the same picture.
#[derive(Clone, PartialEq)]
pub enum Key {
    Nothing,
    /// A scene that opens. `true` when it was asked for, and when its first picture is there.
    Opens(bool),
    Tiles(Vec<ViewState>, u64),
    Planes(u64),
    Volume(Option<Box<volume3d::Wanted>>, u64),
    Curved(u64, Option<Box<cpr::Order>>),
    List(u32, String),
}

pub struct Look {
    pub asked: Key,
    pub shown: Key,
    pub image: usize,
    /// As in [`super::numbers::Frame`].
    pub step: f64,
    pub gap: f64,
    pub waits: bool,
}

/// Numbers have no order of their own, but their digits have.
fn hash(what: impl std::fmt::Debug) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    format!("{what:?}").hash(&mut hasher);
    hasher.finish()
}

fn contents(app: &App) -> impl Iterator<Item = &Content> {
    let views = app.open_views().into_iter().filter_map(|v| app.view(v));
    views.flat_map(|v| v.tiles().iter().filter_map(Tile::content))
}

fn planes(scene: &mpr::Scene) -> u64 {
    let outs = View::ALL.map(|v| scene.planes.output(v));
    hash((outs, &scene.base.look, &scene.places))
}

pub fn look(app: &App, stage: &Stage, ctx: &egui::Context, before: &Key) -> Look {
    let mut look = Look {
        asked: Key::Nothing,
        shown: Key::Nothing,
        image: 0,
        step: 1.0,
        gap: 1.0,
        waits: false,
    };
    match stage.tab {
        Some(FeatureTab(Kind::Mpr, tab)) => {
            if let Some(scene) = app.features.mpr.window(tab).and_then(mpr::Window::scene) {
                look.asked = Key::Planes(planes(scene));
                look.shown = look.asked.clone();
                look.gap = coarsest(scene);
            }
        }
        Some(FeatureTab(Kind::Volume3d, tab)) => {
            let window = app.features.volume3d.window(tab);
            if let Some(scene) = window.and_then(|w| w.scene())
                && let Some(gfx) = &app.features.volume3d.gfx
            {
                // The window of a projection is a matter of colours, not of rays.
                let colours = hash((&scene.look, &scene.place));
                let shown = scene.picture.shown();
                look.asked = Key::Volume(scene.wanted(gfx).map(Box::new), colours);
                look.shown = Key::Volume(shown.map(|s| Box::new(s.wanted.clone())), colours);
                look.image = scene.fly.frame as usize;
                if let Some(shown) = shown {
                    look.step = shown.quality.pixels.into();
                    look.gap = shown.quality.gap / volume3d::FULL.gap;
                }
            }
        }
        Some(FeatureTab(Kind::Cpr, tab)) => {
            let window = app.features.cpr.window(tab);
            if let Some(window) = window
                && let Some(scene) = window.planes.scene()
            {
                let around = hash((planes(scene), window.curve.arc, window.curve.points()));
                let curved = &window.curve.curved;
                let made = curved.made.as_ref();
                look.asked = Key::Curved(around, curved.wanted().cloned().map(Box::new));
                // The planes and the path are drawn at once, and the curved view is computed.
                look.shown = Key::Curved(around, made.map(|m| Box::new(m.order.clone())));
                look.step = match made {
                    Some(m) if m.draft => super::DRAFT_OF_CURVE,
                    _ => 1.0,
                };
            }
        }
        Some(_) => {}
        None if stage.view.is_some() => tiles(app, stage, ctx, &mut look),
        None => {
            let (text, offset) = app.browser.position();
            look.asked = Key::List(offset.to_bits(), text.to_owned());
            // The list of before stays until the next one is there.
            look.shown = match app.browser.settled() {
                true => look.asked.clone(),
                false => before.clone(),
            };
        }
    }
    look
}

fn tiles(app: &App, stage: &Stage, ctx: &egui::Context, look: &mut Look) {
    let rois = stage.view(app).map(StudyView::rois);
    let drawn = rois.filter(|r| r.tool().is_some()).map(|rois| {
        let pointer = ctx.input(|i| i.pointer.any_down().then(|| i.pointer.latest_pos()));
        let labels = rois.labels().iter().map(|l| (l.rect, &l.lines));
        look.waits = rois.labels().iter().any(|l| l.is_waiting());
        let shapes = rois.on_image(0);
        let shapes: Vec<_> = shapes.iter().map(|r| &r.shape).collect();
        hash((pointer, labels.collect::<Vec<_>>(), shapes))
    });
    let drawn = drawn.unwrap_or_default();
    let asked = contents(app).map(|c| c.viewport.state().clone());
    look.asked = Key::Tiles(asked.collect(), drawn);
    let shown = contents(app).map(|c| ViewState {
        frame: c.shown().map_or(usize::MAX, |s| s.0),
        ..c.viewport.state().clone()
    });
    look.shown = Key::Tiles(shown.collect(), drawn);
    look.image = contents(app)
        .next()
        .and_then(Content::shown)
        .map_or(0, |s| s.0);
}

fn coarsest(scene: &mpr::Scene) -> f64 {
    let every = scene.pictures.iter().filter_map(|p| p.every());
    every.max().unwrap_or(1).into()
}

/// The first picture of a scene that opens is there.
pub fn has_begun(app: &App, stage: &Stage, scene: &Scene) -> bool {
    let has_planes = |scene: &mpr::Scene| {
        !scene.places.is_empty() && scene.pictures.iter().any(|p| p.every().is_some())
    };
    match stage.tab {
        Some(FeatureTab(Kind::Mpr, tab)) => {
            let window = app.features.mpr.window(tab);
            window.and_then(mpr::Window::scene).is_some_and(has_planes)
        }
        Some(FeatureTab(Kind::Cpr, tab)) => {
            let window = app.features.cpr.window(tab);
            let scene = window.and_then(|w| w.planes.scene());
            scene.is_some_and(has_planes)
        }
        Some(FeatureTab(_, tab)) => {
            let window = app.features.volume3d.window(tab);
            let scene = window.and_then(|w| w.scene());
            scene.is_some_and(|s| s.picture.shown().is_some())
        }
        None => match scene {
            Scene::Tiles { series, .. } => {
                contents(app).filter(|c| c.shown().is_some()).count() >= series.len()
            }
            _ => app.browser.settled(),
        },
    }
}

/// All images of the open series are decoded, or do not fit into the memory for them.
pub fn all_ready(app: &App, stage: &Stage) -> bool {
    settled(app, stage) && contents(app).all(|c| c.frames_wait() == 0)
}

/// Everything that can be seen is done. A study behind another tab has given its pictures back.
pub fn settled(app: &App, stage: &Stage) -> bool {
    let done = match stage.tab {
        Some(tab) => app.features.get(tab.0).settled(),
        None => app.views_settled() && stage.settled(app),
    };
    done && app.browser.settled()
}

/// What is still missing, when a scene never gets ready.
pub fn missing(app: &App, stage: &Stage) -> String {
    let waits: Vec<_> = contents(app)
        .map(|c| (c.is_placed(), c.frames_wait()))
        .collect();
    format!(
        "settled: {}, views: {}, tiles that are placed and images that wait: {waits:?}",
        settled(app, stage),
        app.views_settled()
    )
}

/// In points of the window: the first tile, plane or picture.
pub fn place(app: &App, stage: &Stage, ctx: &egui::Context) -> Option<Rect> {
    let place = match stage.tab {
        Some(FeatureTab(Kind::Mpr, tab)) => {
            let scene = app.features.mpr.window(tab)?.scene()?;
            Some(scene.places.first()?.1)
        }
        Some(FeatureTab(Kind::Cpr, tab)) => {
            let scene = app.features.cpr.window(tab)?.planes.scene()?;
            Some(scene.places.first()?.1)
        }
        Some(FeatureTab(_, tab)) => Some(app.features.volume3d.window(tab)?.scene()?.place),
        None => match contents(app).next() {
            Some(content) if stage.view.is_some() => Some(content.cells().first()?.place),
            _ => None,
        },
    };
    let scale = ctx.pixels_per_point();
    match place {
        Some(place) => {
            let [x, y, w, h] = place.map(|v| v as f32 / scale);
            Some(Rect::from_min_size(pos2(x, y), egui::vec2(w, h)))
        }
        None => Some(ctx.content_rect()),
    }
}

/// Where a point of the patient is in the first plane.
pub fn in_plane(scene: &mpr::Scene, at: [f64; 3], scale: f32) -> Option<egui::Pos2> {
    let (view, place) = scene.places.first()?;
    let out = scene.planes.output(*view);
    let (x, y, _) = out.plane.patient_to_pixel(at);
    on_screen(*place, [x, y], scale)
}

pub fn crosshair(scene: &mpr::Scene, scale: f32) -> Option<egui::Pos2> {
    let (view, place) = scene.places.first()?;
    on_screen(*place, scene.planes.output(*view).crosshair, scale)
}

/// An integer is the middle of a pixel.
fn on_screen(place: [u32; 4], [x, y]: [f64; 2], scale: f32) -> Option<egui::Pos2> {
    let at = |from: u32, v: f64| (from as f32 + v as f32 + 0.5) / scale;
    Some(pos2(at(place[0], x), at(place[1], y)))
}
