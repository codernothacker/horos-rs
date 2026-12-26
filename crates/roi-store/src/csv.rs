use dicom_dictionary_std::tags;
use viewer_roi::{LengthUnit, Shape};

use crate::codes::{self, Code};
use crate::{ImageRois, Measurement, RoiSet, measurements};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CsvOptions {
    /// Adds the name and ID of the patient. Only when the user asked for it.
    pub patient: bool,
}

/// A table with one line for each ROI: UTF-8 with a byte order mark, commas, decimal
/// points and Windows line ends. Units are in the header; the unit of the pixel values,
/// which can differ from image to image, has its own column.
///
/// Text that a spreadsheet would take for a formula starts with an apostrophe.
pub fn csv(set: &RoiSet, options: CsvOptions) -> Vec<u8> {
    let columns: [(&str, Column); 19] = [
        ("Length (mm)", Column::Length(LengthUnit::Millimetre)),
        ("Length (pixels)", Column::Length(LengthUnit::Pixel)),
        ("Angle (degrees)", Column::Angle),
        ("Area (mm\u{b2})", Column::Area(LengthUnit::Millimetre)),
        ("Area (pixels)", Column::Area(LengthUnit::Pixel)),
        ("Perimeter (mm)", Column::Perimeter(LengthUnit::Millimetre)),
        ("Perimeter (pixels)", Column::Perimeter(LengthUnit::Pixel)),
        ("Corrected for magnification", Column::Corrected),
        ("Calibrated by hand", Column::ByHand),
        ("Pixel count", Column::Count),
        ("Mean", Column::Statistic(codes::MEAN)),
        ("Standard deviation", Column::Statistic(codes::SD)),
        ("Minimum", Column::Statistic(codes::MINIMUM)),
        ("Maximum", Column::Statistic(codes::MAXIMUM)),
        ("Median", Column::Statistic(codes::MEDIAN)),
        ("Sum", Column::Statistic(codes::TOTAL)),
        ("Unit of pixel values", Column::ValueUnit),
        ("Pixel values changed by hand", Column::Changed),
        ("Comment", Column::Comment),
    ];
    let mut out = String::from("\u{feff}");
    let mut header = Vec::new();
    if options.patient {
        header.extend(["Patient name", "Patient ID"]);
    }
    header.extend(["Series UID", "Image UID", "Frame", "Number", "Name", "Type"]);
    header.extend(columns.iter().map(|(title, _)| *title));
    line(&mut out, header.into_iter().map(quoted));

    for image in &set.images {
        for (i, entry) in image.rois.iter().enumerate() {
            let mut fields = Vec::new();
            if options.patient {
                fields.push(safe(set.header.get(tags::PATIENT_NAME)));
                fields.push(safe(set.header.get(tags::PATIENT_ID)));
            }
            let source = &image.image;
            fields.push(safe(&source.series_instance_uid));
            fields.push(safe(&source.image.sop_instance_uid));
            fields.push((u64::from(source.image.frame) + 1).to_string());
            fields.push((i + 1).to_string());
            fields.push(safe(&entry.roi.name));
            fields.push(quoted(kind(&entry.roi.shape)));
            let values = measurements(source, entry);
            fields.extend(columns.iter().map(|(_, c)| c.field(image, i, &values)));
            line(&mut out, fields.into_iter());
        }
    }
    out.into_bytes()
}

enum Column {
    Length(LengthUnit),
    Angle,
    Area(LengthUnit),
    Perimeter(LengthUnit),
    Corrected,
    ByHand,
    Count,
    Statistic(Code),
    ValueUnit,
    Changed,
    Comment,
}

impl Column {
    fn field(&self, image: &ImageRois, i: usize, values: &[Measurement]) -> String {
        let entry = &image.rois[i];
        let find = |test: &dyn Fn(&Measurement) -> bool| {
            let found = values.iter().find(|m| test(m)).and_then(|m| m.value);
            found.map_or(String::new(), |v| v.to_string())
        };
        let sized = |unit: LengthUnit, quantities: &[Code]| {
            let pixel = unit == LengthUnit::Pixel;
            find(&|m| {
                m.unit.is(&codes::PIXELS) == pixel && quantities.iter().any(|q| m.quantity.is(q))
            })
        };
        let made_by = |codes: &[Code]| {
            let method = |m: &Measurement| m.method.as_ref().is_some_and(|c| codes.contains(c));
            values.iter().any(method)
        };
        match self {
            Column::Length(unit) => {
                // Of several lengths the first, or the one that the others are for.
                let one = [
                    codes::LENGTH,
                    codes::PATH_LENGTH,
                    codes::AXIS_1,
                    codes::DISTANCE,
                ];
                sized(*unit, &one)
            }
            Column::Area(unit) => sized(*unit, &[codes::AREA]),
            Column::Perimeter(unit) => sized(*unit, &[codes::PERIMETER]),
            Column::Angle => find(&|m| m.unit.is(&codes::DEGREE)),
            Column::Count => find(&|m| m.quantity.is(&codes::PIXEL_COUNT)),
            Column::Statistic(code) => find(&|m| {
                let by_pixel = [codes::PIXEL_CENTRES, codes::CHANGED_PIXELS];
                m.method.as_ref().is_some_and(|c| by_pixel.contains(c))
                    && m.derivation.as_ref().unwrap_or(&m.quantity).is(code)
            }),
            Column::Corrected => {
                let sized = values
                    .iter()
                    .any(|m| m.unit.is(&codes::MM) || m.unit.is(&codes::MM2));
                let at_detector = made_by(&[codes::AT_DETECTOR, codes::BY_HAND_AT_DETECTOR]);
                match (sized, at_detector) {
                    (false, _) => "",
                    // Or not known to be.
                    (true, true) => "no",
                    (true, false) => "yes",
                }
                .to_owned()
            }
            Column::ByHand if made_by(&[codes::BY_HAND, codes::BY_HAND_AT_DETECTOR]) => {
                "yes".to_owned()
            }
            Column::Changed if made_by(&[codes::CHANGED_PIXELS]) => "yes".to_owned(),
            Column::ByHand | Column::Changed => String::new(),
            Column::ValueUnit if entry.stats.is_some() => {
                safe(&image.image.value_unit.unit().value)
            }
            Column::ValueUnit => String::new(),
            Column::Comment => match &entry.roi.shape {
                Shape::Text { text, .. } if entry.roi.comments.is_empty() => safe(text),
                Shape::Text { text, .. } => safe(&format!("{text}\n{}", entry.roi.comments)),
                _ => safe(&entry.roi.comments),
            },
        }
    }
}

fn kind(shape: &Shape) -> &'static str {
    match shape {
        Shape::Length { .. } => "Length",
        Shape::Angle { .. } => "Angle",
        Shape::Cobb { .. } => "Cobb angle",
        Shape::Axis(_) => "Bone axis",
        Shape::Perpendicular { .. } => "Perpendicular distance",
        Shape::Rect { .. } => "Rectangle",
        Shape::Oval { .. } => "Oval",
        Shape::ClosedPolygon(_) => "Closed polygon",
        Shape::OpenPolygon(_) => "Open polygon",
        Shape::Pencil(_) => "Pencil",
        Shape::Point(_) => "Point",
        Shape::Text { .. } => "Text",
        Shape::Arrow { .. } => "Arrow",
        Shape::Brush(_) => "Brush",
        Shape::Layer(_) => "Layer",
    }
}

fn line(out: &mut String, fields: impl Iterator<Item = String>) {
    for (i, field) in fields.enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&field);
    }
    out.push_str("\r\n");
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// Text from outside. Spreadsheets skip white space before a formula, and some take the
/// wide forms of the signs as well.
fn safe(text: &str) -> String {
    let text = text.replace('\0', "");
    let first = text.trim_start().chars().next();
    let formula = matches!(
        first,
        Some('=' | '+' | '-' | '@' | '＝' | '＋' | '－' | '＠')
    ) || text.starts_with(['\t', '\r', '\n']);
    if formula {
        return quoted(&format!("'{text}"));
    }
    quoted(&text)
}
