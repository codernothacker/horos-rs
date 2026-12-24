//! For the part `media` of the flow. Studies are numbered from 7000.

use super::dicom::{
    CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files, JPEG, horos_rois, numbered_slices,
};
use std::io::Error;
use std::path::Path;
use viewer_dicom_core::DicomFile;
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_store::{Header, ImageRois, RoiSet, Software, SourceImage, Timestamp, save};

/// A triangle with this name. Made up, see the `README.md` there.
const TRIANGLE: &[u8] = include_bytes!("../../../roi/tests/fixtures/v11.bin");

const SCREENSHOT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.7";
const REPORT_CLASS: &str = "1.2.840.10008.5.1.4.1.1.88.11";

/// Three studies: 24 slices; a screenshot, a report and an image whose pixels are damaged; and
/// an image without a date.
pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 7000, "Disc")?;
    let mixed = |series, class, modality, text| {
        Dicom::new(7001, series, 1, class, modality, text)
            .patient("Example^Mixed", "EX-7001", "19750101", "O")
            .study("20260702", "Mixed")
    };
    let mut c = Canvas::new(96, 64, 20.0);
    c.text("7001", 48, 32, 4, 230.0);
    let gray = |c: &Canvas| c.values.iter().map(|v| *v as u8).collect::<Vec<_>>();
    let screenshot = mixed(1, SCREENSHOT_CLASS, "OT", "Screenshot")
        .set(0x0028, 0x0301, "CS", "YES")
        .pixels(96, 64, 1, "MONOCHROME2", 8, gray(&c));
    files.write("screenshot.dcm", screenshot.bytes(EXPLICIT))?;
    let report = mixed(2, REPORT_CLASS, "SR", "Report");
    files.write("report.dcm", report.bytes(EXPLICIT))?;
    let damaged = mixed(3, DX_CLASS, "DX", "Damaged")
        .pixels(96, 64, 1, "MONOCHROME2", 8, gray(&c))
        .damaged_jpeg();
    files.write("damaged.dcm", damaged.bytes(JPEG))?;
    files.write("undated.dcm", image(7002, 1, 1, "Undated").bytes(EXPLICIT))?;
    Ok(files.count)
}

/// A study of three images with ROIs of Horos on the first, and of this program on the second:
/// an outline, a brush and two texts, one of which names the patient. Only for the flow.
pub fn with_rois(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let about = |d: Dicom| {
        d.patient("Example^Regions", "EX-7003", "19700203", "O")
            .study("20260601", "ROIs")
    };
    let mut second = Vec::new();
    for i in 1..=3 {
        let slice = about(image(7003, 1, i, "Regions")).bytes(EXPLICIT);
        if i == 2 {
            second.clone_from(&slice);
        }
        files.write(&format!("rois/{i}.dcm"), slice)?;
    }
    let of_horos = Dicom::new(7003, 5002, 1, REPORT_CLASS, "SR", "OsiriX ROI SR");
    let of_horos = horos_rois(
        about(of_horos),
        CT_CLASS,
        "2.25.301794261948172.7003.1.1",
        TRIANGLE,
    );
    files.write("rois/horos.dcm", of_horos.bytes(EXPLICIT))?;

    let at = |x, y| Point::new(x, y);
    let named = |shape, name: &str| {
        let mut roi = Roi::new(shape);
        roi.name = name.into();
        roi
    };
    let text = |y, text: &str| Shape::Text {
        at: at(4.0, y),
        text: text.into(),
    };
    let missing = || Error::other("the image cannot have ROIs");
    let mask = Mask::new(20, 20, 2, 2, vec![1, 1, 0, 1]).ok_or_else(missing)?;
    let outline = vec![at(8.0, 8.0), at(24.5, 9.0), at(12.0, 30.0)];
    let rois = [
        named(Shape::ClosedPolygon(outline), "Lesion 1"),
        named(Shape::Brush(mask), "Vessel"),
        Roi::new(text(40.0, "calcified\nor a clip")),
        Roi::new(text(50.0, "of Mr EXAMPLE")),
    ];
    let file = DicomFile::from_bytes(second).map_err(Error::other)?;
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
    let now = Timestamp::new(2026, 6, 2, 9, 30, 0).ok_or_else(missing)?;
    let saved = save(&set, &[], &software, now).map_err(Error::other)?;
    for (n, mask) in saved.segmentations.into_iter().enumerate() {
        files.write(&format!("rois/mask{n}.dcm"), mask.bytes)?;
    }
    files.write("rois/report.dcm", saved.report.bytes)?;
    Ok(files.count)
}

/// An image of a study without a date.
pub fn image(study: u32, series: u32, i: u32, name: &str) -> Dicom {
    let mut c = Canvas::new(64, 64, 0.0);
    c.text(&i.to_string(), 32, 32, 5, 100.0);
    Dicom::new(study, series, i, CT_CLASS, "CT", &format!("Part {series}"))
        .patient(
            &format!("Example^{name}"),
            &format!("EX-{study}"),
            "19650101",
            "O",
        )
        .signed(&c, 0.0, 1.0)
}
