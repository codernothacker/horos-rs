//! What `--flow` and the tests ask a window about.

use super::curve::Curve;
use super::draw::{Map, placed};
use super::work::make;
use crate::mpr::gpu::{display, plain_frame};
use crate::mpr::look::{CLUTS, Opacity};
use crate::mpr::scene::Scene;
use eframe::egui::{Rect, pos2, vec2};
use viewer_render::{Clut, reference};
use viewer_types::Frame;

/// A view on the screen and what should be there.
pub struct Expected {
    pub name: &'static str,
    /// Left, top, width and height in screen pixels.
    pub place: [u32; 4],
    /// Row by row, 0 to 1, from the reference on the CPU.
    pub pixels: Vec<[f64; 3]>,
}

impl Curve {
    /// The curved view as it is on the screen, in screen pixels.
    pub fn map(&self) -> Option<Map> {
        let [left, top, width, height] = self.place?.map(|n| n as f32);
        let rect = Rect::from_min_size(pos2(left, top), vec2(width, height));
        let map = Map::new(rect, 1.0, self.extent().ok()?, self);
        Some(map.snapped(&self.curved.made.as_ref()?.sheet))
    }

    /// The curved view and the cross sections, computed again on the CPU. Lines and text on top
    /// are not included.
    pub fn expected(&self, scene: &Scene) -> Result<Vec<Expected>, String> {
        let looks = scene.looks().ok_or("nothing is shown")?;
        let tables = CLUTS
            .iter()
            .map(|c| c.table(Opacity::Solid))
            .collect::<Vec<_>>();
        let made = self.curved.made.as_ref().ok_or("no curved picture")?;
        if self.curved.is_behind() {
            return Err("the curved view shows a draft".into());
        }
        let again = make(&made.order, false, None, &|| false).map_err(|e| e.to_string())?;
        let map = self.map().ok_or("no place for the curved view")?;
        let place = self.place.ok_or("no place for the curved view")?;
        let mut all = Vec::new();
        let mut add = |name, place: [u32; 4], frame: Frame, view| {
            let size = [place[2], place[3]];
            let frames = [frame];
            let clut = |i: usize, _: Opacity| -> &Clut { &tables[i] };
            let mut params = display(&frames, size, &looks, clut).ok_or("nothing is shown")?;
            if let Some((view, interpolation)) = view {
                (params.view, params.base.interpolation) = (view, interpolation);
            }
            all.push(Expected {
                name,
                place,
                pixels: reference::render(&params, size).map_err(|e| e.to_string())?,
            });
            Ok::<_, String>(())
        };
        let frame = plain_frame(again.sheet.size, again.values.clone());
        add("curved", place, frame, placed(&map, &again))?;
        let volume = scene.base.volume.as_ref().ok_or("no volume")?;
        for ((picture, place), name) in self
            .cross
            .iter()
            .zip(self.cross_places)
            .zip(super::curve::NAMES)
        {
            let (Some(wanted), Some(place)) = (picture.wanted(), place) else {
                continue;
            };
            if !picture.is_full() {
                return Err("a cross section shows a draft".into());
            }
            let layer = wanted.layers.first().ok_or("no volume")?;
            let values =
                reference::reslice(volume.volume(), &layer.plane, &layer.slab, layer.outside)
                    .map_err(|e| e.to_string())?;
            let values = values.into_iter().map(|v| v as f32).collect();
            add(name, place, plain_frame(layer.plane.size, values), None)?;
        }
        Ok(all)
    }
}

/// How far the first and the last crossing of a level are apart, in steps between values.
pub fn between_edges(values: &[f64], level: f64) -> Option<f64> {
    let crossings = values.windows(2).enumerate().filter_map(|(i, w)| {
        let [a, b] = [w[0], w[1]];
        ((a < level) != (b < level)).then(|| i as f64 + (level - a) / (b - a))
    });
    let all: Vec<f64> = crossings.collect();
    (all.len() >= 2).then(|| all[all.len() - 1] - all[0])
}
