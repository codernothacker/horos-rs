//! What a plug-in gives back, apart from the values of images. All of it is checked before the
//! program uses it.

use crate::check::{clean, clean_lines};
use crate::input::ImageInfo;
use crate::{Gives, Manifest};
use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;
use std::marker::PhantomData;
use viewer_roi::{Mask, Point, Roi, Shape};

/// Of the JSON text.
pub const LONGEST: usize = 8 << 20;
const ROIS: usize = 5000;
/// Together with those that are there. More cannot be read by anybody, and slow the window down.
pub const ROIS_OF_AN_IMAGE: usize = 200;
const POINTS: usize = 20_000;
/// All ROIs together.
const ALL_POINTS: usize = 500_000;
/// Pixels of all masks together, a byte for each.
const ALL_MASKS: usize = 128 << 20;
const COLUMNS: usize = 40;
const CELLS: usize = 200_000;
const LONGEST_NAME: usize = 64;
const LONGEST_CELL: usize = 200;
const LONGEST_MESSAGE: usize = 4000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub rois: Vec<NewRoi>,
    pub table: Option<Table>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewRoi {
    /// A place in the images of the input.
    pub image: usize,
    pub roi: Roi,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub title: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub unit: String,
    /// Places after the point.
    pub decimals: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Empty,
    Number(f64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct OutputError(pub String);

fn wrong<T>(what: impl Into<String>) -> Result<T, OutputError> {
    Err(OutputError(what.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    rois: Few<RawRoi, ROIS>,
    table: Option<RawTable>,
    message: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoi {
    image: usize,
    #[serde(default)]
    name: String,
    #[serde(default)]
    comment: String,
    /// Red, green and blue from 0 to 1.
    color: Option<[f32; 3]>,
    shape: RawShape,
}

type Points = Few<[f64; 2], POINTS>;

/// A list that is refused as soon as it is too long, before it takes much memory.
struct Few<T, const MOST: usize>(Vec<T>);

impl<T, const MOST: usize> Default for Few<T, MOST> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<'de, T: Deserialize<'de>, const MOST: usize> Deserialize<'de> for Few<T, MOST> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Reader<T, const MOST: usize>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const MOST: usize> Visitor<'de> for Reader<T, MOST> {
            type Value = Vec<T>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a list of at most {MOST}")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Vec<T>, A::Error> {
                let mut out = Vec::new();
                while let Some(one) = list.next_element()? {
                    if out.len() == MOST {
                        return Err(A::Error::custom(format!("a list has more than {MOST}")));
                    }
                    out.push(one);
                }
                Ok(out)
            }
        }
        from.deserialize_seq(Reader::<T, MOST>(PhantomData))
            .map(Self)
    }
}

/// The same for the cells of all rows together.
struct Rows(Vec<Vec<RawCell>>);

impl<'de> Deserialize<'de> for Rows {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Rows;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("rows with cells")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Rows, A::Error> {
                let (mut out, mut cells) = (Vec::new(), 0);
                while let Some(row) = list.next_element::<Few<RawCell, COLUMNS>>()? {
                    // An empty row takes memory, too.
                    cells += row.0.len().max(1);
                    if cells > CELLS {
                        let why = format!("its table has more than {CELLS} cells");
                        return Err(A::Error::custom(why));
                    }
                    out.push(row.0);
                }
                Ok(Rows(out))
            }
        }
        from.deserialize_seq(Reader)
    }
}

/// Points are column and row. Whole numbers are the centres of pixels.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum RawShape {
    Point([f64; 2]),
    Line([[f64; 2]; 2]),
    Rectangle([[f64; 2]; 2]),
    Oval {
        center: [f64; 2],
        radii: [f64; 2],
    },
    /// Closed, with straight sides.
    Polygon(Points),
    /// Closed, with a smooth curve through the points.
    Curve(Points),
    OpenPolygon(Points),
    /// Pixels row by row: so many outside, so many inside, and so on.
    Mask {
        column: u32,
        row: u32,
        width: u32,
        height: u32,
        runs: Vec<u32>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    #[serde(default)]
    title: String,
    columns: Few<RawColumn, COLUMNS>,
    rows: Rows,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawColumn {
    name: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    decimals: u8,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawCell {
    Number(f64),
    Text(String),
    Empty(()),
}

impl Output {
    pub fn read(
        json: &[u8],
        manifest: &Manifest,
        images: &[ImageInfo],
    ) -> Result<Self, OutputError> {
        let raw: Raw = serde_json::from_slice(json)
            .map_err(|e| OutputError(clean(&format!("its result cannot be read: {e}"), 300)))?;
        let given = [
            (!raw.rois.0.is_empty(), Gives::Rois, "ROIs"),
            (raw.table.is_some(), Gives::Table, "a table"),
            (raw.message.is_some(), Gives::Message, "a message"),
        ];
        for (is_there, what, name) in given {
            if is_there && !manifest.gives(what) {
                return wrong(format!("it gave {name}, which its manifest does not say"));
            }
        }
        Ok(Self {
            rois: rois(raw.rois.0, images)?,
            table: raw.table.map(table).transpose()?,
            message: raw.message.map(|m| clean_lines(&m, LONGEST_MESSAGE)),
        })
    }
}

/// Why the ROIs of an image are refused.
pub fn too_many(image: usize) -> String {
    format!(
        "image {} would have more than {ROIS_OF_AN_IMAGE} ROIs",
        image + 1
    )
}

fn rois(raw: Vec<RawRoi>, images: &[ImageInfo]) -> Result<Vec<NewRoi>, OutputError> {
    let mut on_image = vec![0; images.len()];
    let (mut points, mut pixels) = (0, 0);
    let mut out = Vec::with_capacity(raw.len());
    for (n, r) in raw.into_iter().enumerate() {
        let n = n + 1;
        let Some(image) = images.get(r.image) else {
            return wrong(format!("ROI {n} is on an image that does not exist"));
        };
        on_image[r.image] += 1;
        if on_image[r.image] > ROIS_OF_AN_IMAGE {
            return wrong(too_many(r.image));
        }
        let shape = shape(r.shape, image, &mut points, &mut pixels)
            .map_err(|e| OutputError(format!("ROI {n}: {}", e.0)))?;
        let (shape, smooth) = shape;
        let mut roi = Roi::new(shape);
        roi.smooth = Some(smooth);
        roi.name = clean(&r.name, LONGEST_NAME);
        roi.comments = clean(&r.comment, LONGEST_CELL);
        if let Some(color) = r.color {
            if !color.iter().all(|c| (0.0..=1.0).contains(c)) {
                return wrong(format!("ROI {n}: its colour is not from 0 to 1"));
            }
            roi.color = color;
        }
        out.push(NewRoi {
            image: r.image,
            roi,
        });
    }
    Ok(out)
}

/// And whether it is smooth.
fn shape(
    raw: RawShape,
    image: &ImageInfo,
    points: &mut usize,
    pixels: &mut usize,
) -> Result<(Shape, bool), OutputError> {
    let [columns, rows] = [image.columns, image.rows].map(f64::from);
    // A little outside is where an oval at the edge has its corner.
    let point = |[x, y]: [f64; 2]| {
        let inside = |v: f64, size: f64| v.is_finite() && v >= -size && v <= 2.0 * size;
        if inside(x, columns) && inside(y, rows) {
            Ok(Point::new(x, y))
        } else {
            wrong("a point is not near the image")
        }
    };
    let mut many = |raw: Vec<[f64; 2]>, least: usize| {
        *points += raw.len();
        if raw.len() < least || *points > ALL_POINTS {
            return wrong("it has too few or too many points");
        }
        raw.into_iter().map(point).collect::<Result<Vec<_>, _>>()
    };
    Ok(match raw {
        RawShape::Point(p) => (Shape::Point(point(p)?), false),
        RawShape::Line([a, b]) => {
            let (a, b) = (point(a)?, point(b)?);
            (Shape::Length { a, b }, false)
        }
        RawShape::Rectangle([a, b]) => {
            let (a, b) = (point(a)?, point(b)?);
            (Shape::Rect { a, b }, false)
        }
        RawShape::Oval {
            center,
            radii: [rx, ry],
        } => {
            let center = point(center)?;
            if !(rx > 0.0 && rx <= columns && ry > 0.0 && ry <= rows) {
                return wrong("its radii are not within the image");
            }
            (Shape::Oval { center, rx, ry }, false)
        }
        RawShape::Polygon(p) => (Shape::ClosedPolygon(many(p.0, 3)?), false),
        RawShape::Curve(p) => (Shape::ClosedPolygon(many(p.0, 3)?), true),
        RawShape::OpenPolygon(p) => (Shape::OpenPolygon(many(p.0, 2)?), false),
        RawShape::Mask {
            column,
            row,
            width,
            height,
            runs,
        } => {
            let ends = |at: u32, size: u32, of: u32| {
                size > 0 && at.checked_add(size).is_some_and(|end| end <= of)
            };
            if !ends(column, width, image.columns) || !ends(row, height, image.rows) {
                return wrong("its mask is not within the image");
            }
            let size = width as usize * height as usize;
            *pixels += size;
            if *pixels > ALL_MASKS {
                return wrong("the masks of all ROIs are too large");
            }
            let sum = runs
                .iter()
                .try_fold(0usize, |s, r| s.checked_add(*r as usize));
            if sum != Some(size) {
                return wrong("the runs of its mask do not fill it");
            }
            let mut data = Vec::with_capacity(size);
            for (n, run) in runs.into_iter().enumerate() {
                data.resize(data.len() + run as usize, (n % 2) as u8);
            }
            if data.iter().all(|v| *v == 0) {
                return wrong("its mask is empty");
            }
            // It fits: it is inside an image.
            let mask = Mask::new(column as i32, row as i32, width, height, data);
            let mask = mask.ok_or_else(|| OutputError("its mask is damaged".into()))?;
            (Shape::Brush(mask), false)
        }
    })
}

fn table(raw: RawTable) -> Result<Table, OutputError> {
    let (columns, rows) = (raw.columns.0, raw.rows.0);
    if columns.is_empty() {
        return wrong("its table has no column");
    }
    if rows.iter().any(|r| r.len() != columns.len()) {
        return wrong("the rows of its table are not as long as its columns");
    }
    let column = |c: RawColumn| Column {
        name: clean(&c.name, LONGEST_NAME),
        unit: clean(&c.unit, 16),
        decimals: usize::from(c.decimals.min(6)),
    };
    let cell = |c: RawCell| match c {
        // JSON has no other ones, but numbers that are too large become infinite.
        RawCell::Number(v) if !v.is_finite() => wrong("a number in its table is not finite"),
        RawCell::Number(v) => Ok(Cell::Number(v)),
        RawCell::Text(t) => Ok(Cell::Text(clean(&t, LONGEST_CELL))),
        RawCell::Empty(()) => Ok(Cell::Empty),
    };
    let row = |r: Vec<RawCell>| r.into_iter().map(cell).collect();
    Ok(Table {
        title: clean(&raw.title, LONGEST_NAME),
        columns: columns.into_iter().map(column).collect(),
        rows: rows.into_iter().map(row).collect::<Result<_, _>>()?,
    })
}

impl Table {
    pub fn text(&self, row: usize, column: usize) -> String {
        let decimals = self.columns.get(column).map_or(0, |c| c.decimals);
        match self.rows.get(row).and_then(|r| r.get(column)) {
            Some(Cell::Number(v)) => format!("{v:.decimals$}"),
            Some(Cell::Text(t)) => t.clone(),
            Some(Cell::Empty) | None => String::new(),
        }
    }

    pub fn heading(&self, column: usize) -> String {
        match self.columns.get(column) {
            Some(c) if c.unit.is_empty() => c.name.clone(),
            Some(c) => format!("{} ({})", c.name, c.unit),
            None => String::new(),
        }
    }

    /// For a spreadsheet. A text that a spreadsheet would take for a formula begins with an
    /// apostrophe. Some separate cells with a semicolon, and a text must not begin a new cell
    /// there, so it has none, and no tab.
    pub fn csv(&self) -> String {
        let quote = |text: String, is_text: bool| {
            let text = text.replace([';', '\t'], ",");
            // The wide ones are taken for the same signs.
            let signs = [
                '=', '+', '-', '@', '\u{ff1d}', '\u{ff0b}', '\u{ff0d}', '\u{ff20}',
            ];
            let formula = is_text && text.starts_with(signs);
            let text = if formula { format!("'{text}") } else { text };
            match text.contains([',', '"', '\n', '\r']) {
                true => format!("\"{}\"", text.replace('"', "\"\"")),
                false => text,
            }
        };
        let columns = 0..self.columns.len();
        let head = columns.clone().map(|c| quote(self.heading(c), true));
        let mut out = head.collect::<Vec<_>>().join(",") + "\r\n";
        for (n, row) in self.rows.iter().enumerate() {
            let cell = |c: usize| quote(self.text(n, c), matches!(row[c], Cell::Text(_)));
            out += &columns.clone().map(cell).collect::<Vec<_>>().join(",");
            out += "\r\n";
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Result<Output, String> {
        let manifest = br#"{"interface":1,"id":"t","name":"T","version":"1","author":"A",
            "kind":"other","works_on":"image","gives":["rois","table","message"]}"#;
        let manifest = Manifest::read(manifest).unwrap();
        let image = ImageInfo {
            columns: 8,
            rows: 6,
            ..Default::default()
        };
        Output::read(json.as_bytes(), &manifest, &[image]).map_err(|e| e.0)
    }

    fn roi(shape: &str) -> Result<Roi, String> {
        let json = format!(r#"{{"rois":[{{"image":0,"name":"A\u0007 b","shape":{shape}}}]}}"#);
        Ok(read(&json)?.rois.remove(0).roi)
    }

    #[test]
    fn rois_become_shapes() {
        let r = roi(r#"{"mask":{"column":2,"row":1,"width":3,"height":2,"runs":[1,2,2,1]}}"#);
        let r = r.unwrap();
        assert_eq!(r.name, "A b");
        let Shape::Brush(mask) = &r.shape else {
            panic!("{r:?}")
        };
        assert_eq!(mask.bounds(), (2, 1, 3, 2));
        assert_eq!(mask.data(), [0, 1, 1, 0, 0, 1]);
        let r = roi(r#"{"polygon":[[0,0],[4,0],[4,3]]}"#).unwrap();
        assert_eq!(r.area(viewer_roi::Spacing::PIXELS), Some(6.0));
        assert_eq!(
            roi(r#"{"line":[[1,1],[4,5]]}"#)
                .unwrap()
                .length(viewer_roi::Spacing::PIXELS),
            Some(5.0)
        );
        assert!(roi(r#"{"oval":{"center":[4,3],"radii":[2,1.5]}}"#).is_ok());
        assert!(roi(r#"{"point":[4,3]}"#).is_ok());
    }

    #[test]
    fn wrong_rois_are_refused() {
        for (shape, why) in [
            (r#"{"point":[1e300,0]}"#, "near the image"),
            (r#"{"point":[1e999,0]}"#, "cannot be read"),
            (r#"{"point":[null,0]}"#, "cannot be read"),
            (r#"{"polygon":[[0,0],[1,1]]}"#, "too few"),
            (r#"{"oval":{"center":[1,1],"radii":[0,1]}}"#, "radii"),
            (r#"{"oval":{"center":[1,1],"radii":[2,1e9]}}"#, "radii"),
            (
                r#"{"mask":{"column":6,"row":0,"width":3,"height":1,"runs":[0,3]}}"#,
                "within",
            ),
            (
                r#"{"mask":{"column":4294967295,"row":0,"width":3,"height":1,"runs":[0,3]}}"#,
                "within",
            ),
            (
                r#"{"mask":{"column":0,"row":0,"width":3,"height":1,"runs":[0,4294967295]}}"#,
                "do not fill",
            ),
            (
                r#"{"mask":{"column":0,"row":0,"width":3,"height":1,"runs":[3]}}"#,
                "empty",
            ),
            (r#"{"spiral":[1,2]}"#, "cannot be read"),
        ] {
            let e = roi(shape).unwrap_err();
            assert!(e.contains(why), "{shape}: {e}");
        }
        let e = read(r#"{"rois":[{"image":1,"shape":{"point":[0,0]}}]}"#).unwrap_err();
        assert!(e.contains("does not exist"), "{e}");
        let many = |n| {
            let all = vec![r#"{"image":0,"shape":{"point":[0,0]}}"#; n].join(",");
            read(&format!(r#"{{"rois":[{all}]}}"#))
        };
        assert_eq!(many(200).unwrap().rois.len(), 200);
        let e = many(201).unwrap_err();
        assert_eq!(e, "image 1 would have more than 200 ROIs");
        let e = many(ROIS + 1).unwrap_err();
        assert!(e.contains("a list has more than 5000"), "{e}");
    }

    /// Two bytes of text became 24 of memory, before anything was counted.
    #[test]
    fn lists_are_counted_while_they_are_read() {
        let table = |rows: &str| {
            let columns = r#"[{"name":"a"}]"#;
            read(&format!(
                r#"{{"table":{{"columns":{columns},"rows":[{rows}]}}}}"#
            ))
        };
        let long = "0,".repeat(2 << 20) + "0";
        let e = table(&format!("[{long}]")).unwrap_err();
        assert!(e.contains("more than 40"), "{e}");
        let e = table(&("[],".repeat(CELLS) + "[]")).unwrap_err();
        assert!(e.contains("more than 200000 cells"), "{e}");
        let rows = "[0],".repeat(CELLS - 1) + "[0]";
        assert_eq!(table(&rows).unwrap().table.unwrap().rows.len(), CELLS);
        let points = "[0,0],".repeat(POINTS) + "[0,0]";
        let e = roi(&format!(r#"{{"polygon":[{points}]}}"#)).unwrap_err();
        assert!(e.contains("more than 20000"), "{e}");
    }

    #[test]
    fn no_text_becomes_a_formula_in_a_spreadsheet() {
        let csv = |text: &str| {
            let rows = format!(r#"[["{text}"]]"#);
            let json = format!(r#"{{"table":{{"columns":[{{"name":"{text}"}}],"rows":{rows}}}}}"#);
            read(&json).unwrap().table.unwrap().csv()
        };
        let both = |t: &str| format!("{t}\r\n{t}\r\n");
        assert_eq!(
            csv("x;=cmd|' /C calc'!A0"),
            both("\"x,=cmd|' /C calc'!A0\"")
        );
        assert_eq!(csv("x\\t=1+1"), both("x =1+1"));
        for sign in [
            "=", "+", "-", "@", "\u{ff1d}", "\u{ff0b}", "\u{ff0d}", "\u{ff20}",
        ] {
            assert_eq!(csv(&format!("{sign}1")), both(&format!("'{sign}1")));
            assert_eq!(csv(&format!(";{sign}1")), both(&format!("\",{sign}1\"")));
        }
    }

    #[test]
    fn tables_and_messages_are_checked() {
        let json = r#"{"message":"Done.\u0000\nOK","table":{"title":"T","columns":[{"name":"What"},
            {"name":"Mean","unit":"HU","decimals":1}],
            "rows":[["=1+1, \"x\"",12.345],["-",null]]}}"#;
        let out = read(json).unwrap();
        assert_eq!(out.message.as_deref(), Some("Done.\nOK"));
        let table = out.table.unwrap();
        assert_eq!(table.text(0, 1), "12.3");
        let csv = "What,Mean (HU)\r\n\"'=1+1, \"\"x\"\"\",12.3\r\n'-,\r\n";
        assert_eq!(table.csv(), csv);
        for (table, why) in [
            (r#"{"columns":[],"rows":[]}"#, "no column"),
            (r#"{"columns":[{"name":"a"}],"rows":[[1,2]]}"#, "as long"),
            (r#"{"columns":[{"name":"a"}],"rows":[[{}]]}"#, "cannot"),
        ] {
            let e = read(&format!(r#"{{"table":{table}}}"#)).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        let long = "m".repeat(1 << 20);
        let out = read(&format!(r#"{{"message":"{long}"}}"#)).unwrap();
        assert_eq!(out.message.unwrap().len(), LONGEST_MESSAGE);
        // Deeply nested input ends with an error, not with a full stack.
        assert!(read(&"[".repeat(1 << 20)).is_err());
    }

    #[test]
    fn only_what_the_manifest_says() {
        let manifest = br#"{"interface":1,"id":"t","name":"T","version":"1","author":"A",
            "kind":"other","works_on":"image","gives":["message"]}"#;
        let manifest = Manifest::read(manifest).unwrap();
        let json = br#"{"table":{"columns":[{"name":"a"}],"rows":[]}}"#;
        let e = Output::read(json, &manifest, &[]).unwrap_err();
        assert!(e.0.contains("does not say"));
    }
}
