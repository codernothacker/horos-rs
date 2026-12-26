//! Values of the series that lies over an image, for the ROIs on the image, as in Horos: the
//! uptake of what is outlined on the CT of a PET/CT.

use crate::mpr::look::reading;
use std::sync::Arc;
use viewer_engine::Refusal;
use viewer_mpr::{Sample, SeriesVolume};
use viewer_roi::{Point, Roi, Shape};
use viewer_roi_tools::{RoiId, bounds};
use viewer_types::PlaneGeometry;

/// Two directions are the same up to a tilt of about 2.5 degrees.
const PARALLEL: f64 = 0.999;

/// A series over an image.
#[derive(Clone)]
pub struct Fused {
    volume: Arc<SeriesVolume>,
    /// The plane of the image in the space of the volume.
    plane: PlaneGeometry,
    /// Why the files say that it does not fit, when the user laid it there all the same.
    despite: Option<Refusal>,
}

impl Fused {
    pub fn new(volume: &Arc<SeriesVolume>, plane: PlaneGeometry, despite: Option<Refusal>) -> Self {
        Self {
            volume: Arc::clone(volume),
            plane,
            despite,
        }
    }

    fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.volume, &other.volume)
            && self.plane == other.plane
            && self.despite == other.despite
    }

    /// Of the pixels of the series itself, and not of values between them: those of its slice
    /// nearest to the image whose middle is in the ROI. The largest value is then one that was
    /// measured, and the same as for an ROI at this place on the series alone.
    pub fn lines(&self, roi: &Roi) -> Vec<String> {
        let mut lines = self.of(roi);
        if let Some(why) = self.despite.filter(|_| !lines.is_empty()) {
            lines.push(format!("Fused by user choice: {why}"));
        }
        lines
    }

    fn of(&self, roi: &Roi) -> Vec<String> {
        let name = self.volume.modality().unwrap_or("Series over it");
        let value = |value: f64| {
            reading(&Sample {
                value,
                unit: self.volume.unit().clone(),
                suv: self.volume.suv_factor().map(|f| value * f),
                interpolated: false,
            })
        };
        if let Shape::Point(p) = &roi.shape {
            let read = self.volume.sample(self.plane.pixel_to_patient(p.x, p.y));
            return read
                .iter()
                .map(|s| format!("{name} {}", reading(s)))
                .collect();
        }
        if !super::values::shows_pixels(&roi.shape) {
            return Vec::new();
        }
        match self.values(roi) {
            Err(why) => vec![format!("{name}: {why}")],
            Ok(all) => {
                let mean = all.iter().sum::<f64>() / all.len() as f64;
                let most = all.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let (mean, most) = (value(mean), value(most));
                vec![
                    format!("{name} mean {mean}"),
                    format!("{name} max {most}  {} pixels", all.len()),
                ]
            }
        }
    }

    fn values(&self, roi: &Roi) -> Result<Vec<f64>, &'static str> {
        let volume = self.volume.volume();
        let grid = self.volume.grid();
        let (a, b) = (self.plane.normal(), grid.first_slice().normal());
        let along: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
        if along.abs() < PARALLEL {
            return Err("its images are not parallel to this one");
        }
        let [left, top, right, bottom] = bounds(roi);
        let corners = [(left, top), (right, top), (left, bottom), (right, bottom)];
        let corners = corners.map(|(x, y)| grid.to_voxel(self.plane.pixel_to_patient(x, y)));
        let middle = corners.iter().map(|c| c[2]).sum::<f64>() / 4.0;
        let [wide, high, deep] = grid.dims();
        if !middle.is_finite() || middle < -0.5 || middle > f64::from(deep) - 0.5 {
            return Err("it has no image here");
        }
        let z = (middle.round().max(0.0) as u32).min(deep - 1);
        let range = |axis: usize, count: u32| {
            let at = corners.iter().map(|c| c[axis]);
            let low = at.clone().fold(f64::INFINITY, f64::min).floor().max(0.0);
            let high = at.fold(f64::NEG_INFINITY, f64::max).ceil();
            low as u32..((high.max(-1.0) + 1.0) as u32).min(count)
        };
        let mut all = Vec::new();
        for y in range(1, high) {
            for x in range(0, wide) {
                let place = grid.to_patient([x, y, z].map(f64::from));
                let (column, row, _) = self.plane.patient_to_pixel(place);
                if roi.contains(Point::new(column, row)) {
                    let [x, y, z] = [x, y, z].map(|v| v as usize);
                    let at = x + wide as usize * (y + high as usize * z);
                    all.push(f64::from(volume.voxels[at]));
                }
            }
        }
        match all.is_empty() {
            true => Err("the ROI is smaller than its pixels"),
            false => Ok(all),
        }
    }
}

struct Text {
    id: RoiId,
    roi: Arc<Roi>,
    on: Fused,
    lines: Vec<String>,
}

/// Of the ROIs on the screen, for as long as nothing changes.
#[derive(Default)]
pub struct Texts(Vec<Text>);

/// Tiles that show one ROI with different series over it.
const KEPT: usize = 4;

impl Texts {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn lines(&mut self, id: RoiId, roi: &Arc<Roi>, on: &Fused) -> Vec<String> {
        let same = |t: &&Text| t.id == id && Arc::ptr_eq(&t.roi, roi) && t.on.is(on);
        if let Some(text) = self.0.iter().find(same) {
            return text.lines.clone();
        }
        let lines = on.lines(roi);
        self.0.retain(|t| t.id != id || Arc::ptr_eq(&t.roi, roi));
        if self.0.iter().filter(|t| t.id == id).count() >= KEPT {
            self.0.retain(|t| t.id != id);
        }
        self.0.push(Text {
            id,
            roi: Arc::clone(roi),
            on: on.clone(),
            lines: lines.clone(),
        });
        lines
    }
}
