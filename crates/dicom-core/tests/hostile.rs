//! Files that lie, and damaged files.

mod common;
#[path = "common/hostile.rs"]
mod hostile;

use common::*;
use hostile::{Watch, each_case, enough, in_child, limited};
use viewer_dicom_core::{DicomError, DicomFile};

#[global_allocator]
static WATCH: Watch = Watch;

/// Touch everything a caller can reach. True when the file can be opened.
fn exercise(bytes: &[u8]) -> bool {
    let Ok(file) = DicomFile::from_bytes(bytes) else {
        return false;
    };
    for frame in [0, 1, file.frame_count().saturating_sub(1)] {
        let _ = file.frame_info(frame);
        let _ = file.overlays(frame);
        let _ = file.decode_frame(frame);
        let _ = file.decode_stored(frame);
    }
    let _ = file.us_regions();
    let _ = file.suv_factor();
    let _ = file.acquisition_time();
    true
}

#[test]
fn hostile_files() {
    in_child("hostile_files_child");
}

#[test]
#[ignore = "started by hostile_files"]
fn hostile_files_child() {
    // As the threads of the library have.
    let run = || {
        each_case(|name, bytes| {
            exercise(bytes);
            let refused = matches!(
                DicomFile::from_bytes(bytes),
                Err(DicomError::Malformed { .. })
            );
            // That value stays as it is, unread.
            let unread = name == "deep: UN of known sequences";
            let kind = name.split(':').next().unwrap();
            assert!(refused || unread || !["deep", "endless", "tiny"].contains(&kind));
        });
    };
    std::thread::spawn(run).join().unwrap();
}

/// As deep as is allowed, on a small stack.
#[test]
fn allowed_nesting() {
    let start = hostile::long(0x0040_A730, b"SQ", u32::MAX);
    let set = move |depth| {
        let nested = hostile::closed(&start, depth);
        hostile::file(EXPLICIT, &[hostile::identity(), nested].concat())
    };
    let run = move || {
        assert!(DicomFile::from_bytes(set(64)).is_ok());
        assert!(DicomFile::from_bytes(set(65)).is_err());
    };
    std::thread::spawn(run).join().unwrap();
}

#[test]
fn deflated_data_has_a_limit() {
    in_child("deflated_data_child");
}

#[test]
#[ignore = "started by deflated_data_has_a_limit"]
fn deflated_data_child() {
    // A large element behind what the parser reads: 200 MiB from 200 KB.
    let mut packed = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
    let mut write = |b: &[u8]| std::io::Write::write_all(&mut packed, b).unwrap();
    let set = gray16(1024, 1024, 16, false).text(0x0028_0008, "IS", "100");
    let head = set.clone().file(EXPLICIT);
    let meta = DataSet::default().file(EXPLICIT).len();
    write(&head[meta..]);
    write(&hostile::long(0x7FE0_0010, b"OW", 200 << 20));
    for _ in 0..200 {
        write(&[7; 1 << 20]);
    }
    let file = hostile::file(DEFLATED, &packed.finish().unwrap());
    assert!(file.len() < 1 << 20);
    // One allocation of the exact size, and no copy of it at any time.
    let opened = limited("200 MiB", (200 << 20) + 4096, || {
        DicomFile::from_bytes(file).unwrap()
    });
    let frame = opened.decode_stored(99).unwrap();
    assert!(frame.data.iter().all(|b| *b == 7));

    // 1 GiB and more.
    let bomb = {
        let mut out =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let zeros = vec![0; 1 << 20];
        for _ in 0..=1024 {
            std::io::Write::write_all(&mut out, &zeros).unwrap();
        }
        out.finish().unwrap()
    };
    let file = hostile::file(DEFLATED, &bomb);
    let compressed = bomb.len() as u64;
    let error = limited("bomb", 4 << 20, || DicomFile::from_bytes(file).err());
    let limit = viewer_dicom_core::bounded::inflated_limit(compressed);
    assert_eq!(limit, 1 << 28);
    let is_limit = matches!(error, Some(DicomError::TooLarge { limit: l, .. }) if l == limit);
    assert!(is_limit, "{error:?}");
    let same = limited("bomb in memory", 4 << 20, || {
        viewer_dicom_core::bounded::inflate(&bomb[..]).is_err()
    });
    assert!(same);
}

/// CharLS read on without end behind such data, 9 s for each frame.
#[test]
fn jpeg_ls_without_an_end() {
    let start = std::time::Instant::now();
    // Found by fuzzing: 16 x 16 RGB, 16 bits. The first five bytes describe the
    // header for the fuzzer.
    let found = &include_bytes!("charls-endless.bin")[5..];
    let set = color8(16, 16, "RGB", 0).fragments(vec![], vec![found.to_vec()]);
    let set = set
        .us(0x0028_0100, 16)
        .us(0x0028_0101, 16)
        .us(0x0028_0102, 15);
    let e = DicomFile::from_bytes(set.file(JPEG_LS)).unwrap();
    let e = e.decode_frame(0).map(|_| ()).unwrap_err();
    assert!(matches!(e, DicomError::Codec { .. }), "{e}");

    let values = ramp(64, 64, 4095);
    let info = charls::FrameInfo {
        width: 64,
        height: 64,
        bits_per_sample: 12,
        component_count: 1,
    };
    let good = charls::CharLS::default()
        .encode(info, 0, &le_bytes(&values))
        .unwrap();
    let decode = |stream: &[u8]| {
        let set = gray16(64, 64, 12, false).fragments(vec![], vec![stream.to_vec()]);
        DicomFile::from_bytes(set.file(JPEG_LS))
            .unwrap()
            .decode_stored(0)
    };
    assert_eq!(decode(&good).unwrap().data, le_bytes(&values));
    for n in 0..good.len() {
        // Right to the last value, or refused. The last bytes are the end
        // marker and bits that only fill up.
        match decode(&good[..n]) {
            Ok(frame) => {
                assert!(n + 4 > good.len(), "{n}");
                assert_eq!(frame.data, le_bytes(&values), "{n}");
            }
            Err(e) => assert!(matches!(e, DicomError::Codec { .. }), "{n} {e}"),
        }
    }
    let took = start.elapsed();
    assert!(took < std::time::Duration::from_secs(60), "{took:?}");
}

#[test]
fn damaged_files() {
    in_child("damaged_files_child");
}

fn generated() -> Vec<Vec<u8>> {
    let values = ramp(16, 16, 4095);
    let colour: Vec<u16> = values.iter().flat_map(|v| [*v, 4095 - v, 900]).collect();
    let one = |stream: Vec<u8>| gray16(16, 16, 12, false).fragments(vec![0], vec![stream]);
    let half = |shift: u32| {
        values
            .iter()
            .map(|v| (v >> shift) as u8)
            .collect::<Vec<_>>()
    };
    let native = || gray16(16, 16, 12, false).put(0x7FE0_0010, "OW", words(&values));
    let item = DataSet::default().text(0x0008_0100, "SH", "T-1");
    let nested = DataSet::default().seq(0x0040_A730, vec![item; 3]);
    let nested = native().seq(0x0040_A730, vec![nested; 2]);
    vec![
        nested.file(EXPLICIT),
        nested.file(IMPLICIT),
        nested.file(BIG_ENDIAN),
        nested.file(DEFLATED),
        one(rle_frame(&[half(8), half(0)])).file(RLE),
        one(jpeg(&values, 16, 1, 12, JpegKind::Lossy(90))).file(JPEG_EXTENDED),
        one(jpeg(&values, 16, 1, 12, JpegKind::Lossless(1))).file(JPEG_LOSSLESS),
        one(jpeg(&colour, 16, 3, 12, JpegKind::Lossy(90)))
            .us(0x0028_0002, 3)
            .text(0x0028_0004, "CS", "YBR_FULL_422")
            .file(JPEG_EXTENDED),
    ]
}

#[test]
#[ignore = "started by damaged_files"]
fn damaged_files_child() {
    let mut files = generated();
    files.extend(hostile::corpus(200_000));
    let mut opened = 0;
    hostile::mutations(&files, 40_000, |n, bytes| {
        let mut limit = enough(bytes.len());
        if let Ok(image) = DicomFile::from_bytes(bytes).and_then(|f| f.image()) {
            // Compressed frames can be larger than the file, up to 2^28
            // samples, which take 4 bytes each.
            let samples = image.pixels() * u64::from(image.samples_per_pixel);
            limit += 4 * samples.min(1 << 28) as usize;
        }
        opened += usize::from(limited(&n.to_string(), limit, || exercise(bytes)));
    });
    println!("{opened} of them could be opened");
}
