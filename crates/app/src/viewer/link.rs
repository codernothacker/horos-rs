//! Tiles of a study that follow each other, and what they show of each other.

use super::{Content, Settings, StudyView, Tile};
use viewer_engine::{
    CursorHit, FrameLoader, FrameSync, Line, Refusal, SpaceRules, SyncPeer, SyncSettings,
    ViewState, locate_point, reference_lines, sync_frame, sync_viewport,
};
use viewer_library::SeriesId;
use viewer_types::Vec3;

/// What the user changed in a tile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub frame: bool,
    pub window: bool,
    /// Zoom and pan.
    pub view: bool,
    /// Of a series in time.
    pub phase: bool,
}

impl Changed {
    pub const NOTHING: Self = Self {
        frame: false,
        window: false,
        view: false,
        phase: false,
    };

    pub const ALL: Self = Self {
        frame: true,
        window: true,
        view: true,
        phase: false,
    };

    pub fn between(old: &ViewState, new: &ViewState) -> Self {
        Self {
            frame: old.frame != new.frame,
            window: old.window != new.window || old.invert != new.invert,
            view: old.zoom != new.zoom || old.center != new.center,
            phase: false,
        }
    }

    pub fn or(self, other: Self) -> Self {
        Self {
            frame: self.frame || other.frame,
            window: self.window || other.window,
            view: self.view || other.view,
            phase: self.phase || other.phase,
        }
    }

    /// Only what the settings link.
    fn linked(self, settings: &Settings) -> Self {
        Self {
            frame: self.frame && settings.sync_position,
            window: self.window && settings.sync_window,
            view: self.view && settings.sync_zoom,
            phase: self.phase && settings.sync_position,
        }
    }
}

/// A tile, by its place and series, that another one is to follow, and in what.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    tile: usize,
    series: SeriesId,
    changed: Changed,
}

/// On top of a tile.
#[derive(Debug, Default)]
pub struct Marks {
    /// The place of the active tile, on each image of this one: the number of the image in the
    /// tile, the line, and whether it is that of the current slice.
    pub lines: Vec<(usize, Line, bool)>,
    /// The point that the user holds the pointer on.
    pub point: Option<CursorHit>,
    /// Why the tile does not follow the active one.
    pub refused: Option<String>,
}

const RULES: SpaceRules = SpaceRules {
    any_study: false,
    any_frame_of_reference: false,
    parallel_tolerance: 0.1,
    max_distance: None,
};

impl StudyView {
    /// Lets the other tiles follow what the user did to one since the last time. Those whose
    /// positions are still being read follow later.
    pub(super) fn follow(&mut self, settings: &Settings, loader: &FrameLoader) {
        let contents = || self.tiles.iter().filter_map(Tile::content);
        let film = contents().any(Content::plays_phases);
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.phases.led &= film;
        }
        for i in 0..self.tiles.len() {
            let Some(source) = self.tiles[i].content_mut() else {
                continue;
            };
            let changed = std::mem::take(&mut source.changed);
            if changed == Changed::NOTHING {
                continue;
            }
            source.follow = None;
            self.pairing.tell(i, source.row.id, changed);
            let (series, held) = (source.row.id, source.held);
            for (j, tile) in self.tiles.iter_mut().enumerate() {
                if let Some(target) = tile.content_mut().filter(|_| i != j) {
                    // All phases of one series are one picture.
                    let linked = if held && target.held {
                        Changed {
                            phase: false,
                            ..changed
                        }
                    } else {
                        changed.linked(settings)
                    };
                    if linked == Changed::NOTHING {
                        continue;
                    }
                    let before = target.follow.filter(|f| (f.tile, f.series) == (i, series));
                    target.follow = Some(Follow {
                        tile: i,
                        series,
                        changed: before.map_or(linked, |f| f.changed.or(linked)),
                    });
                }
            }
        }
        for j in 0..self.tiles.len() {
            let Some(mut follow) = self.tiles[j].content_mut().and_then(|c| c.follow.take()) else {
                continue;
            };
            let Ok([source, target]) = self.tiles.get_disjoint_mut([follow.tile, j]) else {
                continue;
            };
            let (Some(source), Some(target)) = (source.content(), target.content_mut()) else {
                continue;
            };
            if follow.changed.phase && source.row.id == follow.series {
                target.follow_phase(source, loader);
                follow.changed.phase = false;
            }
            if source.row.id == follow.series && !follow_now(source, target, follow.changed) {
                target.follow = Some(follow);
            }
        }
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.phases.from = None;
        }
    }

    /// The same point of the patient in all tiles, while the pointer rests on one of them.
    /// `None` for tiles where nothing is to be shown.
    pub(super) fn show_point(
        &mut self,
        tile: usize,
        at: Option<(CursorHit, Vec3)>,
    ) -> Vec<Option<Result<CursorHit, Refusal>>> {
        let mut found = vec![None; self.tiles.len()];
        let Some((hit, point)) = at else {
            // Not on the image, or an image without a position.
            return found;
        };
        for (i, found) in found.iter_mut().enumerate() {
            if i == tile {
                *found = Some(Ok(hit));
                continue;
            }
            let Ok([source, target]) = self.tiles.get_disjoint_mut([tile, i]) else {
                continue;
            };
            let (Some(source), Some(target)) = (source.content(), target.content_mut()) else {
                continue;
            };
            if !source.is_placed() || !target.is_placed() {
                continue;
            }
            let current = target.viewport.state().frame;
            let place = locate_point(
                point,
                &source.geometry(),
                &target.geometry(),
                current,
                &RULES,
            );
            if let Ok(hit) = &place {
                target.stop();
                target.go_to(hit.index);
            }
            *found = Some(place);
        }
        found
    }

    /// What a tile shows of the active one.
    pub(super) fn marks(
        &self,
        tile: usize,
        point: Option<&Result<CursorHit, Refusal>>,
        settings: &Settings,
    ) -> Marks {
        let mut marks = Marks::default();
        match point {
            Some(Ok(hit)) => marks.point = Some(*hit),
            Some(Err(refusal)) => marks.refused = Some(format!("Point not shown: {refusal}")),
            None => {}
        }
        let content = |i: usize| self.tiles.get(i).and_then(Tile::content);
        let (Some(of), Some(on)) = (content(self.active), content(tile)) else {
            return marks;
        };
        // Until all positions are known, the answers can be wrong.
        if tile == self.active || !of.is_placed() || !on.is_placed() {
            return marks;
        }
        let mut reasons: Vec<String> = Vec::new();
        let mut refuse = |refusal: Refusal| {
            let text = refusal.to_string();
            if !reasons.contains(&text) {
                reasons.push(text);
            }
        };
        let (from, to) = (of.geometry(), on.geometry());
        let (shown, current) = (of.viewport.state().frame, on.viewport.state().frame);
        let refused = |mode| sync_frame(mode, &RULES, &from, shown, &to, current).err();
        if settings.sync_position {
            refused(FrameSync::Position).map(&mut refuse);
        }
        if settings.sync_zoom {
            // Asks only whether the planes are parallel.
            refused(FrameSync::Index).map(&mut refuse);
        }
        if settings.sync_window && !of.same_unit(on) {
            refuse(Refusal::DifferentUnit);
        }
        if settings.reference_lines && settings.annotations {
            // Of the image that is really on screen.
            let shown = of.shown().map_or(shown, |s| s.0);
            for (cell, frame) in on.frames_on_screen() {
                match reference_lines(&to, frame, &from, shown, &RULES) {
                    Ok(lines) => {
                        let ends = [lines.first, lines.last].into_iter().flatten();
                        let ends = ends.filter(|_| settings.reference_ends);
                        marks.lines.extend(ends.map(|l| (cell, l, false)));
                        marks.lines.extend(lines.current.map(|l| (cell, l, true)));
                    }
                    Err(refusal) => refuse(refusal),
                }
            }
        }
        if marks.refused.is_none() && !reasons.is_empty() {
            marks.refused = Some(format!("Not linked: {}", reasons.join("; ")));
        }
        marks
    }
}

/// False while the positions are being read.
fn follow_now(source: &Content, target: &mut Content, changed: Changed) -> bool {
    if !source.is_placed() || !target.is_placed() {
        return false;
    }
    let (from, to) = (source.geometry(), target.geometry());
    // Without a header there is nothing to compare.
    if let (Some(from_header), Some(to_header)) = (source.header(), target.header()) {
        let settings = SyncSettings {
            // One that plays by itself goes on.
            frame: if changed.frame && !target.playing() {
                FrameSync::Position
            } else {
                FrameSync::Off
            },
            window: changed.window,
            zoom_pan: changed.view,
            rules: RULES,
        };
        let before = target.viewport.state().clone();
        // Refusals are shown by `marks` for as long as they last.
        sync_viewport(
            &settings,
            &source.viewport,
            SyncPeer {
                geometry: &from,
                header: &from_header,
            },
            &mut target.viewport,
            SyncPeer {
                geometry: &to,
                header: &to_header,
            },
        );
        target.changed_from(&before);
    }
    true
}
