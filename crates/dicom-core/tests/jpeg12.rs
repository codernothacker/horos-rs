//! 12-bit colour JPEG, against other decoders and against the same components
//! as separate gray pictures. `jpeg12_expected.py` tells how the files are made.

mod common;

use common::*;
use viewer_dicom_core::{DicomError, DicomFile, Photometric};
use viewer_types::Pixels;

const WIDTH: usize = 33;
const HEIGHT: usize = 19;

fn dicom_tag(tag: u32) -> viewer_dicom_core::dicom_object::Tag {
    viewer_dicom_core::dicom_object::Tag((tag >> 16) as u16, tag as u16)
}

fn colour12(photometric: &str, stream: Vec<u8>) -> DataSet {
    gray16(HEIGHT as u16, WIDTH as u16, 12, false)
        .us(0x0028_0002, 3)
        .text(0x0028_0004, "CS", photometric)
        .us(0x0028_0006, 0)
        .fragments(vec![], vec![stream])
}

fn open(set: &DataSet) -> DicomFile {
    DicomFile::from_bytes(set.file(JPEG_EXTENDED)).unwrap()
}

fn rgb(set: &DataSet) -> Vec<u8> {
    match open(set).decode_frame(0).unwrap().pixels {
        Pixels::Rgba8(v) => v
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| p[..3].to_vec())
            .collect(),
        _ => panic!("not a colour picture"),
    }
}

/// The reason why neither way to read the picture gives one.
fn refusal(set: &DataSet) -> String {
    let file = open(set);
    let shown = file.decode_frame(0).map(|_| ()).unwrap_err();
    let stored = file.decode_stored(0).map(|_| ()).unwrap_err();
    assert_eq!(shown.to_string(), stored.to_string());
    shown.to_string()
}

struct Example {
    jpg: &'static [u8],
    ybr: &'static [u8],
    rgb: &'static [u8],
}

macro_rules! example {
    ($name:literal) => {
        Example {
            jpg: include_bytes!(concat!("jpeg12/", $name, ".jpg")),
            ybr: include_bytes!(concat!("jpeg12/", $name, ".ybr")),
            rgb: include_bytes!(concat!("jpeg12/", $name, ".rgb")),
        }
    };
}

const EXAMPLES: [Example; 3] = [example!("444"), example!("422"), example!("420")];

#[test]
fn every_subsampling_matches_gdcm() {
    for (i, e) in EXAMPLES.iter().enumerate() {
        let photometric = ["YBR_FULL", "YBR_FULL_422", "YBR_FULL_422"][i];
        // Planar Configuration says nothing about a compressed picture.
        for planar in [0, 1] {
            let set = colour12(photometric, e.jpg.to_vec()).us(0x0028_0006, planar);
            let stored = open(&set).decode_stored(0).unwrap();
            assert_eq!(stored.data, e.ybr, "{i} {planar}");
            assert_eq!(stored.image.photometric, Photometric::YbrFull);
            assert!(!stored.image.planar);
            assert_eq!(rgb(&set), e.rgb, "{i} {planar}");
        }
    }
}

/// Subsampled chroma proves that the picture is not RGB.
#[test]
fn a_header_that_says_rgb_for_subsampled_chroma() {
    let set = colour12("RGB", EXAMPLES[1].jpg.to_vec());
    assert_eq!(rgb(&set), EXAMPLES[1].rgb);
}

// ------------------------------------------------ streams put together here

/// The first marker segment with this code, from its FF to its end.
fn segment(stream: &[u8], code: u8) -> std::ops::Range<usize> {
    let mut at = 2;
    loop {
        let len = usize::from(u16::from_be_bytes([stream[at + 2], stream[at + 3]]));
        if stream[at + 1] == code {
            return at..at + 2 + len;
        }
        at += 2 + len;
    }
}

struct Stream<'a> {
    /// One 12-bit gray picture per component, all of one quality.
    planes: [&'a [u8]; 3],
    ids: [u8; 3],
    sampling: [u8; 3],
    extra: &'a [u8],
    scans: usize,
}

impl Stream<'_> {
    /// Each component in a scan of its own.
    fn build(&self) -> Vec<u8> {
        let first = self.planes[0];
        let mut out = vec![0xFF, 0xD8];
        out.extend(self.extra);
        out.extend(&first[segment(first, 0xDB)]);
        out.extend([0xFF, 0xC1, 0, 17, 12]);
        out.extend((HEIGHT as u16).to_be_bytes());
        out.extend((WIDTH as u16).to_be_bytes());
        out.push(3);
        for i in 0..3 {
            out.extend([self.ids[i], self.sampling[i], 0]);
        }
        for (plane, id) in self.planes.iter().zip(self.ids).take(self.scans) {
            let mut rest = 2;
            while plane[rest + 1] != 0xDA {
                let len = usize::from(u16::from_be_bytes([plane[rest + 2], plane[rest + 3]]));
                if plane[rest + 1] == 0xC4 {
                    out.extend(&plane[rest..rest + 2 + len]);
                }
                rest += 2 + len;
            }
            let scan = out.len();
            out.extend(&plane[rest..plane.len() - 2]);
            out[scan + 5] = id;
        }
        out.extend([0xFF, 0xD9]);
        out
    }
}

fn gray_stream(values: &[u16], width: usize) -> Vec<u8> {
    jpeg(values, width, 1, 12, JpegKind::Lossy(97))
}

fn gray_values(stream: &[u8], width: usize) -> Vec<u16> {
    let height = 19;
    let set = gray16(height, width as u16, 12, false).fragments(vec![], vec![stream.to_vec()]);
    let bytes = open(&set).decode_stored(0).unwrap().data;
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect()
}

/// Three pictures that cannot be taken for each other.
fn planes() -> [Vec<u8>; 3] {
    let ramp = ramp(WIDTH, HEIGHT, 4095);
    let turned: Vec<u16> = ramp.iter().rev().copied().collect();
    let flat: Vec<u16> = ramp.iter().map(|v| 3000 - v / 4).collect();
    [ramp, turned, flat].map(|p| gray_stream(&p, WIDTH))
}

const ADOBE_RGB: &[u8] = b"\xFF\xEE\x00\x0EAdobe\x00\x64\0\0\0\0\0";
const ADOBE_YBR: &[u8] = b"\xFF\xEE\x00\x0EAdobe\x00\x64\0\0\0\0\x01";
const ADOBE_YCCK: &[u8] = b"\xFF\xEE\x00\x0EAdobe\x00\x64\0\0\0\0\x02";
const JFIF: &[u8] = b"\xFF\xE0\x00\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0";

#[test]
fn components_in_separate_scans() {
    let planes = planes();
    let gray = planes.each_ref().map(|p| gray_values(p, WIDTH));
    let stream = |ids, extra| {
        Stream {
            planes: planes.each_ref().map(Vec::as_slice),
            ids,
            sampling: [0x11; 3],
            extra,
            scans: 3,
        }
        .build()
    };
    let expected: Vec<u16> = (0..WIDTH * HEIGHT)
        .flat_map(|i| [gray[0][i], gray[1][i], gray[2][i]])
        .collect();
    let bytes: Vec<u8> = expected.iter().map(|v| (v >> 4) as u8).collect();
    let numbers = [1, 2, 3];
    // What the header says, what the stream says, and whether that is RGB.
    for (photometric, ids, extra, is_rgb) in [
        ("RGB", numbers, &[][..], true),
        ("RGB", *b"RGB", &[], true),
        ("RGB", numbers, ADOBE_RGB, true),
        // An explicit marker is stronger than the header, as with 8 bits.
        ("YBR_FULL", numbers, ADOBE_RGB, true),
        ("RGB", numbers, ADOBE_YBR, false),
        ("YBR_FULL", numbers, &[], false),
        ("YBR_FULL", numbers, JFIF, false),
        ("YBR_FULL_422", numbers, ADOBE_YBR, false),
    ] {
        let set = colour12(photometric, stream(ids, extra));
        let stored = open(&set).decode_stored(0).unwrap();
        assert_eq!(stored.data, le_bytes(&expected));
        let found = stored.image.photometric;
        assert_eq!(found == Photometric::Rgb, is_rgb, "{photometric} {extra:?}");
        assert_eq!(rgb(&set) == bytes, is_rgb, "{photometric} {extra:?}");
    }
    for (photometric, ids, extra, reason) in [
        ("YBR_FULL", *b"RGB", &[][..], "colour space"),
        ("RGB", numbers, JFIF, "colour space"),
        ("RGB", numbers, ADOBE_YCCK, "Adobe"),
        ("YBR_ICT", numbers, &[], "Photometric"),
    ] {
        let text = refusal(&colour12(photometric, stream(ids, extra)));
        assert!(text.contains(reason), "{text}");
    }
}

#[test]
fn what_would_give_a_wrong_picture_is_refused() {
    let planes = planes();
    let good = Stream {
        planes: planes.each_ref().map(Vec::as_slice),
        ids: [1, 2, 3],
        sampling: [0x11; 3],
        extra: &[],
        scans: 3,
    };
    let refuse = |stream: Vec<u8>, reason: &str| {
        let text = refusal(&colour12("YBR_FULL", stream));
        assert!(text.contains(reason), "{text}, not {reason}");
    };
    let stream = good.build();
    // The last component never comes, and the end marker is there.
    refuse(Stream { scans: 2, ..good }.build(), "component is missing");
    let twice = Stream {
        ids: [1, 2, 2],
        ..good
    };
    refuse(twice.build(), "comes twice");
    for (sampling, reason) in [
        ([0x12, 0x11, 0x11], "4:4:4"),
        ([0x41, 0x11, 0x11], "4:4:4"),
        ([0x11, 0x21, 0x21], "4:4:4"),
        ([0x11, 0x11, 0x21], "unusual"),
        ([0x11, 0x00, 0x00], "4:4:4"),
    ] {
        refuse(Stream { sampling, ..good }.build(), reason);
    }
    let subsampled = Stream {
        sampling: [0x21, 0x11, 0x11],
        extra: ADOBE_RGB,
        ..good
    };
    refuse(subsampled.build(), "subsampled RGB");

    // Another coding under the same transfer syntax.
    let frame = segment(&stream, 0xC1).start + 1;
    for (code, reason) in [
        (0xC2, "not sequential"),
        (0xC5, "hierarchical JPEG"),
        (0xC9, "arithmetic coding"),
        (0xCA, "arithmetic coding"),
        (0xCD, "hierarchical JPEG with arithmetic coding"),
        (0xF7, "JPEG-LS"),
    ] {
        let mut other = stream.clone();
        other[frame] = code;
        refuse(other, reason);
    }
    let mut ten = stream.clone();
    ten[frame + 3] = 10;
    refuse(ten, "10-bit DCT JPEG with 3 components");

    // Cut anywhere: an error, never a picture that is partly gray.
    for source in [&stream, &EXAMPLES[2].jpg.to_vec()] {
        for n in (0..source.len() - 1).step_by(7) {
            let set = colour12("YBR_FULL_422", source[..n].to_vec());
            assert!(open(&set).decode_frame(0).is_err(), "{n}");
        }
    }

    let header = |change: fn(DataSet) -> DataSet| {
        refusal(&change(colour12("YBR_FULL", EXAMPLES[0].jpg.to_vec())))
    };
    let bits = header(|s| s.us(0x0028_0101, 16).us(0x0028_0102, 15));
    assert!(bits.contains("Bits Stored is 12 in the image and 16"));
    assert!(header(|s| s.us(0x0028_0103, 1)).contains("signed"));
    assert!(header(|s| s.us(0x0028_0011, 32)).contains("the size is 33x19"));
}

#[test]
fn formats_that_are_not_decoded_say_their_name() {
    let set = colour12("YBR_FULL", EXAMPLES[0].jpg.to_vec());
    let reason = |set: &DataSet, uid: &str| {
        let file = DicomFile::from_bytes(set.file(&format!("1.2.840.10008.1.2.{uid}"))).unwrap();
        let e = file.decode_frame(0).unwrap_err();
        assert!(matches!(e, DicomError::UnsupportedTransferSyntax(_)));
        e.to_string()
    };
    for (uid, name) in [
        ("4.52", "JPEG with arithmetic coding"),
        ("4.92", "JPEG 2000 Part 2"),
        ("4.100", "MPEG-2 video"),
        ("4.102", "H.264 video"),
        ("4.106.1", "H.264 video"),
        ("4.107", "HEVC"),
        ("4.110", "JPEG XL"),
        ("4.112", "JPEG XL"),
        ("7.1", "1.2.840.10008.1.2.7.1"),
    ] {
        let text = reason(&set, uid);
        assert!(text.contains(name), "{text}");
    }
    // JPIP has no pixel data. The header can be read, deflated or not.
    let without = set
        .without(0x7FE0_0010)
        .text(0x0028_7FE0, "UR", "http://localhost/none.jp2");
    for uid in ["4.94", "4.204"] {
        assert!(reason(&without, uid).contains("JPIP"));
    }
    let deflated = without.file(DEFLATED);
    let at = deflated.windows(5).position(|w| w == b".1.99").unwrap();
    let mut jpip = deflated;
    jpip[at..at + 5].copy_from_slice(b".4.95");
    let jpip = DicomFile::from_bytes(jpip).unwrap();
    assert_eq!(
        jpip.metadata().transfer_syntax_uid,
        "1.2.840.10008.1.2.4.95"
    );
    assert!(jpip.data_set().get(dicom_tag(0x0028_7FE0)).is_some());
    let e = jpip.decode_frame(0).unwrap_err();
    assert!(e.to_string().contains("JPIP"), "{e}");
}

/// Films have this Photometric Interpretation. It must not hide what they are.
#[test]
fn films_are_described_but_not_decoded_as_pictures() {
    let film = color8(4, 4, "YBR_PARTIAL_420", 0).text(0x0028_0008, "IS", "3");
    let coded = film.clone().fragments(vec![], vec![vec![0; 40]]);
    let file = DicomFile::from_bytes(coded.file("1.2.840.10008.1.2.4.102")).unwrap();
    let image = file.image().unwrap();
    assert_eq!((image.frames, image.columns), (3, 4));
    assert_eq!(image.photometric, Photometric::YbrPartial420);
    let e = file.decode_frame(0).unwrap_err();
    assert!(e.to_string().contains("H.264"), "{e}");
    let native = film.put(0x7FE0_0010, "OW", Value::Bytes(vec![0; 200]));
    let native = DicomFile::from_bytes(native.file(EXPLICIT)).unwrap();
    for e in [
        native.decode_frame(0).map(|_| ()).unwrap_err(),
        native.decode_stored(0).map(|_| ()).unwrap_err(),
    ] {
        assert!(e.to_string().contains("YBR_PARTIAL_420"), "{e}");
    }
}
