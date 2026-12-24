//! For the part `metadata` of the flow. Studies are numbered from 9000.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, item};
use std::path::Path;

/// Letters of the comment, more than the list shows.
pub const LONG: usize = 9000;
/// Items of a private sequence, more than fit into any window.
pub const MANY: usize = 30_000;

/// One series of three images: with sequences within sequences, with a very long list, and
/// with a sequence that is damaged.
pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for i in 1..=3 {
        let mut c = Canvas::new(64, 64, 0.0);
        c.text(&i.to_string(), 32, 32, 6, 300.0);
        let deep = item(&[(0x0008, 0x0104, "LO", b"Deepest text")]);
        let view = item(&[
            (0x0008, 0x0104, "LO", b"cranio-caudal "),
            (0x0054, 0x0222, "SQ", &deep),
        ]);
        let comment = format!("Comment {i} ") + &"word ".repeat(LONG / 5);
        let image = Dicom::new(9000, 1, i, CT_CLASS, "CT", "Elements")
            .patient("Example^Elements", "EX-9000", "19650101", "O")
            .study("20260901", "Elements")
            .plane(
                [0.0, 0.0, f64::from(i) * 2.0],
                "1\\0\\0\\0\\1\\0",
                [1.0, 1.0],
                2.0,
            )
            .set(0x0020, 0x4000, "LT", &comment)
            .set_bytes(0x0054, 0x0220, "SQ", view)
            .set(0x0009, 0x0010, "LO", "EXAMPLE MAKER")
            .set(0x0009, 0x1001, "LO", "private text")
            .signed(&c, 0.0, 1.0);
        let image = match i {
            2 => {
                let many = (0..MANY).map(|n| {
                    let text = format!("Number {n:07}");
                    item(&[(0x0008, 0x0104, "LO", text.as_bytes())])
                });
                image.set_bytes(0x0009, 0x1002, "SQ", many.collect::<Vec<_>>().concat())
            }
            // An item that is longer than its sequence, behind the pixels.
            3 => {
                let bad = vec![0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0, 0, 1, 2, 3, 4];
                image
                    .set(0x7FE1, 0x0010, "LO", "EXAMPLE MAKER")
                    .set_bytes(0x7FE1, 0x1002, "SQ", bad)
            }
            _ => image,
        };
        files.write(&format!("elements/{i}.dcm"), image.bytes(EXPLICIT))?;
    }
    Ok(files.count)
}
