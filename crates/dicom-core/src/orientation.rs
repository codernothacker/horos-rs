//! Which way the edges of an image point, also for images without a position, such as X-rays.

use dicom_core::Tag;
use viewer_types::Vec3;

use crate::attrs::{Attr, Obj, text};

pub(crate) const PATIENT_ORIENTATION: Attr = Attr(Tag(0x0020, 0x0020), "PatientOrientation");
pub(crate) const ORIENTATION_IN_FRAME: Attr =
    Attr(Tag(0x0020, 0x9450), "PatientOrientationInFrameSequence");
const ORIENTATION_TYPE: Attr = Attr(Tag(0x0010, 0x2210), "AnatomicalOrientationType");
const SPECIES: Attr = Attr(Tag(0x0010, 0x2201), "PatientSpeciesDescription");

/// Directions of the rows, to the right edge, and of the columns, to the bottom edge.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageSides {
    /// Unit vectors of Image Orientation (Patient), which can be there without a position or
    /// a spacing.
    Vectors([Vec3; 2]),
    /// Letters of Patient Orientation (0020,0020), only when there are no vectors. One to
    /// three of A, P, L, R, H and F each, the main direction first, without opposites. The
    /// main directions of the two are not on the same axis.
    Letters([String; 2]),
}

/// The opposite of a direction, and None for other letters.
pub(crate) fn opposite(letter: char) -> Option<char> {
    Some(match letter {
        'A' => 'P',
        'P' => 'A',
        'L' => 'R',
        'R' => 'L',
        'H' => 'F',
        'F' => 'H',
        _ => return None,
    })
}

/// The letters of the first scope that has a value. A value that cannot be used gives none at
/// all: a wrong side is worse than no side.
pub(crate) fn letters<'a>(
    root: &Obj,
    mut scopes: impl Iterator<Item = &'a Obj>,
) -> Option<[String; 2]> {
    // Animals have other terms. Some look like human ones: PL is plantar, not back and left.
    let human = |s: String| {
        let s = s.to_lowercase();
        s.contains("homo sapiens") || s == "human"
    };
    if text(root, ORIENTATION_TYPE).is_some_and(|t| t != "BIPED")
        || text(root, SPECIES).is_some_and(|s| !human(s))
    {
        return None;
    }
    let value = scopes.find_map(|scope| text(scope, PATIENT_ORIENTATION))?;
    let values: Vec<&str> = value.split('\\').map(str::trim).collect();
    let [row, column] = values[..] else {
        return None;
    };
    let good = |value: &str| {
        (1..=3).contains(&value.len())
            && value.char_indices().all(|(i, letter)| {
                opposite(letter).is_some_and(|o| !value[..i].contains([letter, o]))
            })
    };
    if !good(row) || !good(column) {
        return None;
    }
    let first = |value: &str| value.chars().next();
    if first(row) == first(column) || first(row).and_then(opposite) == first(column) {
        return None;
    }
    Some([row.to_owned(), column.to_owned()])
}
