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
                rows.push(vec![name.clone(), place.clone(), what(&m), amount(&m)]);
            }
        }
    }
    Table {
        columns: columns.map(str::to_owned).to_vec(),
        rows,
    }
}

fn what(m: &Measurement) -> String {
    let mut text = m.quantity.meaning.to_string();
    let more = [&m.derivation, &m.method].into_iter().flatten();
    let more: Vec<_> = more.map(|c| c.meaning.as_ref()).collect();
    if !more.is_empty() {
        text += &format!(" ({})", more.join(", "));
    }
    text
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
