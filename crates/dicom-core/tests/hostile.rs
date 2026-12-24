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
    let bomb = {
        let mut out =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let zeros = vec![0; 1 << 20];
        for _ in 0..=1024 {
            std::io::Write::write_all(&mut out, &zeros).unwrap();
        }
        out.finish().unwrap()
    };
    let file = hostile::file("1.2.840.10008.1.2.1.99", &bomb);
    assert!(matches!(
        DicomFile::from_bytes(file),
        Err(DicomError::TooLarge { .. })
    ));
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
