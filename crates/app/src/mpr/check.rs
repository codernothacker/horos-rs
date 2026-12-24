//! What `--flow` and the tests ask a window about.

use super::gpu::{display, plain_frame};
use super::look::CLUTS;
use super::scene::Scene;
use viewer_mpr::View;
use viewer_render::{Clut, reference};
use viewer_types::Frame;

/// A view on the screen and what should be there.
pub struct Expected {
    pub view: View,
    /// Left, top, width and height in screen pixels.
    pub place: [u32; 4],
    /// Row by row, 0 to 1, from the reference on the CPU.
    pub pixels: Vec<[f64; 3]>,
}

impl Scene {
    /// Every view on screen as the CPU computes it from the volume in main memory. Lines and
    /// text on top are not included.
    pub fn expected(&self) -> Result<Vec<Expected>, String> {
        let looks = self.looks().ok_or("nothing is shown")?;
        let tables = [false, true].map(|over| {
            let tables = CLUTS.iter().map(|c| c.table(over));
            tables.collect::<Vec<_>>()
        });
        let mut all = Vec::new();
        for (view, place) in &self.places {
            let picture = &self.pictures[*view as usize];
            let wanted = picture.wanted().ok_or("a view has no picture")?;
            if !picture.is_full() {
                return Err("a view shows a draft".into());
            }
            let volumes = self.volumes();
            let mut frames: Vec<Frame> = Vec::new();
            for (layer, volume) in wanted.layers.iter().zip(volumes) {
                let values =
                    reference::reslice(volume.volume(), &layer.plane, &layer.slab, layer.outside)
                        .map_err(|e| e.to_string())?;
                let values = values.into_iter().map(|v| v as f32).collect();
                frames.push(plain_frame(layer.plane.size, values));
            }
            let [_, _, width, height] = *place;
            let clut = |i: usize, over: bool| -> &Clut { &tables[usize::from(over)][i] };
            let params = display(&frames, [width, height], &looks, clut);
            let params = params.ok_or("nothing is shown")?;
            all.push(Expected {
                view: *view,
                place: *place,
                pixels: reference::render(&params, [width, height]).map_err(|e| e.to_string())?,
            });
        }
        Ok(all)
    }
}
