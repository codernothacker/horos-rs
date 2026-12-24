mod common;

use common::*;
use viewer_roi::{Channel, Mask, Point, Roi, Shape};
use viewer_roi_store::{CsvOptions, RoiEntry, csv};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

#[test]
fn table() {
    let slice = ct(3, 40, 30);
    let frame = slice.decode_frame(0).unwrap();
    let mut line = Roi::new(Shape::Length {
        a: p(0.0, 0.0),
        b: p(4.0, 8.0),
    });
    line.name = "=1+1, \"x\"".into();
    line.comments = "-5\nß".into();
    let brush = Mask::new(1, 0, 2, 1, vec![1, 1]).unwrap();
    let mut brush = Roi::new(Shape::Brush(brush));
    brush.name = "  @SUM(A1)".into();
    let stats = brush.statistics(&frame, Channel::Value).ok();
    let brush = RoiEntry {
        stats,
        ..brush.into()
    };
    let cine = Picture {
        class: US_MULTI,
        uid: "2.25.88.1",
        columns: 40,
        rows: 30,
        frames: 2,
    }
    .file();
    let film = Picture {
        class: DX,
        uid: "2.25.99.1",
        columns: 64,
        rows: 50,
        frames: 1,
    }
    .file();
    let square = || {
        let (a, b) = (p(0.0, 0.0), p(4.0, 5.0));
        RoiEntry::from(Roi::new(Shape::Rect { a, b }))
    };
    let set = set(vec![
        (&slice, 0, vec![line.into(), brush]),
        (&cine, 1, vec![square()]),
        (&film, 0, vec![square()]),
    ]);
    let table = String::from_utf8(csv(&set, CsvOptions::default())).unwrap();
    let header = "\u{feff}\"Series UID\",\"Image UID\",\"Frame\",\"Number\",\"Name\",\"Type\",\
        \"Length (mm)\",\"Length (pixels)\",\"Angle (degrees)\",\"Area (mm²)\",\
        \"Area (pixels)\",\"Perimeter (mm)\",\"Perimeter (pixels)\",\
        \"Corrected for magnification\",\"Pixel count\",\"Mean\",\"Standard deviation\",\
        \"Minimum\",\"Maximum\",\"Median\",\"Sum\",\"Unit of pixel values\",\"Comment\"\r\n";
    assert!(table.starts_with(header), "{table}");
    let ct = "\"2.25.1000.25\",\"2.25.77.3\",1";
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let expected = [
        format!("{ct},1,\"'=1+1, \"\"x\"\"\",\"Length\",5,,,,,,,yes,,,,,,,,\"\",\"'-5\nß\"\r\n"),
        format!(
            "{ct},2,\"'  @SUM(A1)\",\"Brush\",,,,0.75,,4,,yes,2,1.5,{half},1,2,1.5,3,\
             \"[hnsf'U]\",\"\"\r\n"
        ),
        "\"2.25.88.1\",2,1,\"\",\"Rectangle\",,,,,20,,18,,,,,,,,,,\"\"\r\n".to_owned(),
        "\"2.25.99.1\",1,1,\"\",\"Rectangle\",,,,0.2".to_owned(),
        ",no,,,,,,,,,\"\"\r\n".to_owned(),
    ];
    let mut rest = &table[header.len()..];
    for want in expected {
        let want = want.replace(",,\"\",\"'-5", ",,,\"'-5");
        let at = rest.find(&want).unwrap_or_else(|| panic!("{want}\n{rest}"));
        rest = &rest[at + want.len()..];
    }
    assert!(rest.is_empty());
    assert!(!table.contains("ller"));

    let table = String::from_utf8(csv(&set, CsvOptions { patient: true })).unwrap();
    assert!(table.starts_with("\u{feff}\"Patient name\",\"Patient ID\",\"Series UID\""));
    assert_eq!(
        table
            .matches("\"Müller^Jürgen=山田^太郎\",\"'=1+1\",")
            .count(),
        4
    );
}

/// The length of a single point is an empty sum, which is -0.
#[test]
fn no_negative_zero() {
    let slice = ct(3, 40, 30);
    let one = Roi::new(Shape::OpenPolygon(vec![p(1.0, 1.0)]));
    let set = set(vec![(&slice, 0, vec![one.into()])]);
    let table = String::from_utf8(csv(&set, CsvOptions::default())).unwrap();
    assert!(table.contains("\"Open polygon\",0,"), "{table}");
}
