//! Two volumes in one space.

use std::sync::Arc;

use viewer_engine::{Refusal, SpaceRules};
use viewer_types::{PlaneGeometry, Vec3, dot};

use crate::math::{add, along, finite, length, scale, sub, unit};
use crate::view::SlabMode;
use crate::volume::{Sample, SeriesVolume};

/// Points nearer to one line than this part of its length do not fix a rotation.
const FLATNESS: f64 = 0.02;

/// `p -> r * p + t`, a rotation and a shift in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rigid {
    /// By rows.
    rotation: [Vec3; 3],
    shift: Vec3,
}

impl Rigid {
    pub const IDENTITY: Self = Self {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        shift: [0.0; 3],
    };

    pub fn point(&self, p: Vec3) -> Vec3 {
        add(self.direction(p), self.shift)
    }

    pub fn direction(&self, v: Vec3) -> Vec3 {
        self.rotation.map(|row| dot(row, v))
    }

    /// The same pixels, moved.
    pub fn plane(&self, p: &PlaneGeometry) -> PlaneGeometry {
        PlaneGeometry {
            origin: self.point(p.origin),
            row_dir: self.direction(p.row_dir),
            col_dir: self.direction(p.col_dir),
            ..*p
        }
    }
}

/// The same anatomical point in both volumes, in the patient coordinates of each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointPair {
    pub base: Vec3,
    pub overlay: Vec3,
}

/// Distances in mm that remain between the pairs. With three or four pairs they say little
/// about the error elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Residuals {
    pub rms_mm: f64,
    pub max_mm: f64,
    /// In the order of the pairs.
    pub each_mm: Vec<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RegistrationError {
    #[error("at least three pairs of points are needed, and there are {0}")]
    TooFewPoints(usize),
    #[error("a point has no valid position")]
    NotFinite,
    #[error("the points lie on one line or nearly so, which leaves the rotation open")]
    OnOneLine,
}

/// Whether the points span a plane.
fn spread(points: &[Vec3]) -> bool {
    let farthest = |from: Vec3| {
        points
            .iter()
            .copied()
            .max_by(|a, b| length(sub(*a, from)).total_cmp(&length(sub(*b, from))))
            .unwrap_or(from)
    };
    // Not always the longest distance, but at least half of it.
    let a = farthest(points[0]);
    let b = farthest(a);
    let long = length(sub(b, a));
    if long.is_nan() || long <= 1e-6 {
        return false;
    }
    let line = unit(sub(b, a));
    points
        .iter()
        .map(|p| {
            let d = sub(*p, a);
            length(along(d, line, -dot(d, line)))
        })
        .any(|d| d > FLATNESS * long)
}

/// Eigenvector of the largest eigenvalue of a symmetric matrix, by Jacobi rotations.
fn dominant(mut m: [[f64; 4]; 4]) -> [f64; 4] {
    let mut vectors = [[0.0; 4]; 4];
    for (i, row) in vectors.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..64 {
        let mut rest = 0.0;
        for p in 0..3 {
            for q in p + 1..4 {
                rest += m[p][q] * m[p][q];
                if m[p][q] == 0.0 {
                    continue;
                }
                let theta = (m[q][q] - m[p][p]) / (2.0 * m[p][q]);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in &mut m {
                    (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
                }
                for k in 0..4 {
                    (m[p][k], m[q][k]) = (c * m[p][k] - s * m[q][k], s * m[p][k] + c * m[q][k]);
                }
                for row in &mut vectors {
                    (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
                }
            }
        }
        if rest == 0.0 {
            break;
        }
    }
    let best = (0..4)
        .max_by(|a, b| m[*a][*a].total_cmp(&m[*b][*b]))
        .unwrap_or(0);
    vectors.map(|row| row[best])
}

/// The rotation and shift from base to overlay that leave the smallest sum of squared
/// distances (Horn 1987, unit quaternions). It never mirrors or scales: a difference in size
/// shows in the residuals.
pub fn fit_rigid(pairs: &[PointPair]) -> Result<(Rigid, Residuals), RegistrationError> {
    if pairs.len() < 3 {
        return Err(RegistrationError::TooFewPoints(pairs.len()));
    }
    // Far beyond any scanner, and small enough for the squares below.
    let usable = |p: Vec3| finite(p) && p.iter().all(|v| v.abs() < 1e6);
    if !pairs.iter().all(|p| usable(p.base) && usable(p.overlay)) {
        return Err(RegistrationError::NotFinite);
    }
    let (base, overlay): (Vec<Vec3>, Vec<Vec3>) = pairs.iter().map(|p| (p.base, p.overlay)).unzip();
    if !spread(&base) || !spread(&overlay) {
        return Err(RegistrationError::OnOneLine);
    }
    let mean = |points: &[Vec3]| {
        let sum = points.iter().fold([0.0; 3], |a, b| add(a, *b));
        scale(sum, 1.0 / points.len() as f64)
    };
    let (from, to) = (mean(&base), mean(&overlay));
    let mut s = [[0.0; 3]; 3];
    for pair in pairs {
        let (a, b) = (sub(pair.base, from), sub(pair.overlay, to));
        for i in 0..3 {
            for j in 0..3 {
                s[i][j] += a[i] * b[j];
            }
        }
    }
    let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]] = s;
    let [w, x, y, z] = dominant([
        [xx + yy + zz, yz - zy, zx - xz, xy - yx],
        [yz - zy, xx - yy - zz, xy + yx, zx + xz],
        [zx - xz, xy + yx, yy - xx - zz, yz + zy],
        [xy - yx, zx + xz, yz + zy, zz - xx - yy],
    ]);
    let rotation = [
        [
            w * w + x * x - y * y - z * z,
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            w * w - x * x + y * y - z * z,
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            w * w - x * x - y * y + z * z,
        ],
    ];
    let mut rigid = Rigid {
        rotation,
        shift: [0.0; 3],
    };
    rigid.shift = sub(to, rigid.direction(from));
    let each_mm: Vec<f64> = pairs
        .iter()
        .map(|p| length(sub(rigid.point(p.base), p.overlay)))
        .collect();
    let residuals = Residuals {
        rms_mm: (each_mm.iter().map(|d| d * d).sum::<f64>() / each_mm.len() as f64).sqrt(),
        max_mm: each_mm.iter().copied().fold(0.0, f64::max),
        each_mm,
    };
    Ok((rigid, residuals))
}

/// The values of both volumes at one point. `None` outside a volume.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub base: Option<Sample>,
    pub overlay: Option<Sample>,
}

/// A base volume, for example CT, and an overlay, for example PET.
#[derive(Clone, Debug)]
pub struct Fusion {
    base: Arc<SeriesVolume>,
    overlay: Arc<SeriesVolume>,
    chosen_despite: Option<Refusal>,
    registration: Option<(Rigid, Residuals)>,
}

impl Fusion {
    /// Only for volumes of one study with the same known Frame of Reference.
    pub fn new(base: Arc<SeriesVolume>, overlay: Arc<SeriesVolume>) -> Result<Self, Refusal> {
        SpaceRules::default().check(&base.space(), &overlay.space())?;
        Ok(Self {
            base,
            overlay,
            chosen_despite: None,
            registration: None,
        })
    }

    /// For volumes that [`Self::new`] refuses, after the user has said that they fit.
    /// [`Self::notice`] must then stay visible.
    pub fn by_user_choice(base: Arc<SeriesVolume>, overlay: Arc<SeriesVolume>) -> Self {
        Self {
            chosen_despite: SpaceRules::default()
                .check(&base.space(), &overlay.space())
                .err(),
            base,
            overlay,
            registration: None,
        }
    }

    pub fn base(&self) -> &Arc<SeriesVolume> {
        &self.base
    }

    pub fn overlay(&self) -> &Arc<SeriesVolume> {
        &self.overlay
    }

    /// Why the volumes would not be fused without the choice of the user.
    pub fn chosen_despite(&self) -> Option<Refusal> {
        self.chosen_despite
    }

    pub fn residuals(&self) -> Option<&Residuals> {
        self.registration.as_ref().map(|r| &r.1)
    }

    /// To be shown on the fused images as long as it is there.
    pub fn notice(&self) -> Option<String> {
        let chosen = self
            .chosen_despite
            .map(|r| format!("Fused by user choice: {r}."));
        let points = self.residuals().map(|r| {
            format!(
                "Aligned by {} point pairs, residual {:.1} mm (max {:.1} mm).",
                r.each_mm.len(),
                r.rms_mm,
                r.max_mm
            )
        });
        let texts: Vec<String> = chosen.into_iter().chain(points).collect();
        (!texts.is_empty()).then(|| texts.join(" "))
    }

    /// Moves the overlay so that the pairs meet. Replaces an earlier registration; on an
    /// error that one stays.
    pub fn register(&mut self, pairs: &[PointPair]) -> Result<&Residuals, RegistrationError> {
        let fit = fit_rigid(pairs)?;
        Ok(&self.registration.insert(fit).1)
    }

    /// Back to the coordinates of the files.
    pub fn clear_registration(&mut self) {
        self.registration = None;
    }

    /// From patient space of the base to that of the overlay.
    pub fn base_to_overlay(&self) -> Rigid {
        self.registration.as_ref().map_or(Rigid::IDENTITY, |r| r.0)
    }

    /// The plane to reslice the overlay with, for a plane of the base.
    pub fn overlay_plane(&self, plane: &PlaneGeometry) -> PlaneGeometry {
        self.base_to_overlay().plane(plane)
    }

    /// Both values at a point of the base.
    pub fn read(&self, point: Vec3) -> Reading {
        Reading {
            base: self.base.sample(point),
            overlay: self.overlay.sample(self.base_to_overlay().point(point)),
        }
    }

    /// Both values of a slab around a plane of the base, see [`SeriesVolume::sample_slab`].
    pub fn read_slab(
        &self,
        plane: &PlaneGeometry,
        [column, row]: [f64; 2],
        thickness: f64,
        mode: SlabMode,
    ) -> Reading {
        let of = |volume: &SeriesVolume, plane: &PlaneGeometry| {
            let at = plane.pixel_to_patient(column, row);
            volume.sample_slab(at, plane.normal(), thickness, mode)
        };
        Reading {
            base: of(&self.base, plane),
            overlay: of(&self.overlay, &self.overlay_plane(plane)),
        }
    }
}
