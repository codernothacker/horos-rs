//! ROIs as XML, as "Export to XML" of Horos writes them: a property list with the points of one
//! ROI, or with an array of ROIs that have the number of their image. Kind, colour and line are
//! not in it, so Horos makes a point, a length or a closed polygon of what it reads, by the
//! number of points. The files are not trusted.

use crate::plist::{self, Value};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::fmt;
use viewer_roi::horos::{ArchivedRoi, Kind, Place};
use viewer_roi::{Point, Roi, Shape, outlines};

/// Larger files are not read.
pub const LARGEST_ROI_XML: u64 = 64 << 20;
/// ROIs of one file.
const MOST: usize = 50_000;
/// Points of all ROIs of a file together.
const MOST_POINTS: usize = 1_000_000;
/// No image is this large.
const FAR: f64 = 1e6;
/// Letters of a name or a comment.
const LONGEST: usize = 64 << 10;
/// Horos has this many points on an oval.
const ON_AN_OVAL: u32 = 200;

/// An ROI of such a file. Points are as in Horos, where 0, 0 is the corner of the first pixel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XmlRoi {
    /// The number of its image in the series, from 1. `None`: the one that is shown.
    pub slice: Option<u32>,
    pub name: String,
    pub comments: String,
    pub points: Vec<[f64; 2]>,
    /// What is measured, by the names of Horos. Only written.
    pub summary: Vec<(&'static str, f64)>,
    /// The values of the pixels. Only written.
    pub values: Vec<f32>,
}

/// What was found in a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoiXml {
    pub rois: Vec<XmlRoi>,
    /// Entries that cannot be used.
    pub refused: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoiXmlError {
    TooLarge,
    /// Damaged, or with declarations of its own.
    NoPropertyList,
    NoRois,
}

impl fmt::Display for RoiXmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "it is too large",
            Self::NoPropertyList => "it is no property list",
            Self::NoRois => "it has no ROIs",
        })
    }
}

impl std::error::Error for RoiXmlError {}

/// Of the XML form and the binary one.
pub fn read_roi_xml(bytes: &[u8]) -> Result<RoiXml, RoiXmlError> {
    if bytes.len() as u64 > LARGEST_ROI_XML {
        return Err(RoiXmlError::TooLarge);
    }
    let file = plist::read(bytes).ok_or(RoiXmlError::NoPropertyList)?;
    let entries = match file.get("ROI array") {
        Some(Value::List(all)) if all.len() > MOST => return Err(RoiXmlError::TooLarge),
        Some(Value::List(all)) => all.as_slice(),
        Some(_) => return Err(RoiXmlError::NoRois),
        None if file.get("ROIPoints").is_some() => std::slice::from_ref(&file),
        None => return Err(RoiXmlError::NoRois),
    };
    let rois: Vec<XmlRoi> = entries.iter().filter_map(entry).collect();
    let refused = entries.len() - rois.len();
    if rois.iter().map(|r| r.points.len()).sum::<usize>() > MOST_POINTS {
        return Err(RoiXmlError::TooLarge);
    }
    if entries.is_empty() {
        return Err(RoiXmlError::NoRois);
    }
    Ok(RoiXml { rois, refused })
}

fn entry(entry: &Value) -> Option<XmlRoi> {
    let text = |key| {
        let text = entry.get(key).and_then(Value::text).unwrap_or_default();
        text.chars().take(LONGEST).collect()
    };
    let slice = match entry.get("Slice") {
        None => None,
        Some(Value::Number(n)) if (1.0..=1e9).contains(n) => Some(*n as u32),
        Some(Value::Text(text)) => Some(text.trim().parse().ok().filter(|n| *n > 0)?),
        Some(_) => return None,
    };
    let Value::List(points) = entry.get("ROIPoints")? else {
        return None;
    };
    let points: Vec<_> = points
        .iter()
        .map(|p| point(p.text()?))
        .collect::<Option<_>>()?;
    (!points.is_empty()).then(|| XmlRoi {
        slice,
        name: text("Name"),
        comments: text("Comments"),
        points,
        ..XmlRoi::default()
    })
}

/// Of `{12.5, 30}`.
fn point(text: &str) -> Option<[f64; 2]> {
    let (x, y) = text
        .trim()
        .strip_prefix('{')?
        .strip_suffix('}')?
        .split_once(',')?;
    let number = |text: &str| {
        let n: f64 = text.trim().parse().ok()?;
        (n.abs() <= FAR).then_some(n)
    };
    Some([number(x)?, number(y)?])
}

/// `array` is for several ROIs, or for those with the number of their image. Otherwise only the
/// first is written.
pub fn write_roi_xml(rois: &[XmlRoi], array: bool) -> String {
    let file = match (array, rois) {
        (false, [one, ..]) => dict(one),
        _ => {
            let all = rois.iter().map(dict).collect();
            Value::Dict(BTreeMap::from([("ROI array".into(), Value::List(all))]))
        }
    };
    plist::write(&file)
}

fn dict(roi: &XmlRoi) -> Value {
    let mut all = BTreeMap::new();
    for (key, text) in [("Name", &roi.name), ("Comments", &roi.comments)] {
        if !text.is_empty() {
            all.insert(key.to_owned(), Value::Text(text.clone()));
        }
    }
    if let Some(slice) = roi.slice {
        all.insert("Slice".into(), Value::Number(slice.into()));
    }
    let points = roi.points.iter();
    let points = points.map(|[x, y]| Value::Text(format!("{{{x}, {y}}}")));
    all.insert("ROIPoints".into(), Value::List(points.collect()));
    let summary = roi.summary.iter().filter(|s| s.1.is_finite());
    let summary = summary.map(|(key, n)| ((*key).to_owned(), Value::Number(*n)));
    all.insert("DataSummary".into(), Value::Dict(summary.collect()));
    // With the digits that a value of this size has.
    let short = |v: &f32| Value::Number(v.to_string().parse().unwrap_or_default());
    let values = roi.values.iter().filter(|v| v.is_finite());
    all.insert(
        "DataValues".into(),
        Value::List(values.map(short).collect()),
    );
    Value::Dict(all)
}

impl XmlRoi {
    /// The kind that Horos makes of it, in the coordinates of this program.
    pub fn shape(&self) -> Option<Shape> {
        let at = |p: &[f64; 2]| Point::new(p[0] - 0.5, p[1] - 0.5);
        Some(match self.points.as_slice() {
            [] => return None,
            [one] => Shape::Point(at(one)),
            [a, b] => Shape::Length { a: at(a), b: at(b) },
            all => Shape::ClosedPolygon(all.iter().map(at).collect()),
        })
    }

    /// The points that Horos would write for it. `None` for what it has no points of: layers,
    /// and what is empty. Of a brush that is the longest outline.
    pub fn of(roi: &Roi) -> Option<Self> {
        if matches!(roi.shape, Shape::Layer(_)) {
            return None;
        }
        let place = Place::new(None, None);
        let archived = ArchivedRoi::from_roi(roi, place).ok()?;
        let [x, y, w, h] = archived.rect;
        let points = match &roi.shape {
            Shape::Brush(mask) => {
                let rings = outlines(mask);
                let longest = rings.into_iter().max_by_key(Vec::len)?;
                longest.iter().map(|p| [p.x + 0.5, p.y + 0.5]).collect()
            }
            _ => match archived.kind {
                Kind::Rect => vec![[x, y], [x, y + h], [x + w, y + h], [x + w, y]],
                Kind::Oval => (0..ON_AN_OVAL)
                    .map(|i| TAU * f64::from(i) / f64::from(ON_AN_OVAL))
                    .map(|angle| [x + w * angle.cos(), y + h * angle.sin()])
                    .collect(),
                Kind::Point2D | Kind::Text => vec![[x, y]],
                _ => archived.points.iter().map(|p| [p.x, p.y]).collect(),
            },
        };
        let is_near = |p: &[f64; 2]| p.iter().all(|n| n.abs() <= FAR);
        (!points.is_empty() && points.iter().all(is_near)).then(|| Self {
            name: archived.name.unwrap_or_default(),
            comments: archived.comments.unwrap_or_default(),
            points,
            ..Self::default()
        })
    }
}

/// For the fuzz tests: what is read can be written, and is the same when it is read again.
#[cfg(feature = "fuzzing")]
pub fn fuzz_roi_xml(data: &[u8]) {
    let Ok(found) = read_roi_xml(data) else {
        return;
    };
    // A small file in the binary form can name a long text many times.
    let long: usize = found
        .rois
        .iter()
        .map(|r| r.name.len() + r.comments.len())
        .sum();
    // A list of none is refused.
    if long > 1 << 20 || found.rois.is_empty() {
        return;
    }
    let again = |rois: &[XmlRoi], array| {
        let text = write_roi_xml(rois, array);
        read_roi_xml(text.as_bytes()).expect("written here").rois
    };
    let clean = again(&found.rois, true);
    assert_eq!(clean.len(), found.rois.len());
    assert_eq!(again(&clean, true), clean);
    for roi in clean.iter().take(20) {
        assert_eq!(again(std::slice::from_ref(roi), false), [roi.clone()]);
        let roi = Roi::new(roi.shape().expect("it has points"));
        let _ = XmlRoi::of(&roi);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_roi::Mask;

    /// As `plutil -convert xml1` writes what Horos has in memory: `NSStringFromPoint` for the
    /// points, and the keys in order.
    const OF_A_SERIES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
        \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\
        \t<key>ROI array</key>\n\t<array>\n\t\t<dict>\n\
        \t\t\t<key>Comments</key>\n\t\t\t<string>a &lt; b</string>\n\
        \t\t\t<key>DataSummary</key>\n\t\t\t<dict>\n\
        \t\t\t\t<key>Length</key>\n\t\t\t\t<real>1.5</real>\n\t\t\t</dict>\n\
        \t\t\t<key>DataValues</key>\n\t\t\t<array>\n\t\t\t\t<integer>-3</integer>\n\
        \t\t\t\t<real>0.1</real>\n\t\t\t</array>\n\
        \t\t\t<key>Name</key>\n\t\t\t<string>Line &amp; more</string>\n\
        \t\t\t<key>ROIPoints</key>\n\t\t\t<array>\n\
        \t\t\t\t<string>{10.5, 20}</string>\n\t\t\t\t<string>{30.25, 20}</string>\n\
        \t\t\t</array>\n\t\t\t<key>Slice</key>\n\t\t\t<integer>3</integer>\n\
        \t\t</dict>\n\t</array>\n</dict>\n</plist>\n";

    fn line() -> XmlRoi {
        XmlRoi {
            slice: Some(3),
            name: "Line & more".into(),
            comments: "a < b".into(),
            points: vec![[10.5, 20.0], [30.25, 20.0]],
            summary: vec![("Length", 1.5)],
            values: vec![-3.0, 0.1],
        }
    }

    #[test]
    fn a_series_is_read_and_written() {
        assert_eq!(write_roi_xml(&[line()], true), OF_A_SERIES);
        let found = read_roi_xml(OF_A_SERIES.as_bytes()).unwrap();
        // The numbers are not taken over: they are measured here.
        let read = XmlRoi {
            summary: Vec::new(),
            values: Vec::new(),
            ..line()
        };
        assert_eq!((found.rois, found.refused), (vec![read.clone()], 0));
        // One ROI is the file itself.
        let one = read_roi_xml(write_roi_xml(&[line()], false).as_bytes()).unwrap();
        assert_eq!(one.rois, [read]);
    }

    #[test]
    fn the_kind_is_by_the_number_of_points() {
        let shape = |n: usize| {
            let all = [[0.5, 0.5], [4.5, 0.5], [4.5, 2.5], [0.5, 2.5]];
            let points = all[..n].to_vec();
            let roi = XmlRoi {
                points,
                ..XmlRoi::default()
            };
            roi.shape()
        };
        let p = Point::new;
        assert_eq!(shape(0), None);
        assert_eq!(shape(1), Some(Shape::Point(p(0.0, 0.0))));
        let (a, b) = (p(0.0, 0.0), p(4.0, 0.0));
        assert_eq!(shape(2), Some(Shape::Length { a, b }));
        let all = vec![a, b, p(4.0, 2.0), p(0.0, 2.0)];
        assert_eq!(shape(4), Some(Shape::ClosedPolygon(all)));
    }

    #[test]
    fn points_are_those_of_horos() {
        let of = |shape| XmlRoi::of(&Roi::new(shape)).map(|r| r.points);
        let (a, b) = (Point::new(9.5, 4.5), Point::new(1.5, 2.5));
        // By `points` of ROI.m, from the corner with the smallest coordinates.
        let corners = [[2.0, 3.0], [2.0, 5.0], [10.0, 5.0], [10.0, 3.0]];
        assert_eq!(of(Shape::Rect { a, b }).unwrap(), corners);
        let (rx, ry) = (4.0, 2.0);
        let center = b;
        let oval = of(Shape::Oval { center, rx, ry }).unwrap();
        assert_eq!((oval.len(), oval[0]), (200, [6.0, 3.0]));
        assert!((oval[50][0] - 2.0).abs() < 1e-9 && (oval[50][1] - 5.0).abs() < 1e-9);
        // A pixel, and a bar of three by one pixels.
        let mask = Mask::new(0, 0, 5, 1, vec![1, 0, 1, 1, 1]).unwrap();
        let longest = of(Shape::Brush(mask)).unwrap();
        assert!(longest.iter().all(|p| p[0] >= 2.0), "{longest:?}");
        assert_eq!(of(Shape::Brush(Mask::empty())), None);
        assert_eq!(of(Shape::ClosedPolygon(Vec::new())), None);
        // Horos has only the text of a text.
        let text = XmlRoi::of(&Roi::new(Shape::Text {
            at: a,
            text: "Here".into(),
        }));
        let text = text.unwrap();
        assert_eq!(
            (&*text.name, &text.points[..]),
            ("Here", &[[10.0, 5.0]][..])
        );
    }

    #[test]
    fn what_is_wrong_is_left_out() {
        let file = |inner: &str| format!("<plist version=\"1.0\"><dict>{inner}</dict></plist>");
        let entry = |points: &str, more: &str| {
            format!("<dict><key>ROIPoints</key><array>{points}</array>{more}</dict>")
        };
        let good = "<string>{1, 2}</string>";
        let slice = |what: &str| format!("<key>Slice</key>{what}");
        let all = [
            entry(good, ""),
            entry(good, &slice("<string>7</string>")),
            entry("", ""),
            entry("<string>{1, nan}</string>", ""),
            entry("<string>{1e300, 2}</string>", ""),
            entry("<string>{1 2}</string>", ""),
            entry("<string>1, 2</string>", ""),
            entry("<integer>1</integer>", ""),
            entry(good, &slice("<integer>0</integer>")),
            entry(good, &slice("<integer>-4</integer>")),
            entry(good, &slice("<true/>")),
            "<string>x</string>".into(),
        ];
        let array = |all: &str| file(&format!("<key>ROI array</key><array>{all}</array>"));
        let found = read_roi_xml(array(&all.concat()).as_bytes()).unwrap();
        let slices: Vec<_> = found.rois.iter().map(|r| r.slice).collect();
        assert_eq!((slices, found.refused), (vec![None, Some(7)], 10));

        let refused = |text: &str| read_roi_xml(text.as_bytes()).unwrap_err();
        for text in [array(""), file(""), file("<key>ROI array</key><true/>")] {
            assert_eq!(refused(&text), RoiXmlError::NoRois, "{text}");
        }
        let entity = "<!DOCTYPE plist [<!ENTITY a \"{1, 2}\">]><plist><dict>\
             <key>ROIPoints</key><array><string>&a;</string></array></dict></plist>";
        let outside = "<!DOCTYPE plist [<!ENTITY a SYSTEM \"file:///x\">]><plist><dict>\
             <key>ROIPoints</key><array><string>&a;</string></array></dict></plist>";
        for text in [entity, outside, "", "x", "<html></html>", &file("<key>")] {
            assert_eq!(refused(text), RoiXmlError::NoPropertyList, "{text}");
        }
        for n in 0..OF_A_SERIES.len() {
            let _ = read_roi_xml(&OF_A_SERIES.as_bytes()[..n]);
        }
        let many = array(&"<true/>".repeat(MOST + 1));
        assert_eq!(refused(&many), RoiXmlError::TooLarge);
        let half = entry(&"<string>{1, 2}</string>".repeat(MOST_POINTS / 2 + 1), "");
        assert!(read_roi_xml(array(&half).as_bytes()).is_ok());
        assert_eq!(refused(&array(&half.repeat(2))), RoiXmlError::TooLarge);
        let deep = array(&"<array>".repeat(100_000));
        assert_eq!(refused(&deep), RoiXmlError::NoPropertyList);
        let large = vec![b' '; LARGEST_ROI_XML as usize + 1];
        assert_eq!(read_roi_xml(&large), Err(RoiXmlError::TooLarge));
    }
}
