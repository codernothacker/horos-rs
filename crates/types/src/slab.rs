//! Where a thick slab is sampled. The one definition for the picture on the screen, for saved
//! and printed ones, and for values that are told. The shaders repeat [`SlabLine`], and their
//! tests compare them with it.

use crate::Vec3;

/// Samples per voxel along the normal, where the slab is not straight.
///
/// It never depends on the computer, so that a slab has the same values everywhere.
pub const SAMPLES_PER_VOXEL: f64 = 2.0;
/// The most of [`Samples::Even`].
pub const MAX_SLAB_SAMPLES: u32 = 4096;
/// How far a straight normal may go aside, in voxels for each slice that it passes.
///
/// Interpolation between two slices is exactly linear along a normal that goes from slice to
/// slice. One that leans adds a bend of at most a quarter of the way aside times the
/// difference between neighbours: 0.1 HU at an edge of 4000 HU.
const LEAN: f64 = 1e-4;

/// The samples of each pixel through a slab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Samples {
    /// So many at equal distances, the first and the last on the faces of the slab.
    Even(u32),
    /// On both faces, and on each slice of the volume between them. The volume is linear in
    /// between, so that maximum, minimum and mean are exact. "Slices" are those along
    /// whichever axis of the volume the normal follows. At most so many.
    Slices(u32),
}

impl Samples {
    pub const ONE: Self = Self::Even(1);

    /// For the cost of a picture.
    pub fn count(self) -> u32 {
        match self {
            Self::Even(n) | Self::Slices(n) => n,
        }
    }

    /// The rule for a volume with `dims` voxels. `normal` is the change of the voxel position
    /// for one mm along the normal of the slab.
    pub fn of(dims: [u32; 3], normal: Vec3, thickness: f64) -> Self {
        if thickness.is_nan() || thickness <= 0.0 {
            return Self::ONE;
        }
        if let Some(axis) = straight_axis(normal) {
            // The conversions saturate.
            let between = (thickness * normal[axis].abs() - 1e-9).ceil().max(0.0) as u32;
            return Self::Slices(between.min(dims[axis]) + 2);
        }
        let voxels = thickness * normal.iter().map(|v| v * v).sum::<f64>().sqrt();
        Self::even(voxels)
    }

    /// For a slab that is so many voxels thick and follows no axis.
    pub fn even(voxels: f64) -> Self {
        // Rounding must not add a sample to a whole number of steps.
        let steps = (voxels * SAMPLES_PER_VOXEL - 1e-9).ceil().max(1.0) as u32;
        Self::Even(steps.saturating_add(1).min(MAX_SLAB_SAMPLES))
    }
}

/// The axis of the volume that a normal follows, given as for [`Samples::of`].
pub fn straight_axis(normal: Vec3) -> Option<usize> {
    let axis = (0..3).max_by(|a, b| normal[*a].abs().total_cmp(&normal[*b].abs()))?;
    let along = normal[axis].abs();
    let straight = (0..3).all(|i| i == axis || normal[i].abs() <= LEAN * along);
    (straight && along > 0.0 && along.is_finite()).then_some(axis)
}

/// The samples of one pixel: their places on the line through the slab, and their weights in
/// a mean. The unit is the distance of two samples, or of two slices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlabLine {
    /// The faces.
    low: f64,
    high: f64,
    /// The whole number before the first one between the faces.
    below: f64,
    count: u32,
}

impl SlabLine {
    pub fn even(count: u32) -> Self {
        Self {
            low: 0.0,
            high: f64::from(count.max(1)) - 1.0,
            below: 0.0,
            count,
        }
    }

    /// `middle` is that of the slab on the axis of the slices, and `half` half its thickness.
    /// `None` out of a volume of `slices`, which ends half a voxel beyond the outermost ones.
    pub fn slices(middle: f64, half: f64, slices: u32) -> Option<Self> {
        let low = (middle - half).max(-0.5);
        let high = (middle + half).min(f64::from(slices) - 0.5);
        if low.is_nan() || high.is_nan() || low > high {
            return None;
        }
        let below = low.floor();
        let between = (high.ceil() - 1.0 - below).max(0.0);
        Some(Self {
            low,
            high,
            below,
            count: between as u32 + 2,
        })
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    pub fn place(&self, k: u32) -> f64 {
        match k {
            0 => self.low,
            k if k + 1 >= self.count => self.high,
            k => self.below + f64::from(k),
        }
    }

    /// The part of the line that is nearer to this sample than to its neighbours. With these
    /// weights the mean is the integral over straight lines between the samples.
    pub fn weight(&self, k: u32) -> f64 {
        (self.place(k + 1) - self.place(k.saturating_sub(1))) / 2.0
    }
}

/// The value of a slab from its samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    Mean,
    Max,
    Min,
}

impl Projection {
    /// `samples` are weights and values. `None` without any.
    pub fn of(self, samples: impl Iterator<Item = (f64, f64)>) -> Option<f64> {
        let (mut total, mut sum, mut last) = (0.0, 0.0, None::<f64>);
        for (weight, value) in samples {
            last = Some(match (self, last) {
                (Self::Max, Some(v)) => v.max(value),
                (Self::Min, Some(v)) => v.min(value),
                _ => value,
            });
            total += weight;
            sum += weight * value;
        }
        match self {
            // A single sample has no length around it.
            Self::Mean if total > 0.0 => Some(sum / total),
            _ => last,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// Linear between whole numbers and even beyond the last ones, like a volume.
    fn at(slices: &[f64], u: f64) -> f64 {
        let u = u.clamp(0.0, slices.len() as f64 - 1.0);
        let i = (u as usize).min(slices.len() - 2);
        slices[i] + (slices[i + 1] - slices[i]) * (u - i as f64)
    }

    fn value(slices: &[f64], middle: f64, half: f64, how: Projection) -> Option<f64> {
        let line = SlabLine::slices(middle, half, slices.len() as u32)?;
        how.of((0..line.count()).map(|k| (line.weight(k), at(slices, line.place(k)))))
    }

    /// The exact value, from very many samples.
    fn fine(slices: &[f64], middle: f64, half: f64, how: Projection) -> f64 {
        let low = (middle - half).max(-0.5);
        let high = (middle + half).min(slices.len() as f64 - 0.5);
        let n = 200_000;
        let gap = (high - low) / f64::from(n);
        // In the middles of the parts, for the mean.
        let places = (0..n).map(|k| low + (f64::from(k) + 0.5) * gap);
        how.of(places.map(|u| (gap, at(slices, u)))).unwrap()
    }

    #[test]
    fn slices_and_faces_give_the_exact_value() {
        let slices = [3.0, -8.0, 40.0, 41.0, 0.0, 7.0, 7.0, -20.0, 5.0];
        for middle in [-0.4, 0.0, 0.3, 2.0, 2.5, 3.9, 7.7, 8.0, 8.4] {
            for half in [0.01, 0.2, 0.5, 1.0, 1.7, 3.0, 50.0] {
                for how in [Projection::Mean, Projection::Max, Projection::Min] {
                    let got = value(&slices, middle, half, how).unwrap();
                    let wanted = fine(&slices, middle, half, how);
                    assert!(
                        (got - wanted).abs() < 1e-3,
                        "{middle} {half} {how:?}: {got}, {wanted}"
                    );
                }
            }
        }
        assert_eq!(value(&slices, -2.0, 1.0, Projection::Max), None);
        assert_eq!(value(&slices, 12.0, 1.0, Projection::Mean), None);
    }

    /// The rule before took samples up to one voxel apart, and passed by the peak.
    #[test]
    fn one_slice_counts_in_full() {
        let mut slices = [0.0; 12];
        slices[5] = 1000.0;
        for middle in [4.6, 5.0, 5.31] {
            assert_eq!(value(&slices, middle, 4.5, Projection::Max), Some(1000.0));
            // A triangle two voxels wide, as a part of nine.
            let mean = value(&slices, middle, 4.5, Projection::Mean).unwrap();
            assert!(close(mean, 1000.0 / 9.0), "{mean}");
        }
        let dark = slices.map(|v| -v);
        assert_eq!(value(&dark, 5.3, 4.5, Projection::Min), Some(-1000.0));
        // Even samples at half a voxel find at least three quarters of it.
        let line = SlabLine::even(19);
        let seen = (0..19).map(|k| (1.0, at(&slices, 0.75 + line.place(k) / 2.0)));
        assert!(Projection::Max.of(seen).unwrap() >= 750.0);
    }

    #[test]
    fn weights_of_even_samples_are_those_of_trapezoids() {
        let line = SlabLine::even(5);
        let all: Vec<_> = (0..5).map(|k| (line.place(k), line.weight(k))).collect();
        assert_eq!(
            all,
            [(0.0, 0.5), (1.0, 1.0), (2.0, 1.0), (3.0, 1.0), (4.0, 0.5)]
        );
        let one = SlabLine::even(1);
        assert_eq!((one.count(), one.place(0)), (1, 0.0));
        assert_eq!(
            Projection::Mean.of([(one.weight(0), 7.0)].into_iter()),
            Some(7.0)
        );
        assert_eq!(Projection::Mean.of(std::iter::empty()), None);
    }

    #[test]
    fn the_rule() {
        let dims = [512, 512, 100];
        // Slices of 5 mm, pixels of 0.5 mm.
        assert_eq!(Samples::of(dims, [0.0, 0.0, -0.2], 0.0), Samples::ONE);
        assert_eq!(Samples::of(dims, [0.0, 0.0, -0.2], f64::NAN), Samples::ONE);
        assert_eq!(
            Samples::of(dims, [0.0, 0.0, -0.2], 20.0),
            Samples::Slices(6)
        );
        assert_eq!(Samples::of(dims, [0.0, 0.0, 0.2], 1.0), Samples::Slices(3));
        assert_eq!(
            Samples::of(dims, [2.0, 0.0, 0.0], 20.0),
            Samples::Slices(42)
        );
        assert_eq!(
            Samples::of(dims, [0.0, 0.0, 0.2], 1e12),
            Samples::Slices(102)
        );
        // 0.1 degrees are not straight any more.
        let lean = 0.1_f64.to_radians().tan();
        assert_eq!(straight_axis([lean * 2.0, 0.0, 0.2]), None);
        assert_eq!(straight_axis([1e-6, 0.0, 0.2]), Some(2));
        assert_eq!(straight_axis([0.0; 3]), None);
        assert_eq!(straight_axis([f64::NAN, 0.0, 1.0]), None);
        // Two for each voxel, and one more.
        assert_eq!(Samples::of(dims, [0.6, 0.0, 0.8], 20.0), Samples::Even(41));
        let most = Samples::Even(MAX_SLAB_SAMPLES);
        assert_eq!(Samples::of(dims, [0.6, 0.0, 0.8], 1e12), most);
    }
}
