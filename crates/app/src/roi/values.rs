//! The measured values of an ROI as text. Each has its unit, and says when it holds at the
//! detector or in pixels only.

use super::images::Facts;
use std::sync::Arc;
use viewer_engine::{FrameHeader, PixelUnit};
use viewer_roi::{
    Histogram, LengthUnit, Roi, Shape, Spacing, Stats, StatsError, angle_degrees, format_length_mm,
};
use viewer_roi_store::Measurement;

/// Beside a length that is larger than it was in the patient.
pub const AT_DETECTOR: &str = "at the detector";

/// Statistics of the outline of `of`, and of no other one.
#[derive(Clone, Debug)]
pub struct Measured {
    pub of: Arc<Roi>,
    pub result: Result<Stats, StatsError>,
    /// Only when it was asked for.
    pub histogram: Option<Result<Histogram, StatsError>>,
}

/// What is known of the pixels under an ROI.
#[derive(Clone, Copy, Debug)]
pub enum Pixels<'a> {
    /// They are being counted, or the outline is moving.
    Coming,
    Known(&'a Result<Stats, StatsError>),
    /// The image cannot be decoded.
    Unreadable,
}

pub fn number(v: f64) -> String {
    match v.abs() {
        // A mean of whole numbers can miss one by the rounding of the sum.
        a if (v - v.round()).abs() <= a * 1e-12 && a < 1e6 => format!("{v:.0}"),
        a if a < 1.0 => format!("{v:.4}"),
        a if a < 100.0 => format!("{v:.2}"),
        a if a < 1e6 => format!("{v:.1}"),
        _ => format!("{v:.3e}"),
    }
}

/// With a unit always, in pixels when nothing else is known.
pub fn length(value: f64, spacing: Spacing) -> String {
    match spacing.unit() {
        LengthUnit::Millimetre => {
            // 9.99999 mm is 1 cm, as the digits say.
            let value = (value * 1e4).round() / 1e4;
            note(format_length_mm(value), spacing.may_be_magnified())
        }
        LengthUnit::Pixel => in_pixels(value),
    }
}

pub fn area(value: f64, spacing: Spacing) -> String {
    match spacing.unit() {
        LengthUnit::Millimetre => note(area_mm2(value), spacing.may_be_magnified()),
        LengthUnit::Pixel => in_pixels(value),
    }
}

fn in_pixels(value: f64) -> String {
    format!("{value:.1} pixels")
}

fn area_mm2(value: f64) -> String {
    match value {
        v if v < 100.0 => format!("{v:.3} mm\u{b2}"),
        v => format!("{:.3} cm\u{b2}", v / 100.0),
    }
}

/// A value for the table of a report. Reads as it does beside the ROI on the image.
pub fn of_measurement(m: &Measurement) -> String {
    let Some(value) = m.value else {
        return "cannot be measured".into();
    };
    let magnified = (m.method.as_ref()).is_some_and(|c| c.value == "AT_DETECTOR");
    match &*m.unit.value {
        "mm" => note(format_length_mm(value), magnified),
        "mm2" => note(area_mm2(value), magnified),
        "{pixels}" => in_pixels(value),
        "deg" => format!("{value:.1}\u{b0}"),
        "1" => number(value),
        "[hnsf'U]" => format!("{} HU", number(value)),
        "g/ml{SUVbw}" => format!("{} SUV", number(value)),
        unit => format!("{} {unit}", number(value)),
    }
}

pub fn volume(mm3: f64) -> String {
    if mm3 < 1000.0 {
        format!("{mm3:.2} mm\u{b3}")
    } else {
        format!("{:.3} cm\u{b3}", mm3 / 1000.0)
    }
}

fn note(text: String, magnified: bool) -> String {
    if magnified {
        format!("{text} {AT_DETECTOR}")
    } else {
        text
    }
}

/// The unit of pixel values as the image shows them.
pub fn unit_of(facts: &Facts) -> &str {
    unit_in(&facts.header)
}

fn unit_in(header: &FrameHeader) -> &str {
    match (&header.unit, header.color) {
        (_, true) => "(mean of R, G and B)",
        (PixelUnit::Unspecified, _) => "(no unit)",
        (unit, _) => unit.label(),
    }
}

/// Whether statistics can be made at all.
pub fn has_pixels(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Rect { .. }
            | Shape::Oval { .. }
            | Shape::ClosedPolygon(_)
            | Shape::OpenPolygon(_)
            | Shape::Pencil(_)
            | Shape::Point(_)
            | Shape::Brush(_)
    )
}

/// An open polygon has a length. What a line from its end to its start would enclose is not
/// shown beside it, as nobody has drawn that.
pub fn shows_pixels(shape: &Shape) -> bool {
    has_pixels(shape) && !matches!(shape, Shape::OpenPolygon(_))
}

/// Length, angle and area.
pub fn geometry(roi: &Roi, facts: &Facts) -> Vec<String> {
    let (spacing, why) = facts.spacing_of(roi);
    let mut out = Vec::new();
    match &roi.shape {
        Shape::Angle { .. } | Shape::Cobb { .. } => {
            let what = if matches!(roi.shape, Shape::Cobb { .. }) {
                "Cobb angle"
            } else {
                "Angle"
            };
            match angle_degrees(&roi.shape, spacing) {
                Some(v) => out.push(format!("{what} {v:.1}\u{b0}")),
                None => out.push(format!("{what}: a side has no length")),
            }
        }
        Shape::Point(p) => {
            let at = [p.x, p.y].map(|v| (v + 0.5).floor());
            out.push(format!("X {} Y {}", at[0], at[1]));
            if let Some(plane) = &facts.source.geometry {
                let [x, y, z] = plane.pixel_to_patient(p.x, p.y);
                out.push(format!("{x:.1}, {y:.1}, {z:.1} mm in the patient"));
            }
        }
        Shape::Text { .. } | Shape::Arrow { .. } => {}
        _ => {
            if let Some(v) = roi.length(spacing) {
                out.push(format!("Length {}", length(v, spacing)));
            }
            let closed = !matches!(roi.shape, Shape::OpenPolygon(_));
            if let Some(v) = roi.area(spacing).filter(|_| closed) {
                out.push(format!("Area {}", area(v, spacing)));
            }
            if let Some(v) = roi.perimeter(spacing) {
                out.push(format!("Perimeter {}", length(v, spacing)));
            }
        }
    }
    if !out.is_empty() {
        out.extend(why.map(|why| format!("In pixels: {why}")));
        if roi.smoothing_unknown() {
            out.push("Taken as a smooth curve; the file does not say".into());
        }
    }
    out
}

/// Mean and the like. Nothing for an ROI without an area.
pub fn statistics(roi: &Roi, facts: &Facts, pixels: Pixels) -> Vec<String> {
    statistics_in(roi, &facts.header, pixels)
}

/// The same for an image that is not the one in the file.
pub fn statistics_in(roi: &Roi, header: &FrameHeader, pixels: Pixels) -> Vec<String> {
    if !shows_pixels(&roi.shape) {
        return Vec::new();
    }
    let stats = match pixels {
        Pixels::Coming => return vec!["Pixel values: \u{2026}".into()],
        Pixels::Unreadable => return vec!["Pixel values: the image cannot be read".into()],
        Pixels::Known(Err(e)) => return vec![format!("Pixel values: {e}")],
        Pixels::Known(Ok(stats)) => stats,
    };
    let unit = unit_in(header);
    let suv = header
        .suv_factor
        .filter(|_| header.unit != PixelUnit::SuvBodyWeight);
    if matches!(roi.shape, Shape::Point(_)) {
        let mut out = vec![format!("Value {} {unit}", number(stats.mean))];
        out.extend(suv.map(|f| format!("SUV {:.2}", stats.mean * f)));
        return out;
    }
    let sd = stats
        .sd
        .map_or("SD: one pixel only".into(), |v| format!("SD {}", number(v)));
    let mut out = vec![
        format!("Mean {} {unit}  {sd}", number(stats.mean)),
        format!(
            "Min {}  Max {} {unit}  {} pixels",
            number(stats.min),
            number(stats.max),
            stats.count
        ),
    ];
    out.extend(suv.map(|f| {
        let [mean, max] = [stats.mean, stats.max].map(|v| v * f);
        format!("SUV mean {mean:.2}  SUV max {max:.2}")
    }));
    out
}

/// Everything beside the ROI.
pub fn lines(roi: &Roi, facts: &Facts, pixels: Pixels) -> Vec<String> {
    let mut out = geometry(roi, facts);
    out.extend(statistics(roi, facts, pixels));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_roi::Point;

    #[test]
    fn units_and_doubts_are_always_written() {
        let mm = Spacing::millimetres(0.5, 0.5).unwrap();
        assert_eq!(length(5.0, mm), "5.000 mm");
        assert_eq!(length(25.0, mm), "2.500 cm");
        assert_eq!(area(99.0, mm), "99.000 mm\u{b2}");
        assert_eq!(area(250.0, mm), "2.500 cm\u{b2}");
        assert_eq!(length(12.34, Spacing::PIXELS), "12.3 pixels");
        assert_eq!(area(12.34, Spacing::PIXELS), "12.3 pixels");
        let detector = viewer_dicom_core::PixelSpacing {
            row: 0.2,
            column: 0.2,
            source: viewer_dicom_core::SpacingSource::ImagerPixelSpacing,
        };
        let detector = Spacing::of_header(&detector).unwrap();
        assert_eq!(length(5.0, detector), "5.000 mm at the detector");
        assert_eq!(area(500.0, detector), "5.000 cm\u{b2} at the detector");
    }

    #[test]
    fn every_kind_with_an_area_has_statistics() {
        let p = Point::new(0.0, 0.0);
        assert!(has_pixels(&Shape::Point(p)));
        assert!(!has_pixels(&Shape::Length { a: p, b: p }));
        assert_eq!(number(-3.0), "-3");
        assert_eq!(number(0.12345), "0.1235");
        assert_eq!(number(-123.456), "-123.5");
    }
}
