//! The study of the part "roi", and an RT Structure Set for its slices.

use super::dicom::{CT_CLASS, Dicom, EXPLICIT, Files, item};
use super::roi;
use std::path::Path;

const STRUCTURE_SET: &str = "1.2.840.10008.5.1.4.1.1.481.3";

/// In mm, on the slices from .. to, and how many points.
type Contour = (std::ops::RangeInclusive<u32>, &'static str, Vec<[f64; 2]>);

fn ellipse([x, y]: [f64; 2], [rx, ry]: [f64; 2], n: u32) -> Vec<[f64; 2]> {
    let at = |i| (f64::from(i) * std::f64::consts::TAU / f64::from(n)).sin_cos();
    (0..n)
        .map(at)
        .map(|(sin, cos)| [x + rx * cos, y + ry * sin])
        .collect()
}

/// Name, colour and contours.
fn structures() -> [(&'static str, &'static str, Vec<Contour>); 5] {
    const CLOSED: &str = "CLOSED_PLANAR";
    [
        (
            "Body",
            "0\\220\\120",
            vec![
                (1..=5, CLOSED, ellipse([0.0, 0.0], [40.0, 50.0], 180)),
                // A hole in it.
                (1..=5, CLOSED, ellipse([0.0, -25.0], [8.0, 8.0], 90)),
            ],
        ),
        (
            "Tumour",
            "255\\70\\70",
            vec![
                (2..=4, CLOSED, ellipse([15.0, 15.0], [10.0, 10.0], 120)),
                (3..=3, CLOSED, ellipse([-20.0, 20.0], [6.0, 6.0], 60)),
            ],
        ),
        (
            "Heart",
            "90\\150\\255",
            vec![
                (3..=5, CLOSED, ellipse([-14.0, -4.0], [12.0, 12.0], 120)),
                // There is no such slice.
                (12..=12, CLOSED, ellipse([-14.0, -4.0], [9.0, 9.0], 60)),
            ],
        ),
        (
            "Isocentre",
            "255\\210\\60",
            vec![(3..=3, "POINT", vec![[5.0, 0.0]])],
        ),
        (
            "Table",
            "200\\200\\200",
            vec![(
                1..=5,
                "OPEN_PLANAR",
                vec![[-45.0, 55.0], [0.0, 58.0], [45.0, 55.0]],
            )],
        ),
    ]
}

fn even(text: &str, fill: u8) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(fill);
    }
    bytes
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let count = roi::make(folder)?;
    let mut files = Files::new(folder);
    let image = |i: u32| Dicom::new(9000, 1, i, CT_CLASS, "CT", "Slices");
    let frame = "2.25.301794261948172.9000.1";
    let (mut names, mut all) = (Vec::new(), Vec::new());
    for (number, (name, color, contours)) in (1_u32..).zip(structures()) {
        let number = even(&number.to_string(), b' ');
        names.extend(item(&[
            (0x3006, 0x0022, "IS", &number),
            (0x3006, 0x0024, "UI", &even(frame, 0)),
            (0x3006, 0x0026, "LO", &even(name, b' ')),
        ]));
        let mut items = Vec::new();
        for (slices, kind, points) in contours {
            for slice in slices {
                let z = f64::from(slice) * 3.0;
                let point = |[x, y]: &[f64; 2]| format!("{x:.4}\\{y:.4}\\{z:.4}");
                let data: Vec<String> = points.iter().map(point).collect();
                let of_image = item(&[
                    (0x0008, 0x1150, "UI", &even(CT_CLASS, 0)),
                    (0x0008, 0x1155, "UI", &even(image(slice).uid(), 0)),
                ]);
                items.extend(item(&[
                    (0x3006, 0x0016, "SQ", &of_image),
                    (0x3006, 0x0042, "CS", &even(kind, b' ')),
                    (0x3006, 0x0046, "IS", &even(&points.len().to_string(), b' ')),
                    (0x3006, 0x0050, "DS", &even(&data.join("\\"), b' ')),
                ]));
            }
        }
        all.extend(item(&[
            (0x3006, 0x002A, "IS", &even(color, b' ')),
            (0x3006, 0x0040, "SQ", &items),
            (0x3006, 0x0084, "IS", &number),
        ]));
    }
    let set = Dicom::new(9000, 7, 1, STRUCTURE_SET, "RTSTRUCT", "Structures")
        .patient("Example^Regions", "EX-9000", "19700101", "O")
        .study("20260702", "Regions")
        .set(0x3006, 0x0002, "SH", "Plan A")
        .set_bytes(0x3006, 0x0020, "SQ", names)
        .set_bytes(0x3006, 0x0039, "SQ", all);
    files.write("structures.dcm", set.bytes(EXPLICIT))?;
    Ok(count + files.count)
}
