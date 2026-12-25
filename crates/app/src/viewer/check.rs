//! What `--flow` asks a view about, so that it need not know how a view is made.

use super::cell::overlay_scale;
use super::cine::Player;
use super::gpu::{Above, OVERLAY, display, table_name, without_gaps};
use super::{State, StudyView, Tile};
use crate::mpr::look::CLUTS;
use serde::Serialize;
use viewer_engine::color_table;
use viewer_render::Clut;
use viewer_types::Frame;

/// What a tile shows. Holds no patient data.
#[derive(Clone, Debug, Default, Serialize)]
pub struct TileRecord {
    pub images: usize,
    /// From 1, as on screen.
    pub image: usize,
    pub shown: Option<usize>,
    pub window: Option<[f64; 2]>,
    pub state: String,
    /// It cannot be shown.
    pub failed: bool,
    /// Lines of the active tile on this one.
    pub lines: usize,
    /// Why it does not follow the active tile.
    pub refused: Option<String>,
    /// Images per second that really come on screen, while it plays.
    pub rate: Option<f64>,
}

/// A place on the screen and what should be there.
pub struct Expected {
    /// From 1, as are the images.
    pub tile: usize,
    pub image: usize,
    /// Columns and rows of the image.
    pub size: [u32; 2],
    /// Left, top, width and height in screen pixels.
    pub place: [u32; 4],
    /// Row by row, 0 to 1, from the reference on the CPU.
    pub pixels: Vec<[f64; 3]>,
    /// The rows, in points from the top, where the faults of a video and the kind of a
    /// thick slab are written. They stay on the screen without annotations too.
    pub notice: Option<[f32; 2]>,
}

impl StudyView {
    pub fn record(&self) -> Vec<TileRecord> {
        let contents = self.tiles.iter().filter_map(Tile::content);
        contents
            .map(|c| {
                let state = c.state();
                TileRecord {
                    images: c.viewport.frame_count(),
                    image: c.viewport.state().frame + 1,
                    shown: c.shown().map(|(i, _)| i + 1),
                    window: c
                        .viewport
                        .windowing()
                        .map(|w| [w.window.center, w.window.width]),
                    failed: matches!(state, State::Failed(_)),
                    lines: c.marks.lines.len(),
                    refused: c.marks.refused.clone(),
                    rate: c
                        .player
                        .as_ref()
                        .filter(|p| p.playing())
                        .and_then(Player::real_rate),
                    state: match state {
                        // Reasons do not name patients, see `LoadError`.
                        State::Failed(reason) => format!("failed: {reason}"),
                        state => format!("{state:?}"),
                    },
                }
            })
            .collect()
    }

    /// Every image on screen as the CPU draws it, with the settings of its tile. Text and
    /// lines on top of the images are not included.
    pub fn expected(&self) -> Result<Vec<Expected>, String> {
        let mut all = Vec::new();
        for (n, tile) in self.tiles.iter().enumerate() {
            let Some(content) = tile.content().filter(|c| c.settled()) else {
                continue;
            };
            for cell in content.cells() {
                let [_, _, width, height] = cell.place;
                let size = [width, height].map(f64::from);
                let (Some(shown), Some(viewport)) =
                    (cell.on_screen(), cell.viewport(&content.viewport, size))
                else {
                    continue;
                };
                let frame: Frame = without_gaps(&shown.frame);
                let table = table_name(&viewport).and_then(color_table);
                let table = table.map(|t| Clut(*t));
                let reduce = overlay_scale(&viewport);
                let overlay = shown.frame.overlay_image(reduce, OVERLAY);
                let overlay = overlay.as_ref().filter(|_| cell.shows_overlay());
                let lines = overlay.map(|o| Above::Lines(o, reduce));
                // A flattened one is in the pixels already.
                let over = content
                    .over()
                    .filter(|_| content.changes.flat.is_none() && content.less().is_none());
                let fused = cell.fused(over);
                let clut = fused.as_ref().map(|f| CLUTS[f.look.clut].table(f.table));
                let slice = cell.slice();
                let layer = match (slice.and_then(|s| s.frame.as_ref()), &fused, &clut) {
                    (Some(frame), Some(fused), Some(clut)) => {
                        Some(Above::Fused(frame, clut, fused))
                    }
                    _ if slice.is_some() => None,
                    _ => lines,
                };
                let params = display(&viewport, &frame, table.as_ref(), layer);
                let params = params.ok_or("nothing to compare")?;
                all.push(Expected {
                    tile: n + 1,
                    image: shown.index + 1,
                    size: [frame.width, frame.height],
                    place: cell.place,
                    pixels: viewer_render::reference::render(&params, [width, height])
                        .map_err(|e| e.to_string())?,
                    notice: cell.notice,
                });
            }
        }
        Ok(all)
    }
}
