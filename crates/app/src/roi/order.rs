//! The images of a study in the order of its series. Commands that go beyond the image on the
//! screen need it, and the list of ROIs names images by it.

use super::images::Place;
use super::is_roi_series;
use std::collections::HashMap;
use viewer_library::{ImageId, Library, SeriesId, StudyId};

#[derive(Clone, Debug)]
pub struct SeriesImages {
    pub id: SeriesId,
    /// Number and description.
    pub title: String,
    pub places: Vec<Place>,
}

#[derive(Default)]
pub struct Order {
    pub series: Vec<SeriesImages>,
    at: HashMap<(ImageId, u32), (usize, usize)>,
}

impl Order {
    /// Asks the library, so not on the thread of the window.
    pub fn read(library: &Library, study: StudyId) -> Result<Self, String> {
        let mut out = Self::default();
        for row in library.series(study).map_err(|e| e.to_string())? {
            if row.frame_count == 0 || is_roi_series(&row) {
                continue;
            }
            let entries = library.frame_entries(row.id).map_err(|e| e.to_string())?;
            let number = row.series_number.map(|n| n.to_string());
            let title = [number.unwrap_or_default(), row.description.clone()];
            let title = title.join(" ");
            let places = entries.into_iter().map(|e| Place {
                image: e.image,
                source: e.source,
            });
            out.series.push(SeriesImages {
                id: row.id,
                title: match title.trim() {
                    "" => "without a name".into(),
                    title => title.into(),
                },
                places: places.collect(),
            });
        }
        for (s, series) in out.series.iter().enumerate() {
            for (i, place) in series.places.iter().enumerate() {
                let key = (place.image, place.source.frame);
                out.at.entry(key).or_insert((s, i));
            }
        }
        Ok(out)
    }

    /// The series, and the place in it, both from 0.
    pub fn find(&self, place: &Place) -> Option<(usize, usize)> {
        self.at.get(&(place.image, place.source.frame)).copied()
    }

    pub fn series_of(&self, place: &Place) -> Option<&SeriesImages> {
        self.series.get(self.find(place)?.0)
    }

    /// Where an image is, for the user.
    pub fn name(&self, place: &Place) -> String {
        match self.find(place) {
            Some((s, i)) => {
                let series = &self.series[s];
                format!(
                    "Series {}, image {} of {}",
                    series.title,
                    i + 1,
                    series.places.len()
                )
            }
            None => "Not in the library".into(),
        }
    }
}
