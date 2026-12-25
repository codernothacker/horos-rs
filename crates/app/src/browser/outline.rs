//! Studies that are opened into their series, as lines of the list. Only the studies are in the
//! query, so everything else about the list goes on by their number in it.

use std::collections::{BTreeMap, HashMap};
use viewer_library::{SeriesRow, StudyId};

/// What a line of the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// By its place among the studies.
    Study(u32),
    /// The study, and the place of the series in it.
    Series(u32, usize),
}

/// The series of an open study, from the library.
enum Series {
    Due,
    Asked,
    /// Shown, but not the newest any more.
    Old(Vec<SeriesRow>),
    Known(Vec<SeriesRow>),
}

impl Series {
    fn rows(&self) -> &[SeriesRow] {
        match self {
            Self::Old(rows) | Self::Known(rows) => rows,
            _ => &[],
        }
    }
}

#[derive(Default)]
pub struct Outline {
    open: HashMap<StudyId, Series>,
    /// Where the open studies are in the list.
    places: BTreeMap<u32, StudyId>,
}

impl Outline {
    pub fn is_open(&self, study: StudyId) -> bool {
        self.open.contains_key(&study)
    }

    pub fn open(&mut self, index: u32, study: StudyId) {
        self.open.entry(study).or_insert(Series::Due);
        self.places.insert(index, study);
    }

    pub fn close(&mut self, study: StudyId) {
        self.open.remove(&study);
        self.places.retain(|_, s| *s != study);
    }

    pub fn series(&self, study: StudyId) -> &[SeriesRow] {
        self.open.get(&study).map_or(&[], Series::rows)
    }

    /// Studies whose series have to be read. Each is named once.
    pub fn wanted(&mut self) -> Vec<StudyId> {
        let mut wanted = Vec::new();
        for (study, series) in &mut self.open {
            let old = match series {
                Series::Due => Series::Asked,
                Series::Old(rows) => Series::Known(std::mem::take(rows)),
                _ => continue,
            };
            *series = old;
            wanted.push(*study);
        }
        wanted
    }

    pub fn arrived(&mut self, study: StudyId, rows: Vec<SeriesRow>) {
        if let Some(series) = self.open.get_mut(&study) {
            *series = Series::Known(rows);
        }
    }

    /// The library has changed. What is shown stays until the new series are there.
    pub fn read_again(&mut self) {
        for series in self.open.values_mut() {
            if let Series::Known(rows) = series {
                *series = Series::Old(std::mem::take(rows));
            }
        }
    }

    /// Whether `known` has the place of every open study.
    pub fn all_in(&self, known: impl Fn(StudyId) -> bool) -> bool {
        self.open.keys().copied().all(known)
    }

    /// The list is another one. Studies that are not in it any more are closed, but only when
    /// all places are known. Until then they are not shown as open.
    pub fn follow(&mut self, more_to_come: bool, place: impl Fn(StudyId) -> Option<u32>) {
        self.places.clear();
        self.open.retain(|study, _| {
            let index = place(*study);
            if let Some(index) = index {
                self.places.insert(index, *study);
            }
            index.is_some() || more_to_come
        });
    }

    pub fn is_settled(&self) -> bool {
        let known = |s: &Series| matches!(s, Series::Known(_));
        self.open.values().all(known)
    }

    /// Lines of the open studies before this one, or of all.
    fn extra(&self, before: Option<u32>) -> u32 {
        let places = self.places.range(..before.unwrap_or(u32::MAX));
        places.map(|(_, s)| self.series(*s).len() as u32).sum()
    }

    pub fn lines(&self, studies: u32) -> u32 {
        studies + self.extra(None)
    }

    pub fn line_of(&self, study: u32) -> u32 {
        study + self.extra(Some(study))
    }

    pub fn at(&self, line: u32) -> Line {
        let mut more = 0;
        for (index, study) in &self.places {
            let top = index + more;
            if line <= top {
                break;
            }
            let series = self.series(*study).len() as u32;
            if line <= top + series {
                return Line::Series(*index, (line - top - 1) as usize);
            }
            more += series;
        }
        Line::Study(line - more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(n: usize) -> Vec<SeriesRow> {
        let row = |i| SeriesRow {
            id: viewer_library::SeriesId(i as i64),
            study: StudyId(1),
            merged_from: None,
            series_instance_uids: Vec::new(),
            split_label: String::new(),
            series_number: None,
            modality: String::new(),
            description: String::new(),
            protocol: String::new(),
            date: String::new(),
            time: String::new(),
            comment: String::new(),
            image_count: 0,
            frame_count: 0,
            key_image_count: 0,
            representative: None,
        };
        (0..n).map(row).collect()
    }

    #[test]
    fn lines_and_studies_fit_together() {
        let mut o = Outline::default();
        assert_eq!((o.lines(5), o.at(3), o.line_of(3)), (5, Line::Study(3), 3));
        o.open(1, StudyId(11));
        o.open(3, StudyId(13));
        assert_eq!(o.lines(5), 5, "their series are not read yet");
        assert_eq!(o.wanted().len(), 2);
        assert!(o.wanted().is_empty() && !o.is_settled());
        o.arrived(StudyId(11), series(2));
        o.arrived(StudyId(13), series(1));
        o.arrived(StudyId(99), series(9));
        assert!(o.is_settled());
        let lines: Vec<Line> = (0..o.lines(5)).map(|l| o.at(l)).collect();
        let (study, part) = (Line::Study, Line::Series);
        let wanted = [
            study(0),
            study(1),
            part(1, 0),
            part(1, 1),
            study(2),
            study(3),
            part(3, 0),
            study(4),
        ];
        assert_eq!(lines, wanted);
        for (at, line) in lines.iter().enumerate() {
            if let Line::Study(index) = line {
                assert_eq!(o.line_of(*index), at as u32);
            }
        }

        // The list is sorted in another way, and one of them is hidden.
        o.follow(true, |_| None);
        assert_eq!((o.lines(2), o.is_open(StudyId(13))), (2, true));
        o.follow(false, |s| (s == StudyId(11)).then_some(0));
        assert!(!o.is_open(StudyId(13)));
        assert_eq!((o.lines(2), o.at(1), o.at(3)), (4, part(0, 0), study(1)));
        o.read_again();
        assert_eq!(o.lines(2), 4, "they stay until they are read again");
        assert_eq!(o.wanted(), [StudyId(11)]);
        o.close(StudyId(11));
        assert_eq!((o.lines(2), o.at(1)), (2, study(1)));
    }
}
