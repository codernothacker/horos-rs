//! Beyond the ends of a series, and to other series.

use super::arranged::Arranged;
use super::mouse::Scrolling;
use super::{Content, StudyView, Tile, is_shown};
use crate::tasks::Services;
use viewer_engine::Command;
use viewer_library::{SeriesId, SeriesRow};

/// Fewer images than this do not go round, as in Horos.
const ROUND: usize = 4;

/// Often one image each, so that the wheel would do nothing. As in Horos.
const PROJECTIONS: [&str; 6] = ["CR", "MG", "RF", "DR", "DX", "OT"];

impl Content {
    /// The step that reaches the end of the series stops there, and only the one after it goes
    /// on.
    fn step(&mut self, by: i64, round: bool) {
        let around = round && self.is_at_end(by > 0) && self.viewport.frame_count() >= ROUND;
        self.apply(match around {
            true if by > 0 => Command::GoTo(0),
            true => Command::GoTo(usize::MAX),
            false => Command::Scroll(by),
        });
    }

    /// After the wheel was turned over the image.
    pub(super) fn take_steps(&mut self, round: bool) {
        match std::mem::take(&mut self.steps) {
            0 => {}
            by => self.step(by, round),
        }
    }

    fn is_at_end(&self, forward: bool) -> bool {
        let last = self.viewport.frame_count().saturating_sub(1);
        self.viewport.state().frame == if forward { last } else { 0 }
    }
}

impl StudyView {
    /// One or more images on in a tile, by the wheel or a key.
    pub(super) fn step(&mut self, tile: usize, by: i64, how: Scrolling, services: Services) {
        let Some(content) = self.tiles.get_mut(tile).and_then(Tile::content_mut) else {
            return;
        };
        let forward = by > 0;
        let single = PROJECTIONS.contains(&content.row.modality.as_str());
        // All phases side by side are one series.
        if (how.next_series || how.next_projection && single)
            && content.is_at_end(forward)
            && !content.held
            && let Some(next) = self.series_after(tile, forward, true)
        {
            self.show_series(tile, next, services);
            if let Some(Tile::Waiting(request, _)) = self.tiles.get(tile) {
                let request = Some(*request);
                match forward {
                    true => self.steps_on = request,
                    false => self.from_the_end = request,
                }
            }
        } else if let Some(content) = self.tiles[tile].content_mut() {
            content.step(by, how.round);
        }
    }

    pub(super) fn take_steps(&mut self, how: Scrolling, services: Services) {
        for i in 0..self.tiles.len() {
            let content = self.tiles[i].content_mut();
            let by = content.map_or(0, |c| std::mem::take(&mut c.steps));
            if by != 0 {
                self.step(i, by, how, services);
            }
        }
    }

    /// The series after or before that of a tile, in the order of the list. The phases that a
    /// tile shows are one series, also when the library has them apart. `quietly` stops at
    /// images of somebody else.
    pub(super) fn series_after(
        &self,
        tile: usize,
        forward: bool,
        quietly: bool,
    ) -> Option<SeriesId> {
        let shown: Vec<&SeriesRow> = self.series.iter().filter(|s| is_shown(s)).collect();
        let now = self.tile_series(tile)?;
        // A part of a series, or several as one, stand where their series are.
        let own = Arranged::of(now).and_then(|a| a.end(forward));
        let now = own.unwrap_or(now);
        let at = shown.iter().position(|s| s.id == now)?;
        let time = self.tiles[tile].content().and_then(|c| c.key_images.time());
        let phase = |s: &&&SeriesRow| time.is_some_and(|t| t.has_series(s.id));
        let next = if forward {
            shown[at + 1..].iter().find(|s| !phase(s))
        } else {
            shown[..at].iter().rev().find(|s| !phase(s))
        }?;
        let whose = |s: &SeriesRow| {
            let from = s.merged_from.as_ref().filter(|m| m.other_patient);
            from.map(|m| m.study.id)
        };
        (!quietly || whose(next) == whose(shown[at])).then_some(next.id)
    }

    /// As many series on as there are tiles. The last ones fill all tiles, as in Horos.
    pub fn show_next_series(&mut self, forward: bool, services: Services) {
        if self.enlarged.is_some() || self.tiles.len() == 1 {
            let tile = self.enlarged.unwrap_or(self.active);
            if let Some(next) = self.series_after(tile, forward, false) {
                self.show_series(tile, next, services);
            }
            return;
        }
        let ids = self.series.iter().filter(|s| is_shown(s)).map(|s| s.id);
        let ids: Vec<SeriesId> = ids.collect();
        let first = self.tiles.iter().find_map(Tile::series);
        let Some(at) = first.and_then(|id| ids.iter().position(|i| *i == id)) else {
            return;
        };
        let tiles = self.tiles.len();
        let last = ids.len().saturating_sub(tiles);
        let to = if forward {
            (at + tiles < ids.len()).then(|| (at + tiles).min(last))
        } else {
            (at > 0).then(|| at.saturating_sub(tiles))
        };
        if let Some(to) = to {
            for (tile, id) in ids[to..].iter().take(tiles).enumerate() {
                self.show_series(tile, *id, services);
            }
        }
    }
}
