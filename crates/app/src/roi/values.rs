//! The measured values of an ROI as text. Each has its unit, and says when it holds at the
//! detector or in pixels only.

use super::images::Facts;
use std::sync::Arc;
use viewer_engine::{FrameHeader, PixelUnit};
use viewer_roi::{
    Histogram, LengthUnit, Roi, Shape, Spacing, Stats, StatsError, angle_degrees, format_length_mm,
    parts,
};
use viewer_roi_store::Measurement;

/// Beside a length that is larger than it was in the patient.
pub const AT_DETECTOR: &str = "at the detector";
/// Beside each size that depends on a pixel size which somebody has typed.
pub const BY_HAND: &str = "calibrated by hand";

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
        LengthUnit::Millimetre => note(length_mm(value), of_spacing(spacing)),
        LengthUnit::Pixel => in_pixels(value),
    }
}

/// 9.99999 mm is 1 cm, as the digits say.
fn length_mm(value: f64) -> String {
    format_length_mm(if (9.9995..10.0).contains(&value) {
        10.0
    } else {
        value
    })
}

pub fn area(value: f64, spacing: Spacing) -> String {
    match spacing.unit() {
        LengthUnit::Millimetre => note(area_mm2(value), of_spacing(spacing)),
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
    let method = m.method.as_ref().map_or("", |c| &*c.value);
    let how = [
        matches!(method, "AT_DETECTOR" | "BY_HAND_DETECTOR"),
        matches!(method, "BY_HAND" | "BY_HAND_DETECTOR"),
    ];
    let text = match &*m.unit.value {
        "mm" => note(length_mm(value), how),
        "mm2" => note(area_mm2(value), how),
        "{pixels}" => in_pixels(value),
        "deg" => format!("{value:.1}\u{b0}"),
        "1" => number(value),
        "[hnsf'U]" => format!("{} HU", number(value)),
        "g/ml{SUVbw}" => format!("{} SUV", number(value)),
        unit => format!("{} {unit}", number(value)),
    };
    match method {
        "CHANGED_PIXELS" => format!("{text}, of pixel values changed by hand"),
        "BY_HAND" | "BY_HAND_DETECTOR" if m.unit.value == "deg" => format!("{text} {BY_HAND}"),
        _ => text,
    }
}

pub fn volume(mm3: f64) -> String {
    if mm3 < 1000.0 {
        format!("{mm3:.2} mm\u{b3}")
    } else {
        format!("{:.3} cm\u{b3}", mm3 / 1000.0)
    }
}

/// Whether the size is that at the detector, and whether it was calibrated by hand.
fn of_spacing(spacing: Spacing) -> [bool; 2] {
    [spacing.may_be_magnified(), spacing.is_by_hand()]
}

fn note(text: String, how: [bool; 2]) -> String {
    match how {
        [false, false] => text,
        [true, false] => format!("{text} {AT_DETECTOR}"),
        [false, true] => format!("{text} {BY_HAND}"),
        [true, true] => format!("{text} {AT_DETECTOR}, {BY_HAND}"),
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

/// Width and height of what is as wide as its box, along the rows and columns of the image.
fn sides(shape: &Shape, spacing: Spacing) -> Option<[f64; 2]> {
    let [x, y] = match *shape {
        Shape::Rect { a, b } => [a.x - b.x, a.y - b.y],
        Shape::Oval { rx, ry, .. } => [2.0 * rx, 2.0 * ry],
        _ => return None,
    };
    let [column, row] = spacing.pixel();
    Some([(x * column).abs(), (y * row).abs()])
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
                Some(v) => {
                    // Pixels that are as wide as high give the angle whatever their size is.
                    let [col, row] = spacing.pixel();
                    let by_hand = spacing.is_by_hand() && (col / row - 1.0).abs() > 1e-6;
                    let how = [false, by_hand];
                    out.push(note(format!("{what} {v:.1}\u{b0}"), how));
                }
                None => out.push(format!("{what}: a side has no length")),
            }
        }
        Shape::Axis(_) | Shape::Perpendicular { .. } => {
            let mut found = parts(&roi.shape, spacing);
            if matches!(roi.shape, Shape::Perpendicular { .. }) {
                // What it is drawn for comes first.
                found.rotate_right(1);
            }
            let lines = found.into_iter();
            out.extend(lines.map(|(name, v)| format!("{name} {}", length(v, spacing))));
            if let Some(v) = angle_degrees(&roi.shape, spacing) {
                out.push(format!("Angle {v:.1}\u{b0}"));
            }
        }
        Shape::Point(p) => {
            let at = [p.x, p.y].map(|v| (v + 0.5).floor());
            out.push(format!("X {} Y {}", at[0], at[1]));
            // Its place and a size by hand would contradict each other.
            let plane = facts.source.geometry.filter(|_| !spacing.is_by_hand());
            if let Some(plane) = plane {
                let [x, y, z] = plane.pixel_to_patient(p.x, p.y);
                out.push(format!("{x:.1}, {y:.1}, {z:.1} mm in the patient"));
            }
        }
        Shape::Layer(_) => out.push(super::layer::WHAT.into()),
        Shape::Text { .. } | Shape::Arrow { .. } => {}
        _ => {
            if let Some(v) = roi.length(spacing) {
                out.push(format!("Length {}", length(v, spacing)));
            }
            let closed = !matches!(roi.shape, Shape::OpenPolygon(_));
            if let Some(v) = roi.area(spacing).filter(|_| closed) {
                out.push(format!("Area {}", area(v, spacing)));
            }
            if let Some([width, height]) = sides(&roi.shape, spacing) {
                let [width, height] = [width, height].map(|v| length(v, spacing));
                out.push(format!("Width {width}"));
                out.push(format!("Height {height}"));
            }
            if let Some(v) = roi.perimeter(spacing) {
                out.push(format!("Perimeter {}", length(v, spacing)));
            }
        }
    }
    if !out.is_empty() && !matches!(roi.shape, Shape::Layer(_)) {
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
    let changed = header.changed.then(|| viewer_engine::CHANGED.to_owned());
    if matches!(roi.shape, Shape::Point(_)) {
        let mut out = vec![format!("Value {} {unit}", number(stats.mean))];
        out.extend(suv.map(|f| format!("SUV {:.2}", stats.mean * f)));
        out.extend(changed);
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
    out.extend(changed);
    out
}

/// Everything beside the ROI.
pub fn lines(roi: &Roi, facts: &Facts, pixels: Pixels) -> Vec<String> {
    let mut out = geometry(roi, facts);
    if roi.is_generated() {
        out.push("Generated between drawn ROIs".into());
    }
    out.extend(statistics(roi, facts, pixels));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_roi::Point;

    /// Pixels that are three times as high as wide, and corners in any order.
    #[test]
    fn rectangles_and_ovals_have_a_width_and_a_height() {
        let spacing = Spacing::millimetres(0.5, 1.5).unwrap();
        let rect = Shape::Rect {
            a: Point::new(30.0, 4.0),
            b: Point::new(10.0, 8.0),
        };
        assert_eq!(sides(&rect, spacing), Some([10.0, 6.0]));
        let oval = Shape::Oval {
            center: Point::new(5.0, 5.0),
            rx: 4.0,
            ry: 2.0,
        };
        assert_eq!(sides(&oval, spacing), Some([4.0, 6.0]));
        assert_eq!(sides(&Shape::Pencil(Vec::new()), spacing), None);
    }

    #[test]
    fn units_and_doubts_are_always_written() {
        let mm = Spacing::millimetres(0.5, 0.5).unwrap();
        assert_eq!(length(5.0, mm), "5.000 mm");
        assert_eq!(length(25.0, mm), "2.500 cm");
        assert_eq!(length(5.514_526, mm), "5.515 mm");
        assert_eq!(length(9.999_99, mm), "1.000 cm");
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
        let by_hand = |detector| Spacing::by_hand(0.2, 0.2, detector).unwrap();
        assert_eq!(length(5.0, by_hand(false)), "5.000 mm calibrated by hand");
        assert_eq!(
            area(500.0, by_hand(true)),
            "5.000 cm\u{b2} at the detector, calibrated by hand"
        );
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
