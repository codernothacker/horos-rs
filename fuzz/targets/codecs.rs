//! Compressed streams through `decode_frame`, in a file whose header always
//! makes sense. The input is five bytes for that header and then the stream.
#![no_main]

use viewer_dicom_core::DicomFile;
use viewer_fuzz::writer::{RLE, gray16};

const SYNTAXES: [&str; 14] = [
    RLE,
    "1.2.840.10008.1.2.4.50",
    "1.2.840.10008.1.2.4.51",
    "1.2.840.10008.1.2.4.57",
    "1.2.840.10008.1.2.4.70",
    "1.2.840.10008.1.2.4.80",
    "1.2.840.10008.1.2.4.81",
    "1.2.840.10008.1.2.4.90",
    "1.2.840.10008.1.2.4.91",
    "1.2.840.10008.1.2.4.201",
    "1.2.840.10008.1.2.4.202",
    "1.2.840.10008.1.2.4.203",
    "1.2.840.10008.1.2.1.98",
    "1.2.840.10008.1.2.4.70",
];
const COLOURS: [&str; 4] = ["RGB", "YBR_FULL_422", "YBR_RCT", "YBR_FULL"];

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&[syntax, layout, stored, rows, columns], stream)) = data.split_first_chunk() else {
        return;
    };
    let allocated = [8, 16, 32, 16][usize::from(layout & 3)];
    let stored = u16::from(stored) % allocated + 1;
    let colour = layout & 8 != 0;
    let mut set = gray16(
        u16::from(rows) + 1,
        u16::from(columns) + 1,
        stored,
        layout & 4 != 0,
    )
    .us(0x0028_0100, allocated);
    if colour {
        set = set
            .us(0x0028_0002, 3)
            .us(0x0028_0006, u16::from(layout >> 4 & 1))
            .text(0x0028_0004, "CS", COLOURS[usize::from(layout >> 5 & 3)]);
    }
    // Two frames, or one frame in two fragments.
    let mut stream = stream.to_vec();
    let syntax = SYNTAXES[usize::from(syntax) % SYNTAXES.len()];
    if syntax.starts_with("1.2.840.10008.1.2.4.8") && !viewer_fuzz::with_known() {
        // Finding 1: without a marker at the end CharLS does not stop.
        stream.resize(stream.len().next_multiple_of(2), 0);
        stream.extend([0xFF, 0xD9]);
    }
    let half = stream.len() / 2;
    let fragments = match layout >> 5 {
        7 => {
            set = set.text(0x0028_0008, "IS", "2");
            vec![stream.clone(), stream[half..].to_vec()]
        }
        6 => vec![stream[..half & !1].to_vec(), stream[half & !1..].to_vec()],
        _ => vec![stream],
    };
    let bytes = set
        .fragments(vec![], fragments)
        .file(syntax);
    let file = DicomFile::from_bytes(bytes).expect("the header makes sense");
    viewer_fuzz::use_file(&file);
});
