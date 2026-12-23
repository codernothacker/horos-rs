//! Looking into received files: which study they belong to, and whether two
//! files hold the same object.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::panic::catch_unwind;
use std::path::Path;

use dicom_core::Tag;
use dicom_core::header::{DataElement, Header};
use dicom_core::value::Value;
use dicom_dictionary_std::tags;
use dicom_object::{DefaultDicomObject, InMemDicomObject, OpenFileOptions};

pub(crate) struct Ids {
    /// Empty when the file has none, as are the UIDs of the library.
    pub study_uid: String,
    pub series_uid: String,
}

/// As the library cleans its values.
fn clean(s: &str) -> String {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .replace('\0', "")
}

pub(crate) fn text(object: &InMemDicomObject, tag: Tag) -> String {
    let value = object.get(tag).and_then(|e| e.to_str().ok());
    value.map(|v| clean(&v)).unwrap_or_default()
}

/// `None` when the file cannot be read; the library then tells why.
pub(crate) fn ids(path: &Path) -> Option<Ids> {
    catch_unwind(|| {
        let file = OpenFileOptions::new()
            .read_until(tags::PIXEL_DATA)
            .open_file(path)
            .ok()?;
        Some(Ids {
            study_uid: text(&file, tags::STUDY_INSTANCE_UID),
            series_uid: text(&file, tags::SERIES_INSTANCE_UID),
        })
    })
    .ok()
    .flatten()
}

/// Whether both files hold the same object, whatever the encoding. `false`
/// also when that cannot be told.
pub(crate) fn same_object(a: &Path, b: &Path) -> bool {
    // Larger files are only compared byte by byte.
    const LIMIT: u64 = 512 << 20;
    if same_bytes(a, b).unwrap_or(false) {
        return true;
    }
    let small = |p: &Path| p.metadata().is_ok_and(|m| m.len() <= LIMIT);
    small(a)
        && small(b)
        && catch_unwind(|| {
            let open = |p: &Path| OpenFileOptions::new().open_file(p).ok();
            Some(same_values(&open(a)?, &open(b)?))
        })
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// Compare everything after the file meta information.
fn same_bytes(a: &Path, b: &Path) -> std::io::Result<bool> {
    let open = |path: &Path| -> std::io::Result<Option<(BufReader<File>, u64)>> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        // Preamble, magic code, group length as its first element.
        let mut head = [0; 144];
        file.read_exact(&mut head)?;
        if head[128..140] != *b"DICM\x02\0\0\0UL\x04\0" {
            return Ok(None);
        }
        let length = [head[140], head[141], head[142], head[143]];
        let start = 144 + u64::from(u32::from_le_bytes(length));
        file.seek(SeekFrom::Start(start))?;
        Ok(len
            .checked_sub(start)
            .map(|n| (BufReader::with_capacity(1 << 16, file), n)))
    };
    let (Some((mut a, len)), Some((mut b, other))) = (open(a)?, open(b)?) else {
        return Ok(false);
    };
    if len != other {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    let mut left = len;
    while left > 0 {
        let n = left.min(1 << 16) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

fn same_values(a: &DefaultDicomObject, b: &DefaultDicomObject) -> bool {
    let compressed = |o: &InMemDicomObject| {
        let pixels = o.get(tags::PIXEL_DATA);
        pixels.is_some_and(|e| e.fragments().is_some())
    };
    let ts = |o: &DefaultDicomObject| clean(o.meta().transfer_syntax());
    // Compressed on the way, or compressed in another way: the pixels cannot
    // be compared without decoding, but everything else can.
    let recoded = (compressed(a) || compressed(b)) && ts(a) != ts(b);
    same_objects(a, b, recoded)
}

fn same_objects(a: &InMemDicomObject, b: &InMemDicomObject, recoded: bool) -> bool {
    const PIXELS: [Tag; 8] = [
        tags::PIXEL_DATA,
        tags::EXTENDED_OFFSET_TABLE,
        tags::EXTENDED_OFFSET_TABLE_LENGTHS,
        tags::PHOTOMETRIC_INTERPRETATION,
        tags::PLANAR_CONFIGURATION,
        tags::LOSSY_IMAGE_COMPRESSION,
        tags::LOSSY_IMAGE_COMPRESSION_RATIO,
        tags::LOSSY_IMAGE_COMPRESSION_METHOD,
    ];
    let counts = |e: &&DataElement<InMemDicomObject>| {
        let tag = e.tag();
        let encoding = tag.1 == 0 || tag == tags::DATA_SET_TRAILING_PADDING;
        // Text is compared after decoding.
        !encoding && tag != tags::SPECIFIC_CHARACTER_SET && !(recoded && PIXELS.contains(&tag))
    };
    let (mut a, mut b) = (a.iter().filter(counts), b.iter().filter(counts));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a.tag() == b.tag() && same_element(a, b, recoded) => {}
            _ => return false,
        }
    }
}

fn same_element(
    a: &DataElement<InMemDicomObject>,
    b: &DataElement<InMemDicomObject>,
    recoded: bool,
) -> bool {
    match (a.value(), b.value()) {
        (Value::Sequence(a), Value::Sequence(b)) => {
            let (a, b) = (a.items(), b.items());
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_objects(a, b, recoded))
        }
        (Value::PixelSequence(a), Value::PixelSequence(b)) => a.fragments() == b.fragments(),
        (Value::Primitive(_), Value::Primitive(_)) => {
            let (Ok(a), Ok(b)) = (a.to_bytes(), b.to_bytes()) else {
                return false;
            };
            let trim = |v: &[u8]| {
                let end = v.iter().rposition(|b| !matches!(b, 0 | b' '));
                end.map_or(0, |n| n + 1)
            };
            // Padding depends on the writer. Zeros at the end of numbers are
            // cut from both, so lengths may differ only by one byte.
            a[..trim(&a)] == b[..trim(&b)] && a.len().abs_diff(b.len()) <= 1
        }
        _ => false,
    }
}
