//! Writes `selected.roi` and `series.rois_series` with made-up ROIs into a folder, to be
//! loaded in Horos on a series of at least 5 images without a pixel spacing or a position in
//! the patient, or read by `tests/fixtures/read.m`.
//!
//!     cargo run -p viewer-roi --example write_horos_files -- FOLDER

use std::sync::Arc;
use viewer_roi::horos::{ArchivedRoi, Place, encode_rois, encode_series};
use viewer_roi::{Layer, Mask, Picture, Point, Roi, Shape};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args_os().nth(1).ok_or("name a folder")?;
    let folder = std::path::PathBuf::from(folder);
    let place = Place::new(None, None);
    let rois: Result<Vec<_>, _> = made_up()
        .iter()
        .map(|roi| ArchivedRoi::from_roi(roi, place))
        .collect();
    let rois = rois?;
    std::fs::write(folder.join("selected.roi"), encode_rois(&rois)?)?;
    let images: Vec<Vec<_>> = (0..5)
        .map(|image| {
            let these = rois.iter().enumerate().filter(|(i, _)| i % 5 == image);
            these.map(|(_, roi)| roi.clone()).collect()
        })
        .collect();
    std::fs::write(folder.join("series.rois_series"), encode_series(&images)?)?;
    Ok(())
}

fn made_up() -> Vec<Roi> {
    let p = Point::new;
    let ring = |x: f64, y: f64| {
        vec![
            p(x, y),
            p(x + 30.0, y + 5.0),
            p(x + 25.0, y + 30.0),
            p(x - 5.0, y + 20.0),
        ]
    };
    // A disc of 21 pixels.
    let inside = |i: i32| {
        let (x, y) = (i % 21 - 10, i / 21 - 10);
        if x * x + y * y <= 100 { 255 } else { 0 }
    };
    let disc = Mask::new(10, 90, 21, 21, (0..441).map(inside).collect());
    // Red grows to the right, green to the bottom.
    let color = |i: u32| [(i % 32 * 8) as u8, (i / 32 * 8) as u8, 128, 255];
    let picture = Picture::new(32, 24, (0..32 * 24).flat_map(color).collect());
    let shapes = [
        (
            "Length 50 pixels",
            Shape::Length {
                a: p(10.0, 10.0),
                b: p(40.0, 50.0),
            },
        ),
        (
            "Right angle",
            Shape::Angle {
                a: p(50.0, 10.0),
                vertex: p(50.0, 40.0),
                b: p(80.0, 40.0),
            },
        ),
        (
            "Cobb 45",
            Shape::Cobb {
                first: [p(90.0, 10.0), p(120.0, 10.0)],
                second: [p(90.0, 20.0), p(110.0, 40.0)],
            },
        ),
        (
            "Rectangle 20 x 10",
            Shape::Rect {
                a: p(9.5, 59.5),
                b: p(29.5, 69.5),
            },
        ),
        (
            "Oval 12 x 6",
            Shape::Oval {
                center: p(60.0, 65.0),
                rx: 12.0,
                ry: 6.0,
            },
        ),
        ("Closed, smooth", Shape::ClosedPolygon(ring(90.0, 50.0))),
        ("Open, straight", Shape::OpenPolygon(ring(50.0, 85.0))),
        ("Pencil", Shape::Pencil(ring(95.0, 90.0))),
        ("Point", Shape::Point(p(5.0, 5.0))),
        (
            "",
            Shape::Text {
                at: p(20.0, 80.0),
                text: "Gr\u{f6}\u{df}e".into(),
            },
        ),
        (
            "Arrow",
            Shape::Arrow {
                head: p(45.0, 60.0),
                tail: p(35.0, 80.0),
            },
        ),
        ("Disc", Shape::Brush(disc.unwrap_or(Mask::empty()))),
        (
            "Layer 32 x 24",
            Shape::Layer(Layer::on_pixels(
                Arc::new(picture.expect("the size is right")),
                50,
                120,
            )),
        ),
    ];
    let make = |(i, (name, shape)): (usize, (&str, Shape))| Roi {
        name: name.to_owned(),
        smooth: Some(name.contains("smooth")),
        comments: format!("made up, number {i}"),
        color: [0.0, 1.0, if i % 2 == 0 { 0.0 } else { 1.0 }],
        ..Roi::new(shape)
    };
    shapes.into_iter().enumerate().map(make).collect()
}
