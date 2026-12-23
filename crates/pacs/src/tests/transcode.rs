//! Decompressing for nodes that take uncompressed objects only.

use dicom_core::DicomValue;
use dicom_core::value::PixelFragmentSequence;
use dicom_object::OpenFileOptions;
use sha2::{Digest, Sha256};
use viewer_dicom_core::DicomFile;
use viewer_net::{TranscodeRequest, Transcoder};

use super::*;
use crate::transcode::Decompress;

pub const RLE: &str = uids::RLE_LOSSLESS;

/// PackBits with literals only, one segment for each byte of the samples.
fn rle(segments: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 64];
    out[0] = segments.len() as u8;
    for (i, segment) in segments.iter().enumerate() {
        let start = (out.len() as u32).to_le_bytes();
        out[4 + 4 * i..8 + 4 * i].copy_from_slice(&start);
        for chunk in segment.chunks(128) {
            out.push(chunk.len() as u8 - 1);
            out.extend(chunk);
        }
        if out.len() % 2 == 1 {
            out.push(0x80);
        }
    }
    out
}

fn compressed(mut object: InMemDicomObject, frames: Vec<Vec<u8>>) -> InMemDicomObject {
    let fragments = PixelFragmentSequence::new_fragments(frames);
    object.put(DataElement::new(tags::PIXEL_DATA, VR::OB, fragments));
    object
}

pub fn rle_slice(study: u32, image: u32) -> InMemDicomObject {
    let object = slice(study, 1, image);
    let samples = object
        .element(tags::PIXEL_DATA)
        .unwrap()
        .to_bytes()
        .unwrap();
    let plane = |at| samples.chunks(2).map(|s| s[at]).collect::<Vec<u8>>();
    let frame = rle(&[plane(1), plane(0)]);
    compressed(object, vec![frame])
}

/// The data set in both target encodings, read by `dicom-object`.
fn transcode(path: &Path, from: &str) -> Option<[InMemDicomObject; 2]> {
    let one = |to: &str| {
        let request = TranscodeRequest {
            path: path.to_owned(),
            from_transfer_syntax: from.into(),
            to_transfer_syntax: to.into(),
        };
        let data = Decompress.transcode(&request).ok()?;
        assert_eq!(data.len() % 2, 0);
        let ts = if to == EXPLICIT {
            dicom_transfer_syntax_registry::entries::EXPLICIT_VR_LITTLE_ENDIAN.erased()
        } else {
            dicom_transfer_syntax_registry::entries::IMPLICIT_VR_LITTLE_ENDIAN.erased()
        };
        Some(InMemDicomObject::read_dataset_with_ts(data.as_slice(), &ts).unwrap())
    };
    let (a, b) = (one(EXPLICIT), one(IMPLICIT));
    assert_eq!(a.is_some(), b.is_some());
    Some([a?, b?])
}

fn text(object: &InMemDicomObject, tag: Tag) -> String {
    crate::compare::text(object, tag)
}

pub fn pixels(object: &InMemDicomObject) -> Vec<u8> {
    let element = object.element(tags::PIXEL_DATA).unwrap();
    element.to_bytes().unwrap().into_owned()
}

#[test]
fn lossless_input_gives_the_same_object() {
    let dir = tempfile::tempdir().unwrap();
    // A sequence, private values and text that is not ASCII.
    let extra = |mut o: InMemDicomObject| {
        let mut item = InMemDicomObject::new_empty();
        set(&mut item, tags::CODE_VALUE, VR::SH, "T-1");
        set(&mut item, tags::CODE_MEANING, VR::LO, "Schädel");
        let items = DicomValue::new_sequence(vec![item; 2], dicom_core::Length::UNDEFINED);
        set(&mut o, tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 100");
        set(&mut o, tags::PATIENT_NAME, VR::PN, "Müller^Jörg");
        o.put(DataElement::new(
            tags::ANATOMIC_REGION_SEQUENCE,
            VR::SQ,
            items,
        ));
        set(&mut o, Tag(0x0009, 0x0010), VR::LO, "TEST");
        let private = PrimitiveValue::from(vec![1u8, 2, 3, 4]);
        o.put(DataElement::new(Tag(0x0009, 0x1001), VR::OB, private));
        o
    };
    let path = write(dir.path(), "rle", &extra(rle_slice(1, 1)), RLE);
    let expected = write(dir.path(), "plain", &extra(slice(1, 1, 1)), EXPLICIT);
    let expected = dicom_object::open_file(expected).unwrap();
    for object in transcode(&path, RLE).unwrap() {
        assert!(object.tags().eq(expected.tags()));
        for (a, b) in object.iter().zip(expected.iter()) {
            let tag = a.header().tag;
            if tag == tags::ANATOMIC_REGION_SEQUENCE {
                assert_eq!(a.items().unwrap().len(), 2);
                let meaning = |e: &DataElement<InMemDicomObject>| {
                    text(&e.items().unwrap()[1], tags::CODE_MEANING)
                };
                assert_eq!(
                    (meaning(a), meaning(b)),
                    ("Schädel".into(), "Schädel".into())
                );
            } else {
                assert_eq!(a.to_bytes().unwrap(), b.to_bytes().unwrap(), "{tag}");
            }
        }
        assert!(object.get(tags::LOSSY_IMAGE_COMPRESSION).is_none());
    }
}

#[test]
fn bytes_of_unknown_text_are_not_touched() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "rle", &rle_slice(1, 1), RLE);
    let mut bytes = std::fs::read(&path).unwrap();
    // Not valid in any character set of the program.
    let at = bytes.windows(4).position(|w| w == b"Test").unwrap();
    bytes[at..at + 4].copy_from_slice(b"\x1b$)C");
    std::fs::write(&path, bytes).unwrap();
    for to in [EXPLICIT, IMPLICIT] {
        let data = Decompress.transcode(&TranscodeRequest {
            path: path.clone(),
            from_transfer_syntax: RLE.into(),
            to_transfer_syntax: to.into(),
        });
        let data = data.unwrap();
        assert!(data.windows(5).any(|w| w == b"\x1b$)C^"));
    }
}

fn jpeg(bytes: &[u8], samples: u16, photometric: &str) -> InMemDicomObject {
    let us = |tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
    let mut o = slice(1, 1, 1);
    for (tag, v) in [
        (tags::ROWS, 16),
        (tags::COLUMNS, 16),
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
    ] {
        o.put(us(tag, v));
    }
    if samples > 1 {
        o.put(us(tags::PLANAR_CONFIGURATION, 1));
    }
    set(
        &mut o,
        tags::PHOTOMETRIC_INTERPRETATION,
        VR::CS,
        photometric,
    );
    let mut bytes = bytes.to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    compressed(o, vec![bytes])
}

#[test]
fn lossy_input_stays_marked_as_lossy() {
    let dir = tempfile::tempdir().unwrap();
    let baseline = uids::JPEG_BASELINE8_BIT;
    let mut gray = jpeg(include_bytes!("data/gray.jpg"), 1, "MONOCHROME2");
    set(&mut gray, tags::LOSSY_IMAGE_COMPRESSION, VR::CS, "01");
    set(
        &mut gray,
        tags::LOSSY_IMAGE_COMPRESSION_RATIO,
        VR::DS,
        "7.5",
    );
    let method = "ISO_10918_1";
    set(
        &mut gray,
        tags::LOSSY_IMAGE_COMPRESSION_METHOD,
        VR::CS,
        method,
    );
    let path = write(dir.path(), "gray", &gray, baseline);
    for object in transcode(&path, baseline).unwrap() {
        assert_eq!(text(&object, tags::LOSSY_IMAGE_COMPRESSION), "01");
        assert_eq!(text(&object, tags::LOSSY_IMAGE_COMPRESSION_RATIO), "7.5");
        assert_eq!(text(&object, tags::LOSSY_IMAGE_COMPRESSION_METHOD), method);
        let pixels = pixels(&object);
        assert_eq!(pixels.len(), 256);
        // The formula that the file was made with.
        for (i, v) in pixels.iter().enumerate() {
            let expected = (i % 16) * 9 + (i / 16) * 5;
            assert!(expected.abs_diff((*v).into()) <= 6, "{i}: {v}");
        }
    }
    // Colour, 4:2:2, and the file does not say that it is lossy.
    let colour = jpeg(include_bytes!("data/colour422.jpg"), 3, "YBR_FULL_422");
    let path = write(dir.path(), "colour", &colour, baseline);
    for object in transcode(&path, baseline).unwrap() {
        assert_eq!(text(&object, tags::LOSSY_IMAGE_COMPRESSION), "01");
        assert_eq!(text(&object, tags::PHOTOMETRIC_INTERPRETATION), "YBR_FULL");
        assert_eq!(text(&object, tags::PLANAR_CONFIGURATION), "0");
        let pixels = pixels(&object);
        assert_eq!(pixels.len(), 768);
        for (i, p) in pixels.chunks(3).enumerate() {
            let (y, cb, cr) = (
                f64::from(p[0]),
                f64::from(p[1]) - 128.,
                f64::from(p[2]) - 128.,
            );
            let found = [y + 1.402 * cr, y - 0.344 * cb - 0.714 * cr, y + 1.772 * cb];
            let expected = [(i % 16 * 15) as f64, (i / 16 * 15) as f64, 128.0];
            for (a, b) in found.iter().zip(expected) {
                assert!((a - b).abs() < 16.0, "{i}: {found:?}, not {expected:?}");
            }
        }
    }
}

#[test]
fn what_cannot_be_kept_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    // An overlay in bit 12 of the pixels.
    let us = |tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
    let mut overlay = rle_slice(1, 1);
    overlay.put(us(tags::BITS_STORED, 12));
    overlay.put(us(tags::HIGH_BIT, 11));
    let without = write(dir.path(), "without", &overlay, RLE);
    assert!(transcode(&without, RLE).is_some());
    for (element, v) in [(0x0010, 8), (0x0011, 8), (0x0100, 16), (0x0102, 12)] {
        overlay.put(us(Tag(0x6000, element), v));
    }
    set(&mut overlay, Tag(0x6000, 0x0040), VR::CS, "G");
    let origin = PrimitiveValue::I16([1, 1].as_slice().into());
    overlay.put(DataElement::new(Tag(0x6000, 0x0050), VR::SS, origin));
    let overlay = write(dir.path(), "overlay", &overlay, RLE);
    assert!(transcode(&overlay, RLE).is_none());

    let mut broken = rle_slice(1, 1);
    broken.remove_element(tags::ROWS);
    let broken = write(dir.path(), "broken", &broken, RLE);
    assert!(transcode(&broken, RLE).is_none());
    assert!(transcode(&dir.path().join("missing"), RLE).is_none());

    // The compressed icon goes, the image stays.
    let mut icon = rle_slice(1, 1);
    let inner = vec![rle_slice(1, 2)];
    let items = DicomValue::new_sequence(inner, dicom_core::Length::UNDEFINED);
    icon.put(DataElement::new(tags::ICON_IMAGE_SEQUENCE, VR::SQ, items));
    let icon = write(dir.path(), "icon", &icon, RLE);
    for object in transcode(&icon, RLE).unwrap() {
        assert!(object.get(tags::ICON_IMAGE_SEQUENCE).is_none());
        assert_eq!(pixels(&object), pixels(&slice(1, 1, 1)));
    }
}

#[test]
fn damaged_files_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let good = write(dir.path(), "good", &rle_slice(1, 1), RLE);
    let good = std::fs::read(good).unwrap();
    let path = dir.path().join("bad");
    let mut state = 0x9E37_79B9u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as usize
    };
    for n in 0..1500 {
        let mut bytes = good.clone();
        if n % 3 == 0 {
            bytes.truncate(next() % good.len());
        }
        for _ in 0..n % 4 {
            if bytes.len() > 200 {
                let at = 132 + next() % (bytes.len() - 132);
                bytes[at] = [0, 0xFF, 0x7F, next() as u8][next() % 4];
            }
        }
        std::fs::write(&path, bytes).unwrap();
        // Not `Decompress`, which would catch a panic.
        for implicit in [false, true] {
            let _ = crate::transcode::transcode(&path, RLE, implicit);
        }
    }
}

/// A node that takes uncompressed objects only.
#[test]
fn compressed_studies_reach_simple_nodes() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let sink = Sink::uncompressed_only();
    let mut undecodable = rle_slice(1, 3);
    let broken = PixelFragmentSequence::new_fragments(vec![vec![0u8; 64]]);
    undecodable.put(DataElement::new(tags::PIXEL_DATA, VR::OB, broken));
    let paths = [
        write(dir.path(), "1", &rle_slice(1, 1), RLE),
        write(dir.path(), "2", &rle_slice(1, 2), RLE),
        write(dir.path(), "3", &undecodable, RLE),
    ];
    let study = side.import(&paths);
    let node = side.node("sink", sink.port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    let done = side.finished(job);
    assert_eq!((done.counts.sent, done.counts.failed), (2, 1));
    assert_eq!(done.problem, Some(Reason::CannotTranscode));
    let received = files(sink.dir());
    assert_eq!(received.len(), 2);
    for path in received {
        let object = OpenFileOptions::new().open_file(path).unwrap();
        let n = text(&object, tags::INSTANCE_NUMBER).parse().unwrap();
        assert_eq!(pixels(&object), pixels(&slice(1, 1, n)));
    }
}

/// Every compressed file of the corpus, compared with the hashes of other
/// decoders where decoding is exact.
#[test]
fn corpus() {
    let Some(root) = std::env::var_os("VIEWER_CORPUS") else {
        eprintln!("SKIPPED: set VIEWER_CORPUS to the corpus folder to run this test");
        return;
    };
    let root = PathBuf::from(root);
    let manifest = std::fs::read(root.join("manifest.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (mut exact, mut lossy, mut refused) = (0, 0, Vec::new());
    for entry in manifest["files"].as_array().unwrap() {
        let name = entry["path"].as_str().unwrap();
        let from = entry["transfer_syntax"].as_str().unwrap_or_default();
        if !from.starts_with("1.2.840.10008.1.2.4.") && from != RLE {
            continue;
        }
        let path = root.join(name);
        let source = DicomFile::open(&path).unwrap();
        let Some(objects) = transcode(&path, from) else {
            let embedded = (0..source.frame_count())
                .filter_map(|f| source.decode_stored(f).ok())
                .any(|f| f.drops_overlay);
            refused.push(format!(
                "{name}{}",
                if embedded { " (overlay)" } else { "" }
            ));
            continue;
        };
        for (object, ts) in objects.iter().zip([EXPLICIT, IMPLICIT]) {
            let data = pixels(object);
            // Our own reader agrees with the new header.
            let copy = DicomFile::open(write(dir.path(), "copy", object, ts)).unwrap();
            assert_eq!(copy.frame_count(), source.frame_count(), "{name}");
            for frame in 0..source.frame_count() {
                let (a, b) = (source.decode_stored(frame), copy.decode_stored(frame));
                let (a, b) = (a.unwrap(), b.unwrap());
                assert!(a.data == b.data && a.image == b.image, "{name}");
            }
            if entry["pixels"]["hash_comparable"] == true {
                let count = source.frame_count() as usize * {
                    let image = copy.image().unwrap();
                    let size = image.samples_per_pixel * image.bits_allocated / 8;
                    image.pixels() as usize * size as usize
                };
                let hash = Sha256::digest(&data[..count]);
                let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(entry["pixels"]["sha256"], hash, "{name}");
                exact += 1;
            } else {
                lossy += 1;
            }
        }
    }
    // No preamble, which `viewer_net` refuses before it asks for transcoding.
    let names = [
        "JLSL_RGB_ILV0",
        "JLSL_RGB_ILV1",
        "JLSL_RGB_ILV2",
        "JLSN_RGB_ILV0",
    ];
    assert_eq!(refused, names.map(|n| format!("data/pydicom-data/{n}.dcm")));
    eprintln!("{exact} exact, {lossy} lossy");
}
