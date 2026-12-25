//! What a plug-in is told, as JSON. The values of the images are read one image at a time.

use crate::Values;
use serde::Serialize;
use viewer_types::{PlaneGeometry, Vec3, Window, dot};

/// Everything but the values of the images.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Input {
    pub interface: u32,
    /// Only one image is wanted, to look at it.
    pub preview: bool,
    pub parameters: Values,
    /// In the order of the series. For a study, all of its series one after the other.
    pub images: Vec<ImageInfo>,
    pub series: Vec<SeriesInfo>,
    /// The image that is shown, as a place in `images`.
    pub current: Option<usize>,
    /// The images to write, from the first up to but without the second.
    pub write: [usize; 2],
    /// When the images are one volume.
    pub volume: Option<VolumeInfo>,
    pub rois: Vec<RoiInfo>,
    /// Only when the plug-in asks for it and the user has allowed it.
    pub patient: Option<Patient>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ImageInfo {
    /// A place in `series`.
    pub series: usize,
    pub number: Option<i32>,
    pub columns: u32,
    pub rows: u32,
    /// Has no single values, and cannot be read.
    pub colour: bool,
    /// Of the values, such as HU, SUV or Bq/ml. Empty when it is not known.
    pub unit: String,
    /// Between columns, and between rows, in mm.
    pub spacing: Option<[f64; 2]>,
    /// The user has calibrated the spacing: it is not that of the file, and there is no
    /// position. Not in the first programs with this interface, as the next one.
    pub size_by_hand: bool,
    /// The user has changed pixel values.
    pub values_by_hand: bool,
    /// The centre of the first pixel, in mm to the left, to the back and to the head.
    pub position: Option<Vec3>,
    pub directions: Option<Direction>,
    pub window: Option<[f64; 2]>,
}

/// Where the next column and the next row are.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Direction {
    pub columns: Vec3,
    pub rows: Vec3,
}

impl ImageInfo {
    pub fn place(&mut self, plane: Option<PlaneGeometry>, window: Option<Window>) {
        self.position = plane.map(|p| p.origin);
        self.directions = plane.map(|p| Direction {
            columns: p.row_dir,
            rows: p.col_dir,
        });
        self.window = window.map(|w| [w.center, w.width]);
        if let Some(p) = plane {
            self.spacing = Some([p.col_spacing, p.row_spacing]);
        }
    }

    fn values(&self) -> usize {
        self.columns as usize * self.rows as usize
    }

    /// How many values reading it gives.
    pub(crate) fn count(&self) -> usize {
        if self.colour { 0 } else { self.values() }
    }

    pub(crate) fn pixels(&self) -> usize {
        self.values()
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SeriesInfo {
    pub number: Option<i32>,
    pub modality: String,
    pub description: String,
    pub images: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RoiInfo {
    /// A place in `images`.
    pub image: usize,
    pub name: String,
    /// As in what a plug-in gives back, such as `polygon` or `mask`.
    pub kind: &'static str,
    pub selected: bool,
    /// It has a mask of pixels.
    pub area: bool,
    /// Columns and rows of the points that make it.
    pub points: Vec<[f64; 2]>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Patient {
    pub name: String,
    pub id: String,
    /// `YYYYMMDD`
    pub born: String,
    pub sex: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VolumeInfo {
    /// Places in `images`, in the direction of the normal.
    pub order: Vec<usize>,
    /// Between the centres of neighbours, in mm.
    pub distance: f64,
}

impl VolumeInfo {
    /// When all images are of one size, parallel, exactly above each other and evenly apart.
    pub fn of(images: &[ImageInfo]) -> Option<Self> {
        let first = images.first()?;
        let (origin, d) = (first.position?, first.directions?);
        let normal = viewer_types::cross(d.columns, d.rows);
        let spacing = first.spacing?;
        let mut order = Vec::with_capacity(images.len());
        for (n, image) in images.iter().enumerate() {
            let (p, e) = (image.position?, image.directions?);
            let step = [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];
            let s = image.spacing?;
            let near = |a: f64, b: f64| (a - b).abs() <= 1e-3 * b.abs();
            let same = (image.columns, image.rows) == (first.columns, first.rows)
                && near(s[0], spacing[0])
                && near(s[1], spacing[1])
                && dot(e.columns, d.columns) > 0.9999
                && dot(e.rows, d.rows) > 0.9999;
            let shift = dot(step, d.columns).abs().max(dot(step, d.rows).abs());
            if !same || image.colour || shift > 0.01 * spacing[0].max(spacing[1]) {
                return None;
            }
            order.push((dot(step, normal), n));
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let steps = order.len().checked_sub(1).filter(|n| *n > 0)?;
        let distance = (order[steps].0 - order[0].0) / steps as f64;
        let even = |w: &[(f64, usize)]| (w[1].0 - w[0].0 - distance).abs() <= 0.02 * distance;
        (distance > 1e-3 && order.windows(2).all(even)).then(|| Self {
            order: order.into_iter().map(|o| o.1).collect(),
            distance,
        })
    }
}

/// Takes the words of a name and the ID of a patient out of a text that somebody has typed.
pub fn scrub(text: &str, patient: &[&str]) -> String {
    let words = |t: &str| -> Vec<String> {
        let words = t.split(|c: char| !c.is_alphanumeric());
        words
            .filter(|w| w.chars().count() > 1)
            .map(str::to_lowercase)
            .collect()
    };
    let known: Vec<String> = patient.iter().flat_map(|p| words(p)).collect();
    let mut out = String::new();
    let mut word = String::new();
    let end = |word: &mut String, out: &mut String| {
        let low = word.to_lowercase();
        // Also when somebody has written both names, or a number, without a space between.
        let found = |k: &String| low == *k || k.chars().count() > 3 && low.contains(k.as_str());
        match known.iter().any(found) {
            true => out.push('*'),
            false => out.push_str(word),
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            end(&mut word, &mut out);
            out.push(c);
        }
    }
    end(&mut word, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(z: f64) -> ImageInfo {
        let mut image = ImageInfo {
            columns: 4,
            rows: 3,
            ..Default::default()
        };
        let plane = PlaneGeometry {
            origin: [-10.0, 5.0, z],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.5,
            row_spacing: 0.5,
        };
        image.place(Some(plane), None);
        image
    }

    #[test]
    fn a_volume_is_ordered_by_position_and_even() {
        let images = [slice(10.0), slice(5.0), slice(7.5)];
        let volume = VolumeInfo::of(&images).unwrap();
        assert_eq!(volume.order, [1, 2, 0]);
        assert_eq!(volume.distance, 2.5);
        assert_eq!(VolumeInfo::of(&[slice(0.0), slice(1.0), slice(3.0)]), None);
        assert_eq!(VolumeInfo::of(&[slice(0.0), slice(0.0)]), None);
        assert_eq!(VolumeInfo::of(&[slice(0.0)]), None);
        let mut other = slice(1.0);
        other.columns = 5;
        assert_eq!(VolumeInfo::of(&[slice(0.0), other]), None);
        // As with a tilted gantry.
        let mut shifted = slice(1.0);
        shifted.position = Some([-10.0, 5.3, 1.0]);
        assert_eq!(VolumeInfo::of(&[slice(0.0), shifted]), None);
    }

    #[test]
    fn names_do_not_reach_a_plug_in_in_other_texts() {
        let patient = ["Example^Maria Li", "EX-20418"];
        let scrub = |t| scrub(t, &patient);
        assert_eq!(scrub("Lesion MARIA, liver"), "Lesion *, liver");
        assert_eq!(scrub("Li 3"), "* 3");
        assert_eq!(scrub("ExampleMaria"), "*");
        assert_eq!(scrub("20418/b"), "*/b");
        assert_eq!(scrub("Axial 1.25"), "Axial 1.25");
        assert_eq!(super::scrub("Axial", &["", "^"]), "Axial");
    }
}
