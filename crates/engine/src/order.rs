//! The order in which the images of a series are shown.

use viewer_types::PlaneGeometry;

use crate::source::FrameHeader;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    InstanceNumber,
    /// Slice Location of the file.
    SliceLocation,
}

/// What an image is put in order by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SortKey {
    pub instance_number: Option<i32>,
    pub slice_location: Option<f64>,
    /// In a file with several.
    pub frame: u32,
}

impl SortKey {
    pub fn of(header: &FrameHeader) -> Self {
        let place = header.geometry.as_ref().map(location);
        Self {
            instance_number: header.file.instance_number,
            slice_location: place.or(header.slice_location),
            frame: header.frame,
        }
    }
}

/// As Horos works it out: the position along the axis of the patient that the images are
/// most across to.
fn location(plane: &PlaneGeometry) -> f64 {
    let normal = plane.normal().map(f64::abs);
    let main = if normal[0] > normal[1] && normal[0] > normal[2] {
        0
    } else if normal[1] > normal[0] && normal[1] > normal[2] {
        1
    } else {
        2
    };
    plane.origin[main]
}

/// The places of the images in their new order. Those that do not say it come last in both
/// directions, and those that say the same stay as they are.
pub fn sorted(keys: &[SortKey], by: SortBy, descending: bool) -> Vec<usize> {
    let value = |i: usize| {
        let key = keys[i];
        let value = match by {
            SortBy::InstanceNumber => key.instance_number.map(f64::from),
            SortBy::SliceLocation => key.slice_location,
        };
        value.filter(|v| v.is_finite()).map(|v| (v, key.frame))
    };
    let mut places: Vec<usize> = (0..keys.len()).collect();
    places.sort_by(|a, b| match (value(*a), value(*b)) {
        (Some(a), Some(b)) => {
            let order = a.0.total_cmp(&b.0);
            // The frames of a file have one number.
            let order = match by {
                SortBy::InstanceNumber => order.then(a.1.cmp(&b.1)),
                SortBy::SliceLocation => order,
            };
            if descending { order.reverse() } else { order }
        }
        (a, b) => a.is_none().cmp(&b.is_none()),
    });
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(number: Option<i32>, place: Option<f64>, frame: u32) -> SortKey {
        SortKey {
            instance_number: number,
            slice_location: place,
            frame,
        }
    }

    #[test]
    fn both_directions_and_images_that_say_nothing() {
        let keys = [
            key(Some(10), Some(5.0), 0),
            key(None, None, 0),
            key(Some(2), Some(7.5), 0),
            key(Some(1), Some(-3.0), 0),
            key(Some(2), Some(7.5), 0),
        ];
        let by = |by, descending| sorted(&keys, by, descending);
        assert_eq!(by(SortBy::InstanceNumber, false), [3, 2, 4, 0, 1]);
        assert_eq!(by(SortBy::InstanceNumber, true), [0, 2, 4, 3, 1]);
        assert_eq!(by(SortBy::SliceLocation, false), [3, 0, 2, 4, 1]);
        assert_eq!(by(SortBy::SliceLocation, true), [2, 4, 0, 3, 1]);
    }

    #[test]
    fn frames_of_one_file_go_with_the_number() {
        let keys: Vec<SortKey> = (0..4).map(|i| key(Some(1), None, i)).collect();
        assert_eq!(sorted(&keys, SortBy::InstanceNumber, true), [3, 2, 1, 0]);
        assert_eq!(sorted(&keys, SortBy::SliceLocation, true), [0, 1, 2, 3]);
    }

    #[test]
    fn the_place_is_along_the_axis_across_the_image() {
        let plane = |row_dir, col_dir| PlaneGeometry {
            origin: [1.0, 2.0, 3.0],
            row_dir,
            col_dir,
            col_spacing: 1.0,
            row_spacing: 1.0,
        };
        let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]);
        assert_eq!(location(&plane(x, y)), 3.0);
        assert_eq!(location(&plane(x, z)), 2.0);
        assert_eq!(location(&plane(y, z)), 1.0);
    }
}
