//! Tiles of a study that follow each other, and what they show of each other.

use super::{Content, Settings, StudyView, Tile};
use serde::{Deserialize, Serialize};
use viewer_engine::{
    CursorHit, FrameLoader, FrameSync, Line, Refusal, SpaceRules, SyncPeer, SyncSettings,
    ViewState, locate_point, reference_lines, sync_frame, sync_viewport,
};
use viewer_library::SeriesId;
use viewer_types::Vec3;

/// What images that scroll together have in common.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncBy {
    /// The place in the patient.
    #[default]
    Position,
    /// The number of the image, as it is written on it.
    Number,
    /// The part of the series that is above it.
    Ratio,
    /// The number of images since they were linked.
    Relative,
}

impl SyncBy {
    pub const ALL: [Self; 4] = [Self::Position, Self::Number, Self::Ratio, Self::Relative];

    pub fn name(self) -> &'static str {
        match self {
            Self::Position => "Same Position in the Patient",
            Self::Number => "Same Image Number",
            Self::Ratio => "Same Ratio of the Series",
            Self::Relative => "Relative to the Images Shown Now",
        }
    }

    /// To be written on the images that follow, the short form before the comma. They need not show the same place.
    fn told(self) -> Option<&'static str> {
        Some(match self {
            Self::Position => return None,
            Self::Number => "Follows by number, not by position",
            Self::Ratio => "Follows by ratio, not by position",
            Self::Relative => "Follows by steps, not by position",
        })
    }

    /// `began` are the images that source and target showed when they were linked. They can lie
    /// before the first one.
    fn mode(self, began: [Option<i64>; 2]) -> FrameSync {
        match (self, began) {
            (Self::Position, _) => FrameSync::Position,
            (Self::Number, _) => FrameSync::Index,
            (Self::Ratio, _) => FrameSync::Proportional,
            (Self::Relative, [Some(source), Some(target)]) => {
                let before = source.min(target).min(0);
                let [source, target] = [source, target].map(|i| (i - before) as usize);
                FrameSync::Relative { source, target }
            }
            (Self::Relative, _) => FrameSync::Off,
        }
    }
}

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

pub const FOLLOWS: &str = "Follows ";

/// Of several [`Marks::refused`]. A tile that does not follow at all comes before one that only
/// follows in another way.
pub fn most_important<'a>(refused: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    refused.min_by_key(|text| text.starts_with(FOLLOWS))
}

/// Of [`Marks::refused`], for where there is little room.
pub fn in_short(refused: &str) -> &str {
    match refused.split_once(',') {
        Some((words, _)) if refused.starts_with(FOLLOWS) => words,
        _ => "Not linked",
    }
}

/// On top of a tile.
#[derive(Debug, Default)]
pub struct Marks {
    /// The place of the active tile, on each image of this one: the number of the image in the
    /// tile, the line, and whether it is that of the current slice.
    pub lines: Vec<(usize, Line, bool)>,
    /// The point that the user holds the pointer on.
    pub point: Option<CursorHit>,
    /// Why the tile does not follow the active one, or how, when that is not by the place in
    /// the patient. Then it begins with [`FOLLOWS`].
    pub refused: Option<String>,
}

const RULES: SpaceRules = SpaceRules {
    any_study: false,
    any_frame_of_reference: false,
    parallel_tolerance: 0.1,
    max_distance: None,
};

/// For images that are counted. The user has chosen that, also for series that lie elsewhere in
/// the patient or in another direction.
const COUNTED: SpaceRules = SpaceRules {
    any_study: true,
    any_frame_of_reference: true,
    parallel_tolerance: 4.0,
    max_distance: None,
};

/// Each image has its own window, as in Horos.
const OWN_WINDOW: [&str; 2] = ["CR", "NM"];
/// Projections of the same part, each with its own size, as in Horos.
const OWN_ZOOM: [&str; 5] = ["CR", "DR", "DX", "RF", "XA"];

/// Of the modalities of two series.
fn windows_go_together(a: &str, b: &str) -> bool {
    a == b && !OWN_WINDOW.contains(&a)
}

fn zooms_go_together(a: &str, b: &str) -> bool {
    !(OWN_ZOOM.contains(&a) && OWN_ZOOM.contains(&b))
}

/// Without what these two do not share, although it is linked.
fn shared(from: &Content, to: &Content, changed: Changed) -> Changed {
    let [a, b] = [from, to].map(|c| c.row.modality.as_str());
    let colours = |c: &Content| c.viewport.state().clut.clone();
    let subtracted = |c: &Content| c.changes.mask.is_some();
    let alike = colours(from) == colours(to) && subtracted(from) == subtracted(to);
    Changed {
        window: changed.window && alike && windows_go_together(a, b),
        view: changed.view && zooms_go_together(a, b),
        ..changed
    }
}

impl StudyView {
    /// Remembers from which images the tiles are counted. A tile that got another series since
    /// then is counted from what it shows now.
    fn count_from_here(&mut self, settings: &Settings) {
        let relative = settings.sync_position && settings.sync_by == SyncBy::Relative;
        let active = self.active;
        let (first, last) = self.tiles.split_at(active.min(self.tiles.len()));
        let mut known = last.iter().chain(first).filter_map(Tile::content);
        let moved = known.find_map(|c| Some(c.frame() - c.linked_at?));
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            let now = content.frame() - moved.unwrap_or(0);
            content.linked_at = relative.then(|| content.linked_at.unwrap_or(now));
        }
    }

    /// Relative to what is shown now, also when that was chosen before.
    pub fn sync_by(&mut self, by: SyncBy, settings: &mut Settings) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.linked_at = None;
        }
        settings.sync_by = by;
        settings.sync_position = true;
        self.count_from_here(settings);
    }

    /// Lets the other tiles follow what the user did to one since the last time. Those whose
    /// positions are still being read follow later.
    pub(super) fn follow(&mut self, settings: &Settings, loader: &FrameLoader) {
        self.count_from_here(settings);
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
            if source.row.id == follow.series
                && !follow_now(source, target, follow.changed, settings.sync_by)
            {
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

    /// Tiles with this series go to the image at a point of the patient, and with `linked` also
    /// those of other series that lie in the same coordinates. Where the point is beside all
    /// images, a tile stays as it is.
    pub fn go_to_point(&mut self, series: SeriesId, point: Vec3, linked: bool) {
        let placed = |c: &&Content| c.is_placed();
        let mut contents = self.tiles.iter().filter_map(Tile::content).filter(placed);
        let Some(source) = contents.find(|c| c.row.id == series) else {
            return;
        };
        let source = source.geometry();
        for target in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            if !target.is_placed() || !(linked || target.row.id == series) {
                continue;
            }
            let current = target.viewport.state().frame;
            let place = locate_point(point, &source, &target.geometry(), current, &RULES);
            if let Ok(hit) = place {
                target.stop();
                target.go_to(hit.index);
            }
        }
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
        let counted = tile != self.active && settings.sync_position && !(of.held && on.held);
        let told = settings.sync_by.told().filter(|_| counted);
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
        if settings.sync_position && settings.sync_by == SyncBy::Position {
            refused(FrameSync::Position).map(&mut refuse);
        }
        if settings.sync_zoom {
            // Asks only whether the planes are parallel.
            refused(FrameSync::Index).map(&mut refuse);
        }
        // Nobody expects a PET to have the window of the CT beside it.
        let alike = of.row.modality == on.row.modality;
        if settings.sync_window && alike && !of.same_unit(on) {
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
        if marks.refused.is_none() {
            let why = (!reasons.is_empty()).then(|| reasons.join("; "));
            // Images that are counted follow all the same.
            marks.refused = match (told, why) {
                (Some(told), Some(why)) => Some(format!("{told}. Not all is linked: {why}")),
                (Some(told), None) => Some(told.into()),
                (None, why) => why.map(|why| format!("Not linked: {why}")),
            };
        }
        marks
    }
}

/// False while the positions are being read.
fn follow_now(source: &Content, target: &mut Content, changed: Changed, by: SyncBy) -> bool {
    if !source.is_placed() || !target.is_placed() {
        return false;
    }
    let (from, to) = (source.geometry(), target.geometry());
    let mut changed = shared(source, target, changed);
    // All phases of one series are side by side and show the same place.
    if by != SyncBy::Position && !(source.held && target.held) {
        // One that plays by itself goes on.
        if std::mem::take(&mut changed.frame) && !target.playing() {
            let [at, now] = [&source.viewport, &target.viewport].map(|v| v.state().frame);
            let mode = by.mode([source.linked_at, target.linked_at]);
            if let Ok(frame) = sync_frame(mode, &COUNTED, &from, at, &to, now) {
                target.go_to(frame);
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `ViewerController propagateSettingsToViewer:` and the defaults of Horos 4.0.1.
    #[test]
    fn the_exceptions_are_those_of_horos() {
        for modality in ["CT", "MR", "PT", "MG", "US", "DX", "XA"] {
            assert!(windows_go_together(modality, modality), "{modality}");
        }
        for (a, b) in [("CR", "CR"), ("NM", "NM"), ("PT", "CT"), ("CT", "MR")] {
            assert!(!windows_go_together(a, b), "{a} {b}");
        }
        for (a, b) in [("CT", "PT"), ("MR", "MR"), ("MG", "MG"), ("CR", "CT")] {
            assert!(zooms_go_together(a, b), "{a} {b}");
        }
        for (a, b) in [("CR", "CR"), ("DX", "CR"), ("XA", "RF"), ("DR", "DR")] {
            assert!(!zooms_go_together(a, b), "{a} {b}");
        }
    }

    #[test]
    fn what_was_saved_stays_and_new_users_have_it_on() {
        let new = Settings::default();
        assert!(new.sync_window && new.sync_zoom);
        let saved = r#"{"sync_window": false, "sync_zoom": false}"#;
        let saved: Settings = serde_json::from_str(saved).unwrap();
        assert!(!saved.sync_window && !saved.sync_zoom && saved.sync_position);
    }
}
