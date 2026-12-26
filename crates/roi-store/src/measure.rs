use viewer_roi::{LengthUnit, Roi, Shape, Spacing, Stats, angle_degrees, parts};

use crate::codes::{self, Code};
use crate::{RoiEntry, SourceImage, ValueUnit};

/// A measured value with its meaning.
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    pub quantity: Code,
    /// `None` if it cannot be computed, such as an angle with an arm of no length.
    pub value: Option<f64>,
    /// In a file the unit belongs to the value. Read without one, it is "no units".
    pub unit: Code,
    /// How one value was made of many: mean, maximum and so on.
    pub derivation: Option<Code>,
    pub method: Option<Code>,
}

/// What [`crate::save`] writes for an ROI: length, angle, area and perimeter as far as the
/// shape has them, and the statistics of the entry. Lengths are in mm, or in pixels if
/// the image has no scale.
pub fn measurements(image: &SourceImage, entry: &RoiEntry) -> Vec<Measurement> {
    let spacing = image.spacing_of(&entry.roi);
    let mut out = geometric(&entry.roi, spacing);
    if let Some(stats) = &entry.stats {
        let how = if image.values_changed {
            codes::CHANGED_PIXELS
        } else {
            codes::PIXEL_CENTRES
        };
        out.extend(statistics(stats, &image.value_unit, &how));
    }
    out
}

fn geometric(roi: &Roi, spacing: Spacing) -> Vec<Measurement> {
    let (length, area) = match spacing.unit() {
        LengthUnit::Millimetre => (codes::MM, codes::MM2),
        LengthUnit::Pixel => (codes::PIXELS, codes::PIXELS),
    };
    let scale = match (spacing.is_by_hand(), spacing.may_be_magnified()) {
        (true, true) => Some(codes::BY_HAND_AT_DETECTOR),
        (true, false) => Some(codes::BY_HAND),
        (false, true) => Some(codes::AT_DETECTOR),
        (false, false) => None,
    };
    let make = |quantity, value: Option<f64>, unit: &Code, method: Option<Code>| Measurement {
        quantity,
        // An empty sum is -0, which nobody should have to read.
        value: value.filter(|v| v.is_finite()).map(|v| v + 0.0),
        unit: unit.clone(),
        derivation: None,
        method: scale.clone().or(method),
    };
    let area_method = match roi.shape {
        Shape::Oval { .. } => codes::ELLIPSE_AREA,
        Shape::Brush(_) => codes::PIXEL_AREA,
        _ => codes::POLYGON_AREA,
    };
    let angle = || {
        let quantity = match roi.shape {
            Shape::Cobb { .. } => codes::COBB_ANGLE,
            Shape::Perpendicular { .. } => return None,
            _ => codes::ANGLE,
        };
        let value = angle_degrees(&roi.shape, spacing);
        // An angle does not change with the magnification, but it does with the ratio of the
        // sides of a pixel.
        let [col, row] = spacing.pixel();
        let by_hand = spacing.is_by_hand() && (col / row - 1.0).abs() > 1e-6;
        Some(Measurement {
            method: scale.clone().filter(|_| by_hand),
            ..make(quantity, value, &codes::DEGREE, None)
        })
    };
    match &roi.shape {
        Shape::Length { .. } => {
            vec![make(codes::LENGTH, roi.length(spacing), &length, None)]
        }
        Shape::OpenPolygon(_) => {
            vec![make(codes::PATH_LENGTH, roi.length(spacing), &length, None)]
        }
        Shape::Axis(_) | Shape::Perpendicular { .. } => {
            let names = match roi.shape {
                Shape::Axis(_) => vec![codes::AXIS_1, codes::AXIS_2],
                _ => vec![codes::LINE_A, codes::LINE_B, codes::LINE_C, codes::DISTANCE],
            };
            let parts = parts(&roi.shape, spacing).into_iter().zip(names);
            let lengths = parts.map(|((_, v), name)| make(name, Some(v), &length, None));
            lengths.chain(angle()).collect()
        }
        Shape::Angle { .. } | Shape::Cobb { .. } => angle().into_iter().collect(),
        Shape::Rect { .. }
        | Shape::Oval { .. }
        | Shape::ClosedPolygon(_)
        | Shape::Pencil(_)
        | Shape::Brush(_) => vec![
            make(codes::AREA, roi.area(spacing), &area, Some(area_method)),
            make(codes::PERIMETER, roi.perimeter(spacing), &length, None),
        ],
        // A layer is a picture and has nothing to measure.
        Shape::Point(_) | Shape::Text { .. } | Shape::Arrow { .. } | Shape::Layer(_) => Vec::new(),
    }
}

fn statistics(stats: &Stats, unit: &ValueUnit, how: &Code) -> Vec<Measurement> {
    let quantity = match unit {
        ValueUnit::Hounsfield => Some(codes::ATTENUATION),
        ValueUnit::SuvBodyWeight => Some(codes::SUV_BW),
        ValueUnit::Other { quantity, .. } => Some(quantity.clone()),
        // There is no code for "pixel value", so the derivation says all there is.
        ValueUnit::Unknown | ValueUnit::BecquerelPerMl => None,
    };
    let derived = |derivation: Code, value: Option<f64>| Measurement {
        quantity: quantity.clone().unwrap_or(derivation.clone()),
        value: value.filter(|v| v.is_finite()),
        unit: unit.unit(),
        derivation: quantity.is_some().then_some(derivation),
        method: Some(how.clone()),
    };
    vec![
        Measurement {
            quantity: codes::PIXEL_COUNT,
            value: Some(stats.count as f64),
            unit: codes::PIXELS,
            derivation: None,
            method: Some(how.clone()),
        },
        derived(codes::MEAN, Some(stats.mean)),
        derived(codes::SD, stats.sd),
        derived(codes::MINIMUM, Some(stats.min)),
        derived(codes::MAXIMUM, Some(stats.max)),
        derived(codes::MEDIAN, Some(stats.median)),
        derived(codes::TOTAL, Some(stats.sum)),
    ]
}
