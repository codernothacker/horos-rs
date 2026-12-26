use std::collections::BTreeSet;
use viewer_roi::{Mask, Point, Roi, Shape, Spacing};
use viewer_roi_tools::*;
use viewer_types::PlaneGeometry;

/// xorshift64*, so that a seed gives the same run everywhere.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 32) % n as u64) as usize
    }

    pub fn range(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn chance(&mut self, p: f64) -> bool {
        self.range(0.0, 1.0) < p
    }

    pub fn point(&mut self, low: f64, high: f64) -> Point {
        Point::new(self.range(low, high), self.range(low, high))
    }
}

pub fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

pub const KEY: ImageKey = ImageKey(1);

pub fn image(key: u64, width: u32, height: u32, spacing: Spacing) -> ImageInfo {
    ImageInfo {
        key: ImageKey(key),
        width,
        height,
        spacing,
        plane: None,
        frame_of_reference: None,
    }
}

pub fn on_plane(key: u64, width: u32, height: u32, plane: PlaneGeometry) -> ImageInfo {
    ImageInfo {
        plane: Some(plane),
        ..image(key, width, height, Spacing::of_plane(&plane).unwrap())
    }
}

pub fn pixels(mask: &Mask) -> BTreeSet<(i64, i64)> {
    let (x, y, w, h) = mask.bounds();
    let (x, y) = (i64::from(x), i64::from(y));
    (y..y + i64::from(h))
        .flat_map(|r| (x..x + i64::from(w)).map(move |c| (c, r)))
        .filter(|&(c, r)| mask.contains(c, r))
        .collect()
}

pub fn mask_of(pixels: &BTreeSet<(i64, i64)>, width: u32, height: u32) -> Mask {
    let data = (0..i64::from(height))
        .flat_map(|r| (0..i64::from(width)).map(move |c| (c, r)))
        .map(|p| u8::from(pixels.contains(&p)))
        .collect();
    Mask::new(0, 0, width, height, data).unwrap()
}

/// Everything a document holds, in order.
pub fn state(document: &Document) -> Vec<(ImageKey, RoiId, Roi)> {
    let of = |i| document.rois(i).map(move |(id, r)| (i, id, Roi::clone(r)));
    document.images().flat_map(of).collect()
}

/// One finite shape of every kind.
pub fn all_shapes(rng: &mut Rng) -> Vec<Shape> {
    let mut p = || rng.point(5.0, 55.0);
    let mut shapes = vec![
        Shape::Length { a: p(), b: p() },
        Shape::Arrow {
            head: p(),
            tail: p(),
        },
        Shape::Angle {
            a: p(),
            vertex: p(),
            b: p(),
        },
        Shape::Cobb {
            first: [p(), p()],
            second: [p(), p()],
        },
        Shape::Axis([p(), p(), p(), p()]),
        Shape::Perpendicular {
            line: [p(), p()],
            ends: [p(), p()],
            aspect: 1.25,
        },
        Shape::Rect { a: p(), b: p() },
        Shape::Oval {
            center: p(),
            rx: 4.5,
            ry: 7.25,
        },
        Shape::ClosedPolygon((0..5).map(|_| p()).collect()),
        Shape::OpenPolygon((0..4).map(|_| p()).collect()),
        Shape::Pencil((0..9).map(|_| p()).collect()),
        Shape::Point(p()),
        Shape::Text {
            at: p(),
            text: "note".into(),
        },
    ];
    let mut mask = Mask::empty();
    mask.stroke(p(), p(), (3.0, 2.0), true, 64, 64);
    shapes.push(Shape::Brush(mask));
    shapes
}
