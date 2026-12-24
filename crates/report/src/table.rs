//! Tables for a report.

use viewer_roi_store::{Measurement, RoiSet, SourceImage, measurements};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// One row for each measured value. `image` names an image for people, such as
/// `Series 2, image 14`.
pub fn measurement_table(set: &RoiSet, image: impl Fn(&SourceImage) -> String) -> Table {
    let columns = ["Name", "Image", "Measurement", "Value"];
    let mut rows = Vec::new();
    for source in &set.images {
        for (i, entry) in source.rois.iter().enumerate() {
            let name = entry.roi.name.trim();
            let name = match name.is_empty() {
                true => format!("ROI {}", i + 1),
                false => name.to_owned(),
            };
            let place = image(&source.image);
            for m in measurements(&source.image, entry) {
                if let Some(what) = what(&m) {
                    rows.push(vec![name.clone(), place.clone(), what, amount(&m)]);
                }
            }
        }
    }
    Table {
        columns: columns.map(str::to_owned).to_vec(),
        rows,
    }
}

/// Said to nobody in a report. The table that the ROI tools write has them.
const LEFT_OUT: [&str; 2] = [
    // Number of pixels
    "130922",
    // The sum of all values
    "255619001",
];

/// Short, such as `Mean` of values, whose kind the unit tells. How it was measured is in the
/// object of the ROIs.
fn what(m: &Measurement) -> Option<String> {
    let code = m.derivation.as_ref().unwrap_or(&m.quantity);
    (!LEFT_OUT.contains(&&*code.value)).then(|| code.meaning.to_string())
}

fn amount(m: &Measurement) -> String {
    let Some(value) = m.value else {
        return "cannot be measured".into();
    };
    // More would look more exact than it is. Small values keep three digits.
    let places = match value.abs() {
        _ if value.fract() == 0.0 => 0,
        v if v >= 1.0 => 1,
        v if v >= 0.1 => 3,
        _ => 5,
    };
    let unit = match &*m.unit.value {
        "mm2" => "mm²",
        "deg" => "°",
        "1" => "",
        "[hnsf'U]" => "HU",
        "{pixels}" => "pixels",
        "g/ml{SUVbw}" => "g/ml (SUVbw)",
        other => other,
    };
    let space = if unit.is_empty() || unit == "°" {
        ""
    } else {
        " "
    };
    format!("{value:.places$}{space}{unit}")
}
