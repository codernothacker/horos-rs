//! Planes of a series, and when two of them may be related to each other.

use viewer_types::{PlaneGeometry, Vec3, dot};

/// Positions closer than this are the same position, mm.
pub(crate) const SAME_POSITION: f64 = 1e-3;
/// Distance limit when neither spacing nor thickness of the target is known, mm.
const FALLBACK_DISTANCE: f64 = 5.0;

/// Position of one frame in patient space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub plane: PlaneGeometry,
    /// `[columns, rows]`
    pub size: [u32; 2],
    pub thickness: Option<f64>,
}

impl Slice {
    /// Patient position of the middle of the image.
    pub fn center(&self) -> Vec3 {
        let [c, r] = self.size.map(|n| (f64::from(n) - 1.0) / 2.0);
        self.plane.pixel_to_patient(c, r)
    }

    /// Unit normal.
    pub fn normal(&self) -> Vec3 {
        // The directions in a file may be a little off perpendicular.
        let n = self.plane.normal();
        let length = dot(n, n).sqrt();
        n.map(|v| v / length)
    }

    /// Whether an image coordinate lies on the image, outer half pixels included.
    pub fn contains(&self, pixel: [f64; 2]) -> bool {
        (0..2).all(|i| pixel[i] >= -0.5 && pixel[i] <= f64::from(self.size[i]) - 0.5)
    }

    /// Signed distance of a point along the normal.
    pub(crate) fn distance(&self, p: Vec3) -> f64 {
        let o = self.plane.origin;
        dot(std::array::from_fn(|i| p[i] - o[i]), self.normal())
    }

    /// Angle between the planes, 0 to 90 degrees, in radians. The side a normal points to
    /// does not matter.
    pub(crate) fn angle_to(&self, other: &Self) -> f64 {
        dot(self.normal(), other.normal()).abs().min(1.0).acos()
    }
}

/// The planes of a series in display order. `None` for frames without a position, or whose
/// header is not read yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeriesGeometry {
    pub study_uid: Option<String>,
    pub frame_of_reference_uid: Option<String>,
    pub slices: Vec<Option<Slice>>,
}

impl SeriesGeometry {
    pub fn slice(&self, index: usize) -> Option<&Slice> {
        self.slices.get(index)?.as_ref()
    }

    /// All planes at another place of the patient.
    pub fn moved(mut self, by: Vec3) -> Self {
        for slice in self.slices.iter_mut().flatten() {
            slice.plane = crate::edits::moved_plane(&slice.plane, by);
        }
        self
    }

    /// Slices parallel to `to`, with their index.
    pub(crate) fn parallel(
        &self,
        to: Slice,
        tolerance: f64,
    ) -> impl Iterator<Item = (usize, &Slice)> {
        self.slices
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((i, s.as_ref()?)))
            .filter(move |(_, s)| s.angle_to(&to) <= tolerance)
    }

    /// Distance to the nearest other position along the normal, among slices parallel to the
    /// one at `index`. `None` when there is only one position.
    pub fn spacing_at(&self, index: usize) -> Option<f64> {
        let slice = *self.slice(index)?;
        self.parallel(slice, 0.01)
            .map(|(_, s)| slice.distance(s.center()).abs())
            .filter(|d| *d > SAME_POSITION)
            .min_by(f64::total_cmp)
    }
}

/// When positions in two series may be compared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpaceRules {
    /// Accept a different or unknown Study Instance UID.
    pub any_study: bool,
    /// Accept a different or unknown Frame of Reference UID. Only for series that the user
    /// has declared to be aligned.
    pub any_frame_of_reference: bool,
    /// Largest angle between planes that still count as parallel, radians.
    pub parallel_tolerance: f64,
    /// Largest distance in mm between a position and the slice shown for it. `None` takes
    /// the slice spacing or thickness of the target, whichever is larger.
    pub max_distance: Option<f64>,
}

impl Default for SpaceRules {
    /// Same study and Frame of Reference, 0.1 rad as in Horos, automatic distance.
    fn default() -> Self {
        Self {
            any_study: false,
            any_frame_of_reference: false,
            parallel_tolerance: 0.1,
            max_distance: None,
        }
    }
}

impl SpaceRules {
    /// Whether the two series share a coordinate system under these rules.
    pub fn check(&self, a: &SeriesGeometry, b: &SeriesGeometry) -> Result<(), Refusal> {
        let same = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
        if !self.any_study && !same(&a.study_uid, &b.study_uid) {
            return Err(Refusal::DifferentStudy);
        }
        if !self.any_frame_of_reference
            && !same(&a.frame_of_reference_uid, &b.frame_of_reference_uid)
        {
            return Err(Refusal::DifferentFrameOfReference);
        }
        Ok(())
    }

    /// Checks the distance from a point to the slice chosen for it.
    pub(crate) fn check_distance(
        &self,
        target: &SeriesGeometry,
        index: usize,
        distance: f64,
    ) -> Result<(), Refusal> {
        let limit = self.max_distance.unwrap_or_else(|| {
            let thickness = target.slice(index).and_then(|s| s.thickness);
            [target.spacing_at(index), thickness]
                .into_iter()
                .flatten()
                .max_by(f64::total_cmp)
                .filter(|d| *d > 0.0)
                .unwrap_or(FALLBACK_DISTANCE)
        });
        let distance = distance.abs();
        if distance <= limit + SAME_POSITION {
            Ok(())
        } else {
            Err(Refusal::TooFar { distance })
        }
    }
}

/// The candidate `(index, distance)` with the smallest distance. Among equal ones, the index
/// nearest to `current`.
pub(crate) fn nearest(
    candidates: impl Iterator<Item = (usize, f64)>,
    current: usize,
) -> Option<(usize, f64)> {
    candidates.reduce(|best, next| {
        let gain = best.1.abs() - next.1.abs();
        let closer = next.0.abs_diff(current) < best.0.abs_diff(current);
        if gain > SAME_POSITION || (gain >= -SAME_POSITION && closer) {
            next
        } else {
            best
        }
    })
}

/// Why nothing was synchronised or located. Suitable for a tooltip.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    #[error("synchronisation is off")]
    Off,
    #[error("the series belong to different studies")]
    DifferentStudy,
    #[error("the series have different or unknown frames of reference")]
    DifferentFrameOfReference,
    #[error("the image has no position in patient space")]
    NoGeometry,
    #[error("the planes are not parallel")]
    NotParallel,
    #[error("the nearest slice is {distance:.1} mm away")]
    TooFar { distance: f64 },
    #[error("the position is outside the images")]
    OutsideImage,
    #[error("the series is empty")]
    Empty,
    #[error("the images have different modalities or units")]
    DifferentUnit,
    #[error("the size of the pixels is not known in both images")]
    UnknownSpacing,
    #[error("only one of the images was measured at the detector")]
    DifferentSpacing,
}
