//! ROIs over several images of a series as bodies for 3D: which there are, their volumes, and
//! their shape. The volume is the one that "Compute Volume" says, in the same words.
//!
//! While the study is open the ROIs are those on its images, also when they are not saved yet.
//! Otherwise they are read from the library.

use super::images::{Facts, InFile, Place};
use super::order::Order;
use super::store::{Store, count};
use super::{Rois, list, values};
use crate::films;
use crate::viewer::ViewId;
use std::collections::BTreeMap;
use std::sync::Arc;
use viewer_library::{Library, SeriesId, StudyId};
use viewer_roi::{Bodies, Roi, SeriesVolume, bodies, volume_over_series};
use viewer_roi_tools::ImageKey;
use viewer_types::{PlaneGeometry, Vec3};

/// More of them are not listed.
pub const MOST_LISTED: usize = 200;
/// Of all bodies in a picture: 32 megabytes on the graphics device.
const VOXELS: usize = 8 << 20;

/// Says which state of the ROIs something was made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    /// In an open study.
    Open(ViewId, u64),
    Saved,
}

/// The ROIs with an area of a study, each with its image.
#[derive(Clone)]
pub struct Drawn {
    pub version: Version,
    rois: Vec<(Place, Arc<Roi>)>,
}

impl Rois {
    /// `None` while they are being read or drawn. Their texts can still be on their way: those
    /// of a tab that is behind another one wait until it is in front again.
    pub fn version(&self) -> Option<Version> {
        let ready = self.loaded && !self.editor.is_active();
        ready.then(|| Version::Open(self.view, self.document.revision()))
    }

    /// All of them, for a thread.
    pub fn drawn(&self) -> Option<Drawn> {
        let version = self.version()?;
        let mut rois = Vec::new();
        for key in self.document.images() {
            let Some(place) = self.images.place(key) else {
                continue;
            };
            let its = self.document.rois(key).map(|r| r.1);
            let its = its.filter(|r| list::has_area(&r.shape));
            rois.extend(its.map(|r| (place.clone(), Arc::clone(r))));
        }
        Some(Drawn { version, rois })
    }
}

impl Drawn {
    /// As they were saved last. Waits for the files.
    pub fn saved(library: &Library, study: StudyId) -> Result<Self, String> {
        let store = Store {
            library: library.clone(),
            study,
        };
        let loaded = store.load()?;
        if !loaded.choices.is_empty() {
            let why = "There are several versions of the ROIs. Open the study and choose one.";
            return Err(why.into());
        }
        let rois = loaded.rois.into_iter();
        let rois = rois.filter(|r| list::has_area(&r.roi.shape));
        Ok(Self {
            version: Version::Saved,
            rois: rois.map(|r| (r.place, Arc::new(r.roi))).collect(),
        })
    }
}

/// Where the images of a series are, from their files.
pub struct Planes {
    places: Vec<Place>,
    in_file: Vec<Option<PlaneGeometry>>,
    /// The same with the size that somebody calibrated.
    measured: Vec<Option<PlaneGeometry>>,
    by_hand: Vec<bool>,
}

impl Planes {
    /// Reads every file. `None` when it was stopped.
    pub fn read(
        library: &Library,
        study: StudyId,
        series: SeriesId,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, String> {
        let order = Order::read(library, study)?;
        let of = order.series.into_iter().find(|s| s.id == series);
        let places = of.ok_or("The series is not in the study any more.")?.places;
        let images = films::source();
        let mut out = Self {
            in_file: Vec::with_capacity(places.len()),
            measured: Vec::with_capacity(places.len()),
            by_hand: Vec::with_capacity(places.len()),
            places,
        };
        for (i, place) in out.places.iter().enumerate() {
            if stop() {
                return Ok(None);
            }
            let facts = Facts::read(ImageKey(i as u64), place, &images)?;
            let by_hand = facts.source.spacing.is_by_hand();
            let measured = facts.source.geometry.map(|mut plane| {
                if by_hand {
                    [plane.col_spacing, plane.row_spacing] = facts.source.spacing.pixel();
                }
                plane
            });
            let in_file = facts.source.geometry.map(|mut plane| {
                if let InFile::True(size) = facts.in_file {
                    [plane.col_spacing, plane.row_spacing] = size;
                }
                plane
            });
            out.in_file.push(in_file);
            out.measured.push(measured);
            out.by_hand.push(by_hand);
        }
        Ok(Some(out))
    }
}

/// All ROIs of a series that have the same name.
#[derive(Clone)]
pub struct Solid {
    pub name: String,
    /// That of the first of its ROIs.
    pub color: [f32; 3],
    pub volume: Result<SeriesVolume, String>,
    pub by_hand: bool,
    pub generated: usize,
    /// With the number of their image in the series.
    rois: Vec<(usize, Arc<Roi>)>,
}

impl Solid {
    /// Can be shown as a body.
    pub fn is_solid(&self) -> bool {
        self.volume.is_ok()
    }

    /// The value and how it was made, a line each.
    pub fn lines(&self) -> Vec<String> {
        match &self.volume {
            Ok(volume) => about(volume, self.by_hand, self.generated),
            Err(why) => vec![format!("No volume: {why}.")],
        }
    }

    /// The corners of a box in the patient that its outlines are in.
    pub fn corners(&self, planes: &Planes) -> Vec<Vec3> {
        let mut ends = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for (image, roi) in &self.rois {
            let Some(Some(plane)) = planes.in_file.get(*image) else {
                continue;
            };
            for at in super::paper::around(roi) {
                let p = plane.pixel_to_patient(at[0], at[1]);
                for i in 0..3 {
                    ends[0][i] = ends[0][i].min(p[i]);
                    ends[1][i] = ends[1][i].max(p[i]);
                }
            }
        }
        if ends[0][0] > ends[1][0] {
            return Vec::new();
        }
        let corner = |c: usize| std::array::from_fn(|i| ends[c >> i & 1][i]);
        (0..8).map(corner).collect()
    }

    /// `12.345 cm³`
    pub fn value(&self) -> String {
        match &self.volume {
            Ok(volume) => values::volume(volume.mm3),
            Err(_) => "no volume".into(),
        }
    }
}

/// What a volume over a series is, and how it was computed.
pub fn about(found: &SeriesVolume, by_hand: bool, generated: usize) -> Vec<String> {
    let scale = if by_hand { " calibrated by hand" } else { "" };
    let mut out = vec![
        format!("Volume {}{scale}", values::volume(found.mm3)),
        format!(
            "{} on {}",
            count(found.rois, "ROI", "ROIs"),
            count(found.slices, "image", "images")
        ),
        format!(
            "Largest distance between images with an ROI: {:.2} mm",
            found.max_gap_mm
        ),
    ];
    if by_hand {
        out.push(
            "By hand: the areas, from the size of the pixels that was calibrated by hand. From \
             the files: the distances between the images."
                .into(),
        );
    }
    if generated > 0 {
        out.push(format!(
            "{} generated between drawn ones.",
            count(generated, "of these ROIs was", "of these ROIs were")
        ));
    }
    if !found.missing.is_empty() {
        let numbers = found.missing.iter().take(12).map(|i| (i + 1).to_string());
        let mut numbers = numbers.collect::<Vec<_>>().join(", ");
        if found.missing.len() > 12 {
            numbers += " and others";
        }
        let images = count(found.missing.len(), "image has", "images have");
        out.push(format!(
            "{images} no ROI in between: {numbers}. The area there is taken from the neighbours."
        ));
    }
    out.push(
        "From the first to the last image with an ROI. Half a slice beyond each end is not added."
            .into(),
    );
    out
}

/// The ROIs of a series by their names, in the order of the alphabet.
pub fn solids(drawn: &Drawn, planes: &Planes) -> Vec<Solid> {
    let at: std::collections::HashMap<_, usize> = planes
        .places
        .iter()
        .enumerate()
        .map(|(i, p)| ((p.image, p.source.frame), i))
        .collect();
    let mut groups = BTreeMap::<String, Vec<(usize, Arc<Roi>)>>::new();
    for (place, roi) in &drawn.rois {
        if let Some(i) = at.get(&(place.image, place.source.frame)) {
            let group = groups.entry(roi.name.clone()).or_default();
            group.push((*i, Arc::clone(roi)));
        }
    }
    let measured: Option<Vec<PlaneGeometry>> = planes.measured.iter().copied().collect();
    let all = groups.into_iter().take(MOST_LISTED);
    all.map(|(name, rois)| {
        let refs: Vec<(usize, &Roi)> = rois.iter().map(|(i, r)| (*i, &**r)).collect();
        let volume = match &measured {
            Some(series) => volume_over_series(series, &refs).map_err(|e| e.to_string()),
            None => Err("not all images of the series have a position in the patient".into()),
        };
        Solid {
            name,
            color: rois.first().map_or([1.0; 3], |r| r.1.color),
            volume,
            // As "Compute Volume" says it.
            by_hand: planes.by_hand.iter().any(|b| *b),
            generated: rois.iter().filter(|r| r.1.is_generated()).count(),
            rois,
        }
    })
    .collect()
}

/// The shape of some of them, where their images are in the patient. `None` when stopped.
pub fn shape(
    solids: &[Solid],
    planes: &Planes,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Bodies>, String> {
    let series: Option<Vec<PlaneGeometry>> = planes.in_file.iter().copied().collect();
    let series = series.ok_or("Not all images of the series have a position in the patient.")?;
    let groups: Vec<Vec<(usize, &Roi)>> = solids
        .iter()
        .map(|s| s.rois.iter().map(|(i, r)| (*i, &**r)).collect())
        .collect();
    bodies(&series, &groups, VOXELS, stop).map_err(|e| format!("No body: {e}."))
}
