//! Pixels in another encoding, with everything else as it was.

#[path = "common/mod.rs"]
mod common;

use std::fs::File;
use std::path::{Path, PathBuf};

use common::*;
use viewer_dicom_core::DicomFile;
use viewer_media::{Recode, Unsuitable};

/// Images of all kinds that JPEG 2000 is used for: name, file, and what every frame has, by
/// pixel. The values are a ramp with rare extremes, so that each bit is needed.
fn kinds() -> Vec<(&'static str, Dicom, Vec<Vec<u8>>)> {
    const ROWS: u16 = 33;
    const COLUMNS: u16 = 57;
    let cells = usize::from(ROWS) * usize::from(COLUMNS);
    let base = |n: u32| {
        Dicom::new(n, 1, 1, 1)
            .us(0x0028_0010, ROWS)
            .us(0x0028_0011, COLUMNS)
            .raw(0x0009_0010, "LO", b"MAKER")
            .raw(0x0009_1001, "UN", &[1, 2, 3, 0xFF])
    };
    let depth = |d: Dicom, allocated: u16, stored: u16, signed: u16| {
        d.us(0x0028_0100, allocated)
            .us(0x0028_0101, stored)
            .us(0x0028_0102, stored - 1)
            .us(0x0028_0103, signed)
    };
    let mut out = Vec::new();
    for (name, stored, signed) in [
        ("u16", 16, false),
        ("s16", 16, true),
        ("u12", 12, false),
        ("s12", 12, true),
        ("u9", 9, false),
    ] {
        let value = |i: usize| -> u16 {
            let (low, high) = match signed {
                true => (-(1i32 << (stored - 1)), (1 << (stored - 1)) - 1),
                false => (0, (1 << stored) - 1),
            };
            let v = match i % 97 {
                0 => low,
                1 => high,
                _ => low + (i as i32 * 7) % (high - low + 1),
            };
            v as u16
        };
        let bytes: Vec<u8> = (0..cells).flat_map(|i| value(i).to_le_bytes()).collect();
        let d = depth(base(1), 16, stored, signed.into()).raw(0x7FE0_0010, "OW", &bytes);
        out.push((name, d, vec![bytes]));
    }
    // Three frames of 8 bits.
    let frames: Vec<Vec<u8>> = (0..3)
        .map(|f| (0..cells).map(|i| (i * 3 + f * 40) as u8).collect())
        .collect();
    let d = depth(base(1), 8, 8, 0).set(0x0028_0008, "IS", "3").raw(
        0x7FE0_0010,
        "OW",
        &frames.concat(),
    );
    out.push(("frames", d, frames));
    // Colours, by pixel and by plane.
    let rgb: Vec<u8> = (0..cells)
        .flat_map(|i| [i as u8, (i / 5) as u8, 255 - (i % 251) as u8])
        .collect();
    let colour = |d: Dicom, term: &str| {
        depth(d, 8, 8, 0)
            .us(0x0028_0002, 3)
            .us(0x0028_0006, 0)
            .set(0x0028_0004, "CS", term)
            .raw(0x7FE0_0010, "OW", &rgb)
    };
    out.push(("rgb", colour(base(1), "RGB"), vec![rgb.clone()]));
    out.push(("ybr", colour(base(1), "YBR_FULL"), vec![rgb.clone()]));
    let planes: Vec<u8> = (0..3)
        .flat_map(|c| rgb.iter().skip(c).step_by(3).copied())
        .collect();
    let d = colour(base(1), "RGB")
        .us(0x0028_0006, 1)
        .raw(0x7FE0_0010, "OW", &planes);
    out.push(("planes", d, vec![rgb.clone()]));
    // One line of pixels, which cannot be halved.
    let line: Vec<u8> = (0..200u16).flat_map(|v| (v * 300).to_le_bytes()).collect();
    let d = base(1)
        .us(0x0028_0010, 1)
        .us(0x0028_0011, 200)
        .raw(0x7FE0_0010, "OW", &line);
    out.push(("line", d, vec![line]));
    out
}

fn recode(how: Recode, from: &Path, name: &str) -> Result<PathBuf, Unsuitable> {
    let to = from.with_file_name(format!("{name}-{how:?}.dcm"));
    let room = how.space(from).unwrap()?;
    how.write(from, &mut File::create(&to).unwrap()).unwrap()?;
    assert!(to.metadata().unwrap().len() <= room);
    Ok(to)
}

fn frames(path: &Path) -> Vec<Vec<u8>> {
    let file = DicomFile::open(path).unwrap();
    let n = file.image().unwrap().frames;
    (0..n)
        .map(|f| file.decode_stored(f).unwrap().data)
        .collect()
}

#[test]
fn every_kind_of_pixels_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    for (name, file, wanted) in kinds() {
        for syntax in [EXPLICIT, IMPLICIT] {
            let from = write(dir.path(), name, &file.encoded(syntax));
            let packed = match recode(Recode::Compress, &from, name) {
                // There is little to gain with so few pixels.
                Err(Unsuitable::NotSmaller) if name == "line" => continue,
                packed => packed.unwrap_or_else(|e| panic!("{name}: {e}")),
            };
            assert!(frames(&packed) == wanted, "{name}");
            let read = DicomFile::open(&packed).unwrap();
            let syntax = &read.metadata().transfer_syntax_uid;
            assert_eq!(syntax, "1.2.840.10008.1.2.4.90");
            let plain = recode(Recode::Decompress, &packed, name).unwrap();
            assert!(frames(&plain) == wanted, "{name}");
        }
    }
}

/// Bits that belong to nobody are not simply dropped.
#[test]
fn what_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let why = |how: Recode, name: &str, bytes: &[u8]| {
        recode(how, &write(dir.path(), name, bytes), name).unwrap_err()
    };
    let plain = &kinds()[0].1;
    use Recode::{Compress, Decompress};
    let floats = plain
        .clone()
        .without(0x7FE0_0010)
        .raw(0x7FE0_0008, "OF", &[0; 16]);
    for (name, how, bytes, wanted) in [
        (
            "plain",
            Decompress,
            plain.bytes(),
            Unsuitable::NotCompressed,
        ),
        ("rle", Compress, plain.encoded(RLE), Unsuitable::Already),
        ("big", Compress, plain.encoded(BIG), Unsuitable::Kind),
        ("video", Decompress, plain.encoded(H264), Unsuitable::Video),
        (
            "lossy",
            Decompress,
            plain.encoded("1.2.840.10008.1.2.4.91"),
            Unsuitable::Lossy,
        ),
        (
            "report",
            Compress,
            plain
                .clone()
                .object("1.2.840.10008.5.1.4.1.1.88.11", "SR")
                .without(0x7FE0_0010)
                .bytes(),
            Unsuitable::NoImage,
        ),
        ("nothing", Compress, b"nothing".to_vec(), Unsuitable::Kind),
        (
            "signed",
            Compress,
            plain.clone().items(0xFFFA_FFFA, &[Dicom::empty()]).bytes(),
            Unsuitable::Signed,
        ),
        (
            "32 bits",
            Compress,
            plain
                .clone()
                .us(0x0028_0100, 32)
                .us(0x0028_0101, 32)
                .us(0x0028_0102, 31)
                .raw(0x7FE0_0010, "OW", &[0; 33 * 57 * 4])
                .bytes(),
            Unsuitable::Kind,
        ),
        (
            "overlay in the pixels",
            Compress,
            kinds()[2]
                .1
                .clone()
                .us(0x6000_0010, 33)
                .us(0x6000_0011, 57)
                .us(0x6000_0100, 16)
                .us(0x6000_0102, 15)
                .bytes(),
            Unsuitable::Kind,
        ),
    ] {
        assert_eq!(why(how, name, &bytes), wanted, "{name}");
    }
    let floats = why(Compress, "floats", &floats.bytes());
    assert!(matches!(floats, Unsuitable::Kind | Unsuitable::NoImage));
}

/// OpenJPEG of the C library, through Pillow, and pydicom for the rest. Only by hand, as not
/// every computer has them: `cargo test -p viewer-media --test recode -- --ignored`
#[test]
#[ignore = "needs Python with pydicom, numpy and Pillow"]
fn a_second_reader_sees_the_same() {
    let dir = tempfile::tempdir().unwrap();
    for (name, file, wanted) in kinds() {
        let from = write(dir.path(), name, &file.bytes());
        let Ok(_) = recode(Recode::Compress, &from, name) else {
            assert_eq!(name, "line");
            continue;
        };
        let path = dir.path().join(format!("{name}.raw"));
        std::fs::write(path, wanted.concat()).unwrap();
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/second_reader.py");
    let done = std::process::Command::new("python3")
        .arg("-I")
        .arg(script)
        .arg(dir.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&done.stdout);
    let error = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{text}{error}");
    assert_eq!(text.lines().count(), kinds().len() - 1, "{text}");
}
