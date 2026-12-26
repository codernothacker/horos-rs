//! What the standard has no place for, as JSON in a private element of the SR.
//!
//! (0079,xx00) holds the version of the format and (0079,xx01) the JSON, where `xx` is
//! the block of [`CREATOR`]. A reader that does not know the version leaves it alone.
//!
//! Kinds that came later are in (0079,xx02) and (0079,xx03), again a version and JSON. So an
//! earlier program still reads all others as they were drawn, and only the lines of these.
//! The elements are there without any such ROI too: they say that the program knows them, and
//! that what is missing was deleted. See [`crate::restore_later_kinds`].

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dicom_core::{PrimitiveValue, Tag, VR};
use serde::{Deserialize, Serialize};
use viewer_roi::{Layer, Mask, Picture, Point, Roi, Shape};

use crate::data::{MAX_ROIS, Obj, is_uid, put, text};

pub(crate) const GROUP: u16 = 0x0079;
pub(crate) const CREATOR: &str = "VIEWER ROI STORE";
const VERSION: &str = "1";
/// With layers, which earlier programs do not know. They then read the public parts.
const VERSION_2: &str = "2";
/// Of the later kinds.
const LATER: &str = "1";
/// Pixels of all brush masks of a file, inside and outside their images.
pub(crate) const MAX_MASK_PIXELS: usize = 1 << 28;

#[derive(Serialize, Deserialize)]
pub(crate) struct Block {
    pub rois: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Entry {
    /// Tracking UID of the measurement group.
    pub uid: String,
    /// Tracking Identifier as written, which can differ from `name`.
    pub label: String,
    /// Hash of the public coordinates.
    pub coordinates: String,
    shape: ShapeData,
    smooth: Option<bool>,
    pub name: String,
    pub comments: String,
    color: [f32; 3],
    opacity: f32,
    thickness: f32,
    locked: bool,
    selectable: bool,
    /// Files of earlier versions do not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<u64>,
}

type Pair = [f64; 2];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ShapeData {
    Length([Pair; 2]),
    Angle([Pair; 3]),
    Cobb([Pair; 4]),
    Axis([Pair; 4]),
    Perpendicular {
        line: [Pair; 2],
        ends: [Pair; 2],
        aspect: f64,
    },
    Rect([Pair; 2]),
    Oval {
        center: Pair,
        radii: Pair,
    },
    ClosedPolygon(Vec<Pair>),
    OpenPolygon(Vec<Pair>),
    Pencil(Vec<Pair>),
    Point(Pair),
    Text {
        at: Pair,
        text: String,
    },
    /// Head, then tail.
    Arrow([Pair; 2]),
    Brush {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        /// Number of equal neighbours, and their value.
        runs: Vec<(u32, u8)>,
    },
    Layer {
        corners: [Pair; 4],
        /// Base64.
        png: String,
    },
}

fn pair(p: &Point) -> Pair {
    [p.x, p.y]
}

fn at([x, y]: Pair) -> Point {
    Point::new(x, y)
}

impl From<&Shape> for ShapeData {
    fn from(shape: &Shape) -> Self {
        let all = |p: &[Point]| p.iter().map(pair).collect();
        match shape {
            Shape::Length { a, b } => ShapeData::Length([pair(a), pair(b)]),
            Shape::Angle { a, vertex, b } => ShapeData::Angle([pair(a), pair(vertex), pair(b)]),
            Shape::Cobb {
                first: [a, b],
                second: [c, d],
            } => ShapeData::Cobb([a, b, c, d].map(pair)),
            Shape::Axis(p) => ShapeData::Axis(p.each_ref().map(pair)),
            Shape::Perpendicular { line, ends, aspect } => ShapeData::Perpendicular {
                line: line.each_ref().map(pair),
                ends: ends.each_ref().map(pair),
                aspect: *aspect,
            },
            Shape::Rect { a, b } => ShapeData::Rect([pair(a), pair(b)]),
            Shape::Oval { center, rx, ry } => ShapeData::Oval {
                center: pair(center),
                radii: [*rx, *ry],
            },
            Shape::ClosedPolygon(p) => ShapeData::ClosedPolygon(all(p)),
            Shape::OpenPolygon(p) => ShapeData::OpenPolygon(all(p)),
            Shape::Pencil(p) => ShapeData::Pencil(all(p)),
            Shape::Point(p) => ShapeData::Point(pair(p)),
            Shape::Text { at, text } => ShapeData::Text {
                at: pair(at),
                text: text.clone(),
            },
            Shape::Arrow { head, tail } => ShapeData::Arrow([pair(head), pair(tail)]),
            Shape::Layer(layer) => ShapeData::Layer {
                corners: layer.corners.each_ref().map(pair),
                // It fails only without memory. An empty one cannot be read, which is told.
                png: STANDARD.encode(layer.picture.to_png().unwrap_or_default()),
            },
            Shape::Brush(mask) => {
                let (x, y, width, height) = mask.bounds();
                let runs = mask.data().chunk_by(|a, b| a == b);
                ShapeData::Brush {
                    x,
                    y,
                    width,
                    height,
                    // `save` refuses larger masks.
                    runs: runs.map(|r| (r.len() as u32, r[0])).collect(),
                }
            }
        }
    }
}

impl ShapeData {
    fn is_later(&self) -> bool {
        matches!(self, Self::Axis(_) | Self::Perpendicular { .. })
    }

    /// `None` if a mask does not have the size it states, or is larger than `budget`.
    fn restore(self, budget: &mut usize) -> Option<Shape> {
        let all = |p: Vec<Pair>| p.into_iter().map(at).collect();
        Some(match self {
            ShapeData::Length([a, b]) => Shape::Length { a: at(a), b: at(b) },
            ShapeData::Angle(p) => {
                let [a, vertex, b] = p.map(at);
                Shape::Angle { a, vertex, b }
            }
            ShapeData::Cobb(p) => {
                let [a, b, c, d] = p.map(at);
                Shape::Cobb {
                    first: [a, b],
                    second: [c, d],
                }
            }
            ShapeData::Axis(p) => Shape::Axis(p.map(at)),
            ShapeData::Perpendicular { line, ends, aspect } => {
                let shape = Shape::Perpendicular {
                    line: line.map(at),
                    ends: ends.map(at),
                    aspect,
                };
                (aspect.is_finite() && aspect > 0.0).then_some(shape)?
            }
            ShapeData::Rect([a, b]) => Shape::Rect { a: at(a), b: at(b) },
            ShapeData::Oval { center, radii } => Shape::Oval {
                center: at(center),
                rx: radii[0],
                ry: radii[1],
            },
            ShapeData::ClosedPolygon(p) => Shape::ClosedPolygon(all(p)),
            ShapeData::OpenPolygon(p) => Shape::OpenPolygon(all(p)),
            ShapeData::Pencil(p) => Shape::Pencil(all(p)),
            ShapeData::Point(p) => Shape::Point(at(p)),
            ShapeData::Text { at: p, text } => Shape::Text { at: at(p), text },
            ShapeData::Arrow([head, tail]) => Shape::Arrow {
                head: at(head),
                tail: at(tail),
            },
            ShapeData::Layer { corners, png } => {
                let picture = Picture::from_png(&STANDARD.decode(png).ok()?).ok()?;
                *budget = budget.checked_sub(picture.rgba().len())?;
                Shape::Layer(Layer {
                    corners: corners.map(at),
                    picture: picture.into(),
                })
            }
            ShapeData::Brush {
                x,
                y,
                width,
                height,
                runs,
            } => {
                let size = (width as usize).checked_mul(height as usize)?;
                let stated = runs
                    .iter()
                    .try_fold(0usize, |n, r| n.checked_add(r.0 as usize))?;
                if size != stated {
                    return None;
                }
                *budget = budget.checked_sub(size)?;
                let mut data = Vec::with_capacity(size);
                for (n, value) in runs {
                    data.resize(data.len() + n as usize, value);
                }
                Shape::Brush(Mask::new(x, y, width, height, data)?)
            }
        })
    }
}

impl Block {
    /// Every text that somebody typed, and whether all else is as this program writes it:
    /// numbers, UIDs and hashes. `None` for a block that it cannot read.
    pub fn texts(json: &[u8]) -> Option<Vec<String>> {
        let block: Block = serde_json::from_slice(json.trim_ascii_end()).ok()?;
        let mut out = Vec::new();
        for entry in block.rois {
            let hash = entry.coordinates.bytes().all(|b| b.is_ascii_hexdigit());
            if !hash || !is_uid(&entry.uid) {
                return None;
            }
            if let ShapeData::Text { text, .. } = entry.shape {
                out.push(text);
            }
            out.extend([entry.label, entry.name, entry.comments]);
        }
        Some(out)
    }
}

impl Entry {
    pub fn new(uid: String, label: String, coordinates: String, roi: &Roi) -> Self {
        Entry {
            uid,
            label,
            coordinates,
            shape: ShapeData::from(&roi.shape),
            smooth: roi.smooth,
            name: roi.name.clone(),
            comments: roi.comments.clone(),
            color: roi.color,
            opacity: roi.opacity,
            thickness: roi.thickness,
            locked: roi.locked,
            selectable: roi.selectable,
            group: roi.group,
        }
    }

    pub fn restore(self, budget: &mut usize) -> Option<Roi> {
        Some(Roi {
            shape: self.shape.restore(budget)?,
            smooth: self.smooth,
            name: self.name,
            comments: self.comments,
            color: self.color,
            opacity: self.opacity,
            thickness: self.thickness,
            locked: self.locked,
            selectable: self.selectable,
            group: self.group,
        })
    }
}

fn json(block: &Block) -> Result<PrimitiveValue, serde_json::Error> {
    let mut json = serde_json::to_vec(block)?;
    if json.len() % 2 == 1 {
        json.push(b' ');
    }
    Ok(PrimitiveValue::U8(json.into()))
}

pub(crate) fn write(obj: &mut Obj, block: Block) -> Result<(), serde_json::Error> {
    let (later, first): (Vec<_>, Vec<_>) = block.rois.into_iter().partition(|e| e.shape.is_later());
    let (block, later) = (Block { rois: first }, Block { rois: later });
    put(obj, Tag(GROUP, 0x0010), VR::LO, CREATOR);
    let version = |e: &Entry| match e.shape {
        ShapeData::Layer { .. } => VERSION_2,
        _ => VERSION,
    };
    let version = block.rois.iter().map(version).max().unwrap_or(VERSION);
    put(obj, Tag(GROUP, 0x1000), VR::LO, version);
    put(obj, Tag(GROUP, 0x1001), VR::OB, json(&block)?);
    put(obj, Tag(GROUP, 0x1002), VR::LO, LATER);
    put(obj, Tag(GROUP, 0x1003), VR::OB, json(&later)?);
    Ok(())
}

pub(crate) enum Content {
    /// Not written by this program, or somebody removed the block.
    Absent,
    /// Of a version that this program does not know.
    Newer,
    Damaged,
    Block(Block, Later),
}

/// What a file says about the later kinds.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Later {
    /// The program that wrote it does not know them.
    Unknown,
    /// All of them are among the entries.
    Known,
    /// It has kinds that this program does not know.
    Newer,
    Damaged,
}

pub(crate) fn read(obj: &Obj) -> Content {
    // Another program may have moved the block.
    let block = (0x10..=0xFF).find(|&e| text(obj, Tag(GROUP, e)).as_deref() == Some(CREATOR));
    let Some(block) = block else {
        return Content::Absent;
    };
    // In Implicit VR the elements are UN, so take the bytes.
    let bytes = |element: u16| {
        let element = obj.get(Tag(GROUP, block << 8 | element))?;
        element.to_bytes().ok()
    };
    let Some(version) = bytes(0) else {
        return Content::Damaged;
    };
    if ![VERSION, VERSION_2].contains(&&*String::from_utf8_lossy(version.trim_ascii())) {
        return Content::Newer;
    }
    let block = |element| {
        let json = bytes(element)?;
        let end = json.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        // Lists grow with the input: a length is never stated, except for masks.
        let block: Option<Block> = serde_json::from_slice(&json[..end]).ok();
        block.filter(|b| b.rois.len() <= MAX_ROIS)
    };
    let Some(mut all) = block(1) else {
        return Content::Damaged;
    };
    let later = match bytes(2) {
        None => Later::Unknown,
        Some(version) if version.trim_ascii() != LATER.as_bytes() => Later::Newer,
        Some(_) => match block(3) {
            None => Later::Damaged,
            Some(more) => {
                all.rois.extend(more.rois);
                Later::Known
            }
        },
    };
    Content::Block(all, later)
}
