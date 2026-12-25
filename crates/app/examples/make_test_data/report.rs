//! For the part `report` of the flow. Studies are numbered from 8000.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, numbered_slices};
use std::io::Error;
use std::path::Path;
use viewer_dicom_core::DicomFile;
use viewer_roi::{Point, Roi, Shape};
use viewer_roi_store::{Header, ImageRois, RoiSet, Software, SourceImage, Timestamp, save};

/// The image with the ROIs, from 1.
const WITH_ROIS: u32 = 4;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 8000, "Letter")?;
    let image = std::fs::read(folder.join(format!("volume/{WITH_ROIS:02}.dcm")))?;
    files.write("rois.dcm", rois(image)?)?;
    Ok(files.count)
}

/// Studies that all have a series 1 with ROIs on its image 2: number, patient, and date.
#[allow(dead_code)] // For the tests.
pub fn make_some(folder: &Path, studies: &[(u32, &str, &str)]) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    for (study, patient, date) in studies {
        for i in 1..=3 {
            let mut c = Canvas::new(64, 64, 0.0);
            c.square(8, 8, 48, 100.0);
            let slice = Dicom::new(*study, 1, i, CT_CLASS, "CT", "Volume")
                .patient(&format!("Example^{patient}"), patient, "19650101", "O")
                .study(date, "Some")
                .plane(
                    [-63.0, -63.0, f64::from(i) * 2.0],
                    "1\\0\\0\\0\\1\\0",
                    [2.0, 2.0],
                    2.0,
                )
                .signed(&c, 0.0, 1.0)
                .bytes(EXPLICIT);
            if i == 2 {
                files.write(&format!("{study}/rois.dcm"), rois(slice.clone())?)?;
            }
            files.write(&format!("{study}/{i}.dcm"), slice)?;
        }
    }
    Ok(files.count)
}

/// A length, an area and a text as this program saves them.
fn rois(image: Vec<u8>) -> std::io::Result<Vec<u8>> {
    let named = |shape, name: &str| {
        let mut roi = Roi::new(shape);
        roi.name = name.into();
        roi
    };
    let at = Point::new;
    let (a, b) = (at(10.0, 14.0), at(44.0, 14.0));
    let oval = Shape::Oval {
        center: at(32.0, 46.0),
        rx: 11.3,
        ry: 6.2,
    };
    let text = Shape::Text {
        at: at(12.0, 24.0),
        text: "Seen before".into(),
    };
    let rois = [
        named(Shape::Length { a, b }, "Diameter"),
        named(oval, "Region 1"),
        Roi::new(text),
    ];
    let missing = || Error::other("the image cannot have ROIs");
    let file = DicomFile::from_bytes(image).map_err(Error::other)?;
    let set = RoiSet {
        header: Header::of_file(&file).ok_or_else(missing)?,
        images: vec![ImageRois {
            image: SourceImage::of_file(&file, 0).map_err(Error::other)?,
            rois: rois.into_iter().map(Into::into).collect(),
        }],
    };
    let software = Software {
        name: "Test data".into(),
        manufacturer: String::new(),
        version: "1".into(),
    };
    let now = Timestamp::new(2026, 7, 2, 9, 30, 0).ok_or_else(missing)?;
    let saved = save(&set, &[], &software, now).map_err(Error::other)?;
    Ok(saved.report.bytes)
}

/// One page with a word on it.
#[allow(dead_code)] // For the tests.
pub fn pdf(word: &str) -> Vec<u8> {
    let drawn = format!("BT /F 24 Tf 40 80 Td ({word}) Tj ET");
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 150]/Contents 4 0 R/Resources<</Font<</F \
         <</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>>>"
            .to_owned(),
        format!("<</Length {}>>stream\n{drawn}\nendstream", drawn.len()),
    ];
    let mut out = "%PDF-1.4\n".to_owned();
    let mut places = String::new();
    for (i, object) in objects.iter().enumerate() {
        places += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj{object}endobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("xref\n0 5\n0000000000 65535 f \n{places}");
    out += &format!("trailer<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF");
    out.into_bytes()
}
