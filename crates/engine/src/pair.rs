//! Two studies that follow each other, for example one patient earlier and now.
//!
//! Positions of different studies can only be compared in one frame of reference. In all other
//! cases the user says which two images show the same place, and from there on only distances
//! along the normal count.

use crate::reference::{ReferenceLines, reference_lines};
use crate::source::FrameHeader;
use crate::spatial::{Refusal, SeriesGeometry, Slice, SpaceRules, nearest};
use crate::sync::{FrameSync, SyncOutcome, SyncPeer, sync_frame, sync_window};
use crate::viewport::{Command, Viewport};
use viewer_types::{Vec3, dot};

/// Between studies, but only in one frame of reference.
const RULES: SpaceRules = SpaceRules {
    any_study: true,
    any_frame_of_reference: false,
    parallel_tolerance: 0.1,
    max_distance: None,
};

/// A point on an image, and the unit normal there, in the patient coordinates of its study.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub point: Vec3,
    pub normal: Vec3,
}

/// Two images, one of each study, that show the same place according to the user.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandMatch {
    from: Place,
    to: Place,
}

impl HandMatch {
    /// The pixels are those in the middle of the two views. They are taken as the same point
    /// when zoom and pan are linked.
    pub fn of_images(from: (&Slice, [f64; 2]), to: (&Slice, [f64; 2])) -> Result<Self, Refusal> {
        let place = |(slice, [column, row]): (&Slice, [f64; 2])| Place {
            point: slice.plane.pixel_to_patient(column, row),
            normal: slice.normal(),
        };
        Self::of_places(place(from), place(to))
    }

    /// Also for places that were saved.
    pub fn of_places(from: Place, to: Place) -> Result<Self, Refusal> {
        let sane = |p: &Place| {
            let finite = p.point.iter().chain(&p.normal).all(|v| v.is_finite());
            finite && (dot(p.normal, p.normal) - 1.0).abs() < 1e-3
        };
        if !sane(&from) || !sane(&to) {
            return Err(Refusal::NoGeometry);
        }
        if angle(from.normal, to.normal) > RULES.parallel_tolerance {
            return Err(Refusal::NotParallel);
        }
        Ok(Self { from, to })
    }

    /// Of the first and the second study.
    pub fn places(&self) -> [Place; 2] {
        [self.from, self.to]
    }

    /// The same match, seen from the other study.
    pub fn reversed(&self) -> Self {
        Self {
            from: self.to,
            to: self.from,
        }
    }

    /// The direction in which [`Self::offset`] counts: along the normal, but towards the left,
    /// the back or the head of the patient, whatever the order of the images.
    pub fn axis(&self) -> Vec3 {
        let sign = self.sides();
        let sum: Vec3 = std::array::from_fn(|i| self.from.normal[i] + sign * self.to.normal[i]);
        let length = dot(sum, sum).sqrt();
        let largest = sum
            .into_iter()
            .fold(0.0_f64, |a, b| if b.abs() > a.abs() + 1e-9 { b } else { a });
        sum.map(|v| v / length * largest.signum())
    }

    /// How much larger the position of a place is in the second study than in the first, in mm
    /// along [`Self::axis`].
    pub fn offset(&self) -> f64 {
        dot(minus(self.to.point, self.from.point), self.axis())
    }

    /// 1, or -1 when the images of the two studies are in opposite order.
    fn sides(&self) -> f64 {
        dot(self.from.normal, self.to.normal).signum()
    }

    /// Distance of a point of the first study from the matched image.
    fn distance(&self, point: Vec3) -> f64 {
        dot(minus(point, self.from.point), self.from.normal)
    }

    /// The same distance on the other side of the match.
    fn at(&self, distance: f64) -> Vec3 {
        let by = distance * self.sides();
        std::array::from_fn(|i| self.to.point[i] + by * self.to.normal[i])
    }

    /// Where a point of the first study is in the second one.
    fn carry(&self, point: Vec3) -> Vec3 {
        let distance = self.distance(point);
        let at = self.at(distance);
        std::array::from_fn(|i| {
            at[i] + point[i] - self.from.point[i] - distance * self.from.normal[i]
        })
    }

    fn frame(
        &self,
        source: &SeriesGeometry,
        index: usize,
        target: &SeriesGeometry,
        current: usize,
    ) -> Result<usize, Refusal> {
        if target.slices.is_empty() || index >= source.slices.len() {
            return Err(Refusal::Empty);
        }
        let slice = *source.slice(index).ok_or(Refusal::NoGeometry)?;
        if target.slices.iter().all(Option::is_none) {
            return Err(Refusal::NoGeometry);
        }
        if angle(slice.normal(), self.from.normal) > RULES.parallel_tolerance {
            return Err(Refusal::NotParallel);
        }
        let point = self.at(self.distance(slice.center()));
        let candidates = target
            .parallel(slice, RULES.parallel_tolerance)
            .map(|(i, s)| (i, s.distance(point)));
        let (found, distance) = nearest(candidates, current).ok_or(Refusal::NotParallel)?;
        RULES.check_distance(target, found, distance)?;
        Ok(found)
    }
}

/// What connects a series of one study with one of another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Relation {
    /// One frame of reference.
    Position,
    Hand(HandMatch),
}

impl Relation {
    /// `hand` counts only when there is no common frame of reference.
    pub fn between(
        source: &SeriesGeometry,
        target: &SeriesGeometry,
        hand: Option<HandMatch>,
    ) -> Result<Self, Refusal> {
        for series in [source, target] {
            if series.slices.is_empty() {
                return Err(Refusal::Empty);
            }
            if series.slices.iter().all(Option::is_none) {
                return Err(Refusal::NoGeometry);
            }
        }
        match (RULES.check(source, target), hand) {
            (Ok(()), _) => Ok(Self::Position),
            (Err(_), Some(hand)) => Ok(Self::Hand(hand)),
            (Err(refusal), None) => Err(refusal),
        }
    }

    /// Image of `target` at the place of the image `index` of `source`.
    pub fn frame(
        &self,
        source: &SeriesGeometry,
        index: usize,
        target: &SeriesGeometry,
        current: usize,
    ) -> Result<usize, Refusal> {
        match self {
            Self::Position => {
                sync_frame(FrameSync::Position, &RULES, source, index, target, current)
            }
            Self::Hand(hand) => hand.frame(source, index, target, current),
        }
    }

    fn carry(&self, point: Vec3) -> Vec3 {
        match self {
            Self::Position => point,
            Self::Hand(hand) => hand.carry(point),
        }
    }
}

/// The lines of an image of one study on an image of another. Only in one frame of reference: a
/// match by hand does not say where planes cross.
pub fn pair_lines(
    on: &SeriesGeometry,
    on_index: usize,
    of: &SeriesGeometry,
    current: usize,
) -> Result<ReferenceLines, Refusal> {
    reference_lines(on, on_index, of, current, &RULES)
}

/// What a viewport takes over from one of another study.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PairSettings {
    pub frame: bool,
    pub window: bool,
    /// Zoom by real size, and pan as far as the places can be compared.
    pub zoom: bool,
}

/// As [`crate::sync_viewport`], between two studies.
///
/// `density` is the number of screen pixels per point in the windows of source and target: an
/// organ gets the same size in points, also on displays of different scale.
pub fn follow_pair(
    settings: PairSettings,
    relation: Result<Relation, Refusal>,
    source: &Viewport,
    from: SyncPeer,
    target: &mut Viewport,
    to: SyncPeer,
    density: [f64; 2],
) -> SyncOutcome {
    let off = Err(Refusal::Off);
    let index = source.state().frame;
    let frame = match relation {
        _ if !settings.frame => Err(Refusal::Off),
        Ok(relation) => {
            let current = target.state().frame;
            relation.frame(from.geometry, index, to.geometry, current)
        }
        Err(refusal) => Err(refusal),
    };
    if let Ok(frame) = frame {
        target.apply_unrecorded(Command::GoTo(frame));
    }
    SyncOutcome {
        frame,
        window: if settings.window {
            sync_window(source, from.header, target, to.header)
        } else {
            off
        },
        zoom_pan: if settings.zoom {
            same_size(relation.ok(), source, from, target, to, density)
        } else {
            off
        },
    }
}

/// Whether the two images can be shown in the same size.
pub fn check_size(from: &FrameHeader, to: &FrameHeader) -> Result<(), Refusal> {
    let known = |h: &FrameHeader| {
        h.pixel_spacing
            .is_some_and(|s| s.iter().all(|v| v.is_finite() && *v > 0.0))
    };
    if !known(from) || !known(to) {
        Err(Refusal::UnknownSpacing)
    } else if from.spacing_at_detector != to.spacing_at_detector {
        Err(Refusal::DifferentSpacing)
    } else {
        Ok(())
    }
}

fn same_size(
    relation: Option<Relation>,
    source: &Viewport,
    from: SyncPeer,
    target: &mut Viewport,
    to: SyncPeer,
    density: [f64; 2],
) -> Result<(), Refusal> {
    check_size(from.header, to.header)?;
    let (Some(view), Some(now)) = (source.free_view(), target.free_view()) else {
        return Err(Refusal::Empty);
    };
    let slice = |v: &Viewport, p: &SyncPeer| p.geometry.slice(v.state().frame).copied();
    let (a, b) = (slice(source, &from), slice(target, &to));
    let spacing = |s: Option<Slice>, h: &FrameHeader| {
        let of_header = h.pixel_spacing.unwrap_or([1.0; 2]);
        s.map_or(of_header, |s| [s.plane.col_spacing, s.plane.row_spacing])
    };
    let (mm_a, mm_b) = (spacing(a, from.header), spacing(b, to.header));
    let size = b.map_or([to.header.width, to.header.height], |s| s.size);
    let center = match (a, b, relation) {
        (Some(a), Some(b), Some(relation)) if a.angle_to(&b) <= RULES.parallel_tolerance => {
            let middle = a.plane.pixel_to_patient(view.center[0], view.center[1]);
            let (column, row, _) = b.plane.patient_to_pixel(relation.carry(middle));
            // A limb scanned next to another one would be moved out of sight.
            if !b.contains([column, row]) {
                return Err(Refusal::OutsideImage);
            }
            [column, row]
        }
        // Nothing is known about places, so the distance from the middle of the image counts.
        (None, None, _) => {
            let half = |n: u32| (f64::from(n) - 1.0) / 2.0;
            let of = [from.header.width, from.header.height];
            std::array::from_fn(|i| {
                half(size[i]) + (view.center[i] - half(of[i])) * mm_a[i] / mm_b[i]
            })
        }
        _ => now.center,
    };
    let zoom = view.zoom * mm_b[0] / mm_a[0] * density[1] / density[0];
    target.follow_view(zoom, center, size);
    Ok(())
}

fn minus(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Between planes with these normals, whatever side they point to.
fn angle(a: Vec3, b: Vec3) -> f64 {
    dot(a, b).abs().min(1.0).acos()
}
