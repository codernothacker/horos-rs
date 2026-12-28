//! The two studies to practise with: a chest made from formulas, by the same code that makes the
//! test data. They are made on the user's computer when the tour begins, so that nothing has to
//! be shipped, and there are no images of a person in them.

#[path = "../../examples/make_test_data/body.rs"]
#[allow(dead_code, clippy::duplicate_mod)]
mod body;
#[path = "../../examples/make_test_data/dicom.rs"]
#[allow(dead_code, clippy::duplicate_mod)]
mod dicom;

use body::{Body, SPACING, UNIT};
use dicom::{CT_CLASS, Dicom, EXPLICIT, Files};
use std::path::Path;

/// It stands on the images, in the list and in the titles.
pub const NAME: &str = "Practice^Patient";
const ID: &str = "PRACTICE-1";
const DESCRIPTION: &str = "Practice CT, made-up images";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Study {
    Now,
    /// Half a year before. It has thicker slices, and the round spot is smaller.
    Before,
}

impl Study {
    fn number(self) -> u32 {
        match self {
            Self::Now => 9901,
            Self::Before => 9902,
        }
    }

    pub fn uid(self) -> String {
        dicom::study_uid(self.number())
    }

    pub fn folder(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Before => "before",
        }
    }
}

/// Writes it into its folder below this one.
pub fn make(study: Study, below: &Path) -> std::io::Result<()> {
    let (lump, slices, days) = match study {
        Study::Now => (0.075, 128, 0),
        Study::Before => (0.05, 64, 180),
    };
    let body = Body::new(lump);
    let folder = below.join(study.folder());
    let mut files = Files::new(&folder);
    let step = 2.0 * UNIT / f64::from(slices - 1);
    let day = body::day(days);
    for i in 0..slices {
        let part = f64::from(i) / f64::from(slices - 1);
        let (number, image) = (study.number(), i + 1);
        let slice = Dicom::new(number, 1, image, CT_CLASS, "CT", "Chest, practice")
            .patient(NAME, ID, "19700101", "O")
            .study(&day, DESCRIPTION)
            .plane(
                [-UNIT, -UNIT, UNIT - part * 2.0 * UNIT],
                "1\\0\\0\\0\\1\\0",
                [SPACING, SPACING],
                step,
            )
            // Both lie at the same place, so that they are gone through together.
            .set(0x0020, 0x0052, "UI", &format!("{}.1", Study::Now.uid()))
            .set(0x0028, 0x1050, "DS", "45")
            .set(0x0028, 0x1051, "DS", "420")
            .signed(&body.slice(part), -1024.0, 1.0);
        files.write(&format!("{image:03}.dcm"), slice.bytes(EXPLICIT))?;
    }
    Ok(())
}
