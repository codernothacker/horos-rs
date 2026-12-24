//! Keeping viewports in step.

use crate::source::FrameHeader;
use crate::spatial::{Refusal, SeriesGeometry, SpaceRules, nearest};
use crate::viewport::{Command, Viewport, WindowChoice};

/// How the frame of one viewport follows another.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum FrameSync {
    Off,
    /// The slice nearest to the source slice along the normal.
    #[default]
    Position,
    /// As `Position`, after adding a distance in mm along the source normal. For series
    /// that the user aligned by hand; see also [`SpaceRules::any_frame_of_reference`].
    PositionOffset(f64),
    /// The same frame number.
    Index,
    /// The same fraction of the series; first and last frames correspond.
    Proportional,
    /// The same number of steps from a pair of frames that correspond. Record the pair when
    /// the mode is switched on.
    Relative {
        source: usize,
        target: usize,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SyncSettings {
    pub frame: FrameSync,
    pub window: bool,
    /// Zoom in mm and pan in patient space.
    pub zoom_pan: bool,
    pub rules: SpaceRules,
}

/// Frame of `target` that corresponds to `source_index`. `current` is the frame `target`
/// shows now; it decides between frames at the same position.
///
/// Every mode needs [`SpaceRules::check`] to pass, and refuses planes that are not parallel.
/// Frames without a position can be synchronised by the modes that count frames.
pub fn sync_frame(
    mode: FrameSync,
    rules: &SpaceRules,
    source: &SeriesGeometry,
    source_index: usize,
    target: &SeriesGeometry,
    current: usize,
) -> Result<usize, Refusal> {
    let count = target.slices.len();
    if mode == FrameSync::Off {
        return Err(Refusal::Off);
    }
    if count == 0 || source_index >= source.slices.len() {
        return Err(Refusal::Empty);
    }
    rules.check(source, target)?;
    let offset = match mode {
        FrameSync::PositionOffset(mm) => mm,
        _ => 0.0,
    };
    let last = count - 1;
    let index = match mode {
        FrameSync::Index => source_index.min(last),
        FrameSync::Proportional => {
            let steps = (source.slices.len() - 1).max(1);
            (source_index as f64 / steps as f64 * last as f64).round() as usize
        }
        FrameSync::Relative {
            source: from,
            target: to,
        } => {
            let index = to as i128 + source_index as i128 - from as i128;
            index.clamp(0, last as i128) as usize
        }
        FrameSync::Off | FrameSync::Position | FrameSync::PositionOffset(_) => {
            let from = *source.slice(source_index).ok_or(Refusal::NoGeometry)?;
            if target.slices.iter().all(Option::is_none) {
                return Err(Refusal::NoGeometry);
            }
            let (center, normal) = (from.center(), from.normal());
            let point = std::array::from_fn(|i| center[i] + offset * normal[i]);
            let candidates = target
                .parallel(from, rules.parallel_tolerance)
                .map(|(i, s)| (i, s.distance(point)));
            let (index, distance) = nearest(candidates, current).ok_or(Refusal::NotParallel)?;
            rules.check_distance(target, index, distance)?;
            return Ok(index);
        }
    };
    match (source.slice(source_index), target.slice(index)) {
        (Some(a), Some(b)) if a.angle_to(b) > rules.parallel_tolerance => Err(Refusal::NotParallel),
        _ => Ok(index),
    }
}

/// One side of [`sync_viewport`].
#[derive(Clone, Copy, Debug)]
pub struct SyncPeer<'a> {
    pub geometry: &'a SeriesGeometry,
    /// Header of the current frame, for its modality and unit.
    pub header: &'a FrameHeader,
}

/// What [`sync_viewport`] did. `Err` leaves that part of the target as it was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncOutcome {
    /// The new frame of the target.
    pub frame: Result<usize, Refusal>,
    pub window: Result<(), Refusal>,
    pub zoom_pan: Result<(), Refusal>,
}

/// Makes `target` follow `source`. The change is not added to the target's undo history.
///
/// The window is copied between equal modalities and units only. Zoom and pan keep the same
/// mm per screen pixel and the same patient position in the middle of the view. Flips and
/// rotation are not touched.
///
/// Call it for the viewports other than the one the user changed, never in response to its
/// own effect.
pub fn sync_viewport(
    settings: &SyncSettings,
    source: &Viewport,
    source_peer: SyncPeer,
    target: &mut Viewport,
    target_peer: SyncPeer,
) -> SyncOutcome {
    let frame = sync_frame(
        settings.frame,
        &settings.rules,
        source_peer.geometry,
        source.state().frame,
        target_peer.geometry,
        target.state().frame,
    );
    if let Ok(index) = frame {
        target.apply_unrecorded(Command::GoTo(index));
    }
    SyncOutcome {
        frame,
        window: if settings.window {
            sync_window(source, source_peer.header, target, target_peer.header)
        } else {
            Err(Refusal::Off)
        },
        zoom_pan: if settings.zoom_pan {
            sync_zoom_pan(&settings.rules, source, source_peer, target, target_peer)
        } else {
            Err(Refusal::Off)
        },
    }
}

pub(crate) fn sync_window(
    source: &Viewport,
    from: &FrameHeader,
    target: &mut Viewport,
    to: &FrameHeader,
) -> Result<(), Refusal> {
    let windowing = source.windowing().ok_or(Refusal::DifferentUnit)?;
    let color = target.image().is_some_and(|i| i.range.is_none());
    if from.file.modality != to.file.modality || from.unit != to.unit || color {
        return Err(Refusal::DifferentUnit);
    }
    target.apply_unrecorded(Command::SetWindow(WindowChoice::Fixed(windowing)));
    target.apply_unrecorded(Command::SetInvert(source.state().invert));
    Ok(())
}

fn sync_zoom_pan(
    rules: &SpaceRules,
    source: &Viewport,
    from: SyncPeer,
    target: &mut Viewport,
    to: SyncPeer,
) -> Result<(), Refusal> {
    rules.check(from.geometry, to.geometry)?;
    let slice = |v: &Viewport, p: SyncPeer| {
        p.geometry
            .slice(v.state().frame)
            .copied()
            .ok_or(Refusal::NoGeometry)
    };
    let (a, b) = (slice(source, from)?, slice(target, to)?);
    if a.angle_to(&b) > rules.parallel_tolerance {
        return Err(Refusal::NotParallel);
    }
    let view = source.free_view().ok_or(Refusal::NoGeometry)?;
    let middle = a.plane.pixel_to_patient(view.center[0], view.center[1]);
    let (c, r, _) = b.plane.patient_to_pixel(middle);
    // A limb scanned next to another one would be moved out of sight.
    if !b.contains([c, r]) {
        return Err(Refusal::OutsideImage);
    }
    let zoom = view.zoom * b.plane.col_spacing / a.plane.col_spacing;
    target.follow_view(zoom, [c, r], b.size);
    Ok(())
}
