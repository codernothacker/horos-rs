//! Writes the files that the fuzz targets start from: `seeds FOLDER`. All of
//! them are made up here.

use std::path::{Path, PathBuf};

use dicom_core::VR;
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use viewer_fuzz::writer::*;
use viewer_roi_store::RoiEntry;

#[path = "../../crates/roi-store/tests/common/mod.rs"]
mod rois;

const PIXELS: u32 = 0x7FE0_0010;
const CT: &str = "1.2.840.10008.5.1.4.1.1.2";
/// Of the target `deid`.
const NAME: &str = "Qzwxnamek^Qzwxnamek";
const ID: &str = "Qzwxident";

struct Out {
    folder: PathBuf,
    count: usize,
}

impl Out {
    fn put(&mut self, target: &str, bytes: &[u8]) {
        let folder = self.folder.join(target);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("seed-{:03}", self.count)), bytes).unwrap();
        self.count += 1;
    }

    /// With a first byte that the target takes as a choice.
    fn choice(&mut self, target: &str, choice: u8, bytes: &[u8]) {
        self.put(target, &[&[choice], bytes].concat());
    }

    /// Every target that reads whole files.
    fn file(&mut self, bytes: &[u8]) {
        for target in ["dicom_file", "transcode", "library_import"] {
            self.put(target, bytes);
        }
        self.choice("deid", 0x3C | (self.count % 3) as u8, bytes);
    }
}

fn main() {
    let folder = std::env::args_os().nth(1).expect("the folder is missing");
    let mut out = Out {
        folder: Path::new(&folder).to_owned(),
        count: 0,
    };
    images(&mut out);
    attributes(&mut out);
    documents(&mut out);
    network(&mut out);
    rois(&mut out);
    dicomdir(&mut out);
    settings(&mut out);
    films(&mut out);
    web(&mut out);
    albums(&mut out);
    nodes(&mut out);
    roi_xml(&mut out);
    fetched(&mut out);
    plugins(&mut out);
    other_formats(&mut out);
    out.choice(
        "deid",
        0x80,
        b"viewer-deid mapping 1. IDENTIFYING DATA: links copies to patients.\nuid\t312e32\t2.25.77\npatient\t4142\tDEID-ABCDEFGHJK\t-12\n",
    );
    println!("{} files", out.count);
}

/// The films of `crates/video/films`, in all containers that there are.
fn films(out: &mut Out) {
    let ts: [(u8, &[u8]); 3] = [
        (0, include_bytes!("../../crates/video/films/h264_25.ts")),
        (1, include_bytes!("../../crates/video/films/hevc_25.ts")),
        (2, include_bytes!("../../crates/video/films/mpeg2_25.ts")),
    ];
    let mp4 = include_bytes!("../../crates/video/films/h264_25.mp4");
    let ps = include_bytes!("../../crates/video/films/mpeg2_29.mpg");
    out.choice("video_ps", 2, ps);
    out.choice("video_ps", 6, &ps[..ps.len() / 3]);
    for (codec, film) in ts {
        let bare = without_packets(film);
        for (target, film) in [("video_ts", film), ("video_bare", &bare)] {
            out.choice(target, codec, film);
            // Short ones are changed more often in the same time.
            out.choice(target, codec | 4, &film[..film.len() / 8]);
        }
        out.file(&film_file(&film[..film.len() / 4]));
    }
    // With a time in front of each packet.
    let long = ts[0].1.chunks(188).flat_map(|p| [&[0; 4], p].concat());
    out.choice("video_ts", 0, &long.collect::<Vec<u8>>());
    out.file(&film_file(mp4));
}

fn film_file(stream: &[u8]) -> Vec<u8> {
    let mut stream = stream.to_vec();
    stream.resize(stream.len().next_multiple_of(2), 0);
    identity(color8(90, 160, "YBR_PARTIAL_420", 0), 90)
        .text(0x0028_0008, "IS", "60")
        .fragments(vec![], vec![stream])
        .file("1.2.840.10008.1.2.4.102")
}

/// What the packets of the video hold, one after the other.
fn without_packets(ts: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // The film has the packets of the video under one number, which is the most frequent.
    let number = |p: &[u8]| [p[1] & 0x1F, p[2]];
    let count = |n| ts.chunks(188).filter(|p| number(p) == n).count();
    let video = ts.chunks(188).map(number).max_by_key(|n| count(*n));
    for packet in ts.chunks(188).filter(|p| Some(number(p)) == video) {
        let mut at = 4;
        if packet[3] & 0x20 != 0 {
            at += 1 + usize::from(packet[4]);
        }
        if packet[3] & 0x10 == 0 {
            continue;
        }
        if packet[1] & 0x40 != 0 {
            at += 9 + usize::from(packet[at + 8]);
        }
        out.extend_from_slice(&packet[at..]);
    }
    out
}

fn identity(set: DataSet, instance: u32) -> DataSet {
    set.text(0x0008_0016, "UI", CT)
        .text(0x0008_0018, "UI", &format!("1.2.3.4.{instance}"))
        .text(0x0008_0020, "DA", "20240301")
        .text(0x0008_0060, "CS", "CT")
        .text(0x0010_0010, "PN", NAME)
        .text(0x0010_0020, "LO", ID)
        .text(0x0020_000D, "UI", "1.2.3")
        .text(0x0020_000E, "UI", "1.2.3.5")
}

fn colour_values() -> Vec<u16> {
    (0..16 * 16 * 3).map(|i| (i * 7 % 256) as u16).collect()
}

/// Encoded images: number of the syntax in `codecs`, syntax, header and stream.
fn streams() -> Vec<(u8, &'static str, DataSet, Vec<u8>)> {
    let mut out = Vec::new();
    let values = ramp(16, 16, 4095);
    let gray = || gray16(16, 16, 12, false);
    let low: Vec<u8> = values.iter().map(|v| *v as u8).collect();
    let high: Vec<u8> = values.iter().map(|v| (v >> 8) as u8).collect();
    out.push((0, RLE, gray(), rle_frame(&[high, low.clone()])));
    out.push((
        0,
        RLE,
        color8(16, 16, "RGB", 0),
        rle_frame(&[low.clone(), vec![3; 256], low]),
    ));
    let rgb = colour_values();
    for quality in [30, 95] {
        let stream = jpeg(&rgb, 16, 3, 8, JpegKind::Lossy(quality));
        out.push((1, JPEG_BASELINE, color8(16, 16, "YBR_FULL_422", 0), stream));
        let stream = jpeg(&values, 16, 1, 12, JpegKind::Lossy(quality));
        out.push((2, JPEG_EXTENDED, gray(), stream));
    }
    for predictor in [1, 4, 7] {
        for bits in [8, 12, 16] {
            let values = ramp(16, 16, ((1u32 << bits) - 1) as u16);
            let stream = jpeg(&values, 16, 1, bits, JpegKind::Lossless(predictor));
            out.push((4, JPEG_LOSSLESS, gray16(16, 16, bits as u16, false), stream));
        }
    }
    let ls = |bits_per_sample, component_count| charls::FrameInfo {
        width: 16,
        height: 16,
        bits_per_sample,
        component_count,
    };
    for near in [0, 3] {
        let stream = charls::CharLS::default()
            .encode(ls(12, 1), near, &le_bytes(&values))
            .unwrap();
        out.push((5, JPEG_LS, gray(), stream));
        for mode in [
            charls::InterleaveMode::None,
            charls::InterleaveMode::Line,
            charls::InterleaveMode::Sample,
        ] {
            let mut encoder = charls::CharLS::default();
            encoder.set_interleave_mode(mode).unwrap();
            let bytes: Vec<u8> = rgb.iter().map(|v| *v as u8).collect();
            let stream = encoder.encode(ls(8, 3), near, &bytes).unwrap();
            out.push((5, JPEG_LS, color8(16, 16, "RGB", 0), stream));
        }
    }
    let plane = |c: usize| -> Vec<i32> {
        rgb.iter()
            .skip(c)
            .step_by(3)
            .map(|v| i32::from(*v))
            .collect()
    };
    let one: Vec<i32> = values.iter().map(|v| i32::from(*v)).collect();
    out.push((7, JPEG_2000, gray(), jpeg_2000(&[one], 12)));
    let stream = jpeg_2000(&[plane(0), plane(1), plane(2)], 8);
    out.push((7, JPEG_2000, color8(16, 16, "YBR_RCT", 0), stream));
    out
}

fn jpeg_2000(planes: &[Vec<i32>], bits: u32) -> Vec<u8> {
    let mut core = openjp2::CoreImage::new();
    (core.x1, core.y1) = (16, 16);
    assert!(core.alloc_comps(planes.len() as u32));
    for (component, plane) in core.comps_mut().unwrap().iter_mut().zip(planes) {
        (component.dx, component.dy, component.prec) = (1, 1, bits);
        component.set_dims(16, 16);
        component.data = plane.clone();
    }
    let parameters = openjp2::EncodeParameters::new().num_resolutions(3);
    openjp2::Image::from_core_image(core)
        .encode(parameters)
        .unwrap()
}

fn images(out: &mut Out) {
    for (n, (number, syntax, set, stream)) in streams().into_iter().enumerate() {
        let colour = set.0.iter().any(|e| e.0 == 0x0028_0006);
        let bits = set
            .0
            .iter()
            .find(|e| e.0 == 0x0028_0101)
            .map(|e| match &e.2 {
                Value::U16(v) => v[0] as u8,
                _ => 8,
            });
        let layout = if colour { 8 } else { 1 };
        let head = [number, layout, bits.unwrap() - 1, 15, 15];
        out.put("codecs", &[&head, &stream[..]].concat());
        let file = identity(set, n as u32)
            .fragments(vec![0], vec![stream])
            .file(syntax);
        out.file(&file);
    }
    let values = words(&ramp(8, 8, 4095));
    for (n, syntax) in [IMPLICIT, EXPLICIT, BIG_ENDIAN, DEFLATED]
        .into_iter()
        .enumerate()
    {
        let set = identity(
            plane(gray16(8, 8, 12, false), "1\\2\\3", AXIAL, "0.5\\0.75"),
            100 + n as u32,
        )
        .put(PIXELS, "OW", values.clone());
        let bytes = set.file(syntax);
        out.file(&bytes);
        // The data set alone.
        let mut body = bytes[132..].to_vec();
        body.drain(..8 + syntax.len().next_multiple_of(2));
        out.choice("bounded", [0, 1, 2, 3][n], &body);
        if n < 3 {
            out.choice("net_server", 0x80, &body);
        }
        let choice = [Some(0b0111), Some(0b0011), None, Some(0b1011)][n];
        if let Some(choice) = choice {
            let set = set.text(0x0008_0018, "UI", "1.2.3.4").file(syntax);
            let body = &set[132 + 8 + syntax.len().next_multiple_of(2)..];
            out.choice("net_server", choice, body);
        }
    }
    let frames =
        gray16(2, 2, 16, false)
            .text(0x0028_0008, "IS", "3")
            .put(PIXELS, "OW", words(&[5; 12]));
    out.file(&identity(frames, 200).file(EXPLICIT));
}

fn attributes(out: &mut Out) {
    let ds = DataSet::default;
    let table = |first: u16| {
        (0..3u32).fold(ds(), |set, i| {
            set.put(0x0028_1101 + i, "US", words(&[3, first, 16])).put(
                0x0028_1201 + i,
                "OW",
                words(&[2560, 5120, 7680]),
            )
        })
    };
    let lut = |a: u16, b: u16| {
        ds().put(0x0028_3002, "US", words(&[4, a, b]))
            .text(0x0028_3003, "LO", "BY HAND")
            .put(0x0028_3006, "OW", words(&[1, 200, 3000, 4000]))
    };
    let overlay = ds()
        .us(0x6002_0010, 2)
        .us(0x6002_0011, 5)
        .text(0x6002_0040, "CS", "G")
        .put(0x6002_0050, "SS", words(&[3, 0xFFFF]))
        .us(0x6002_0100, 1)
        .us(0x6002_0102, 0)
        .text(0x6002_1500, "LO", "a label")
        .put(0x6002_3000, "OW", words(&[0x211]));
    let shutter = overlay
        .clone()
        .text(0x0018_1600, "CS", "RECTANGULAR\\CIRCULAR\\POLYGONAL\\BITMAP")
        .text(0x0018_1602, "IS", "2")
        .text(0x0018_1604, "IS", "7")
        .text(0x0018_1606, "IS", "1")
        .text(0x0018_1608, "IS", "6")
        .text(0x0018_1610, "IS", "4\\4")
        .text(0x0018_1612, "IS", "3")
        .text(0x0018_1620, "IS", "1\\1\\8\\4\\1\\8")
        .us(0x0018_1622, 0x8000)
        .us(0x0018_1623, 0x6002);
    let embedded = ds()
        .us(0x6000_0010, 8)
        .us(0x6000_0011, 8)
        .us(0x6000_0100, 16)
        .us(0x6000_0102, 12);
    let several = ds()
        .us(0x6000_0010, 1)
        .us(0x6000_0011, 1)
        .text(0x6000_0015, "IS", "2")
        .us(0x6000_0051, 2)
        .put(0x6000_3000, "OW", words(&[2]));
    let drug = ds()
        .text(0x0018_1072, "TM", "231000")
        .text(0x0018_1074, "DS", "370000000")
        .text(0x0018_1075, "DS", "6600");
    let pet = ds()
        .text(0x0008_0021, "DA", "20240301")
        .text(0x0008_0022, "DA", "20240301")
        .text(0x0008_0031, "TM", "010000")
        .text(0x0008_0032, "TM", "010500.25")
        .text(0x0010_1030, "DS", "70")
        .text(0x0054_1001, "CS", "BQML")
        .text(0x0054_1102, "CS", "START")
        .seq(0x0054_0016, vec![drug]);
    let region = ds()
        .us(0x0018_6012, 1)
        .us(0x0018_6014, 1)
        .put(0x0018_6016, "UL", words(&[0, 0]))
        .put(0x0018_6018, "UL", words(&[1, 0]))
        .put(0x0018_601A, "UL", words(&[1, 0]))
        .put(0x0018_601C, "UL", words(&[7, 0]))
        .put(0x0018_601E, "UL", words(&[7, 0]))
        .us(0x0018_6024, 3)
        .us(0x0018_6026, 3)
        .put(0x0018_602C, "FD", words(&[0, 0, 0, 0x3FB0]))
        .put(0x0018_602E, "FD", words(&[0, 0, 0, 0x3FB0]));
    let group = |sequence, item| ds().seq(sequence, vec![item]);
    let shared = group(0x0020_9116, ds().text(0x0020_0037, "DS", AXIAL));
    let frame = |z: &str| {
        group(0x0020_9113, ds().text(0x0020_0032, "DS", z)).seq(
            0x0028_9145,
            vec![
                ds().text(0x0028_1052, "DS", "1")
                    .text(0x0028_1053, "DS", "2"),
            ],
        )
    };
    let enhanced = ds()
        .seq(0x5200_9229, vec![shared])
        .seq(0x5200_9230, vec![frame("0\\0\\4"), frame("0\\0\\2")]);
    let window = ds()
        .text(0x0028_1050, "DS", "40\\80")
        .text(0x0028_1051, "DS", "400\\80")
        .text(0x0028_1056, "CS", "SIGMOID")
        .text(0x0028_1052, "DS", "-1024")
        .text(0x0028_1053, "DS", "1.5")
        .text(0x0020_0032, "DS", "1\\2\\3")
        .text(0x0020_0037, "DS", AXIAL)
        .text(0x0028_0030, "DS", "0.5\\0.75")
        .text(0x0018_1164, "DS", "0.1\\0.1");
    let mut kanji = b"\x1b$B;3ED\x1b(B^A".to_vec();
    kanji.push(b' ');
    let text = ds()
        .put(0x0010_0010, "PN", Value::Bytes(kanji))
        .text(0x0008_103E, "LO", "words")
        .text(0x0010_4000, "LT", "more words");
    for (choice, set) in [
        (2, table(0)),
        (2, table(0xFFFF)),
        (0, group(0x0028_3000, lut(0, 16))),
        (1, group(0x0028_3010, lut(0xFFFE, 12))),
        (0, overlay),
        (0, shutter),
        (0, embedded),
        (4, several),
        (1, pet),
        (3, group(0x0018_6011, region)),
        (4, enhanced),
        (0, window),
        (5, text),
    ] {
        let file = set.file(EXPLICIT);
        // Without preamble, "DICM" and the transfer syntax.
        out.choice("attributes", choice, &file[132 + 8 + 20..]);
    }
}

/// A report with headings in each other, a measurement, a code and an image.
fn documents(out: &mut Out) {
    let code = |meaning: &str| {
        vec![
            DataSet::default()
                .text(0x0008_0100, "SH", "1")
                .text(0x0008_0102, "SH", "99TEST")
                .text(0x0008_0104, "LO", meaning),
        ]
    };
    let item = |kind: &str, name: &str| {
        DataSet::default()
            .text(0x0040_A010, "CS", "CONTAINS")
            .text(0x0040_A040, "CS", kind)
            .seq(0x0040_A043, code(name))
    };
    let measured = DataSet::default()
        .seq(0x0040_08EA, code("mm"))
        .text(0x0040_A30A, "DS", "12.5");
    let image = DataSet::default()
        .text(0x0008_1150, "UI", "1.2.840.10008.5.1.4.1.1.2")
        .text(0x0008_1155, "UI", "2.25.7")
        .text(0x0008_1160, "IS", "2\\5");
    let items = vec![
        item("TEXT", "Finding").text(0x0040_A160, "UT", "Two\r\nlines"),
        item("NUM", "Diameter").seq(0x0040_A300, vec![measured]),
        item("CODE", "Side").seq(0x0040_A168, code("Left")),
        item("IMAGE", "Source").seq(0x0008_1199, vec![image]),
    ];
    let inner = item("CONTAINER", "Findings").seq(0x0040_A730, items);
    for set in [
        DataSet::default()
            .text(0x0040_A493, "CS", "VERIFIED")
            .seq(0x0040_A730, vec![inner.clone(), inner.clone()]),
        DataSet::default().seq(0x0040_A730, vec![item("CONTAINER", "A").seq(0x0040_A730, vec![inner])]),
    ] {
        let file = set.file(EXPLICIT);
        out.put("documents", &file[132 + 8 + 20..]);
    }
}

/// A command in the encoding of PS3.7, by element and value.
fn command(elements: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (element, value) in elements {
        out.extend([0, 0]);
        out.extend(element.to_le_bytes());
        out.extend((value.len() as u32).to_le_bytes());
        out.extend(*value);
    }
    out
}

/// In the form of the framed inputs of the network targets.
fn framed(parts: &[(u8, u8, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (context, flags, data) in parts {
        assert!(data.len() < 256);
        out.extend([context << 2 | flags, data.len() as u8]);
        out.extend(*data);
    }
    out
}

fn network(out: &mut Out) {
    let find = b"1.2.840.10008.5.1.4.1.2.2.1\0";
    let echo = b"1.2.840.10008.1.1\0";
    let one = [1, 0];
    let (none, some) = ([1, 1], [0, 0]);
    // Requests to us.
    let ask = command(&[
        (2, echo),
        (0x100, &[0x30, 0]),
        (0x110, &one),
        (0x800, &none),
    ]);
    let store = command(&[
        (2, b"1.2.840.10008.5.1.4.1.1.2\0"),
        (0x100, &one),
        (0x110, &one),
        (0x700, &some),
        (0x800, &some),
        (0x1000, b"1.2.3.4\0"),
    ]);
    let small = DataSet::default()
        .text(0x0008_0016, "UI", CT)
        .text(0x0008_0018, "UI", "1.2.3.4")
        .file(EXPLICIT)[160..]
        .to_vec();
    out.choice("net_server", 0x80, &ask);
    out.choice("net_server", 2, &framed(&[(1, 3, &ask)]));
    out.choice("net_server", 2, &framed(&[(3, 3, &store), (3, 2, &small)]));
    out.choice(
        "net_server",
        2,
        &framed(&[
            (3, 1, &store[..20]),
            (3, 3, &store[20..]),
            (3, 0, &small[..9]),
            (3, 2, &small[9..]),
        ]),
    );
    // Searches and retrieves of a node, at several levels.
    let level = |name: &str| DataSet::default().text(0x0008_0052, "CS", name);
    let study = level("STUDY")
        .text(0x0008_0020, "DA", "20240101-20241231")
        .text(0x0010_0010, "PN", "MADE*")
        .text(0x0010_0020, "LO", "ID1");
    let image = level("IMAGE")
        .text(0x0008_0018, "UI", "1.2.3\\1.2.4")
        .text(0x0010_0020, "LO", "ID1")
        .text(0x0020_000D, "UI", "1.2")
        .text(0x0020_000E, "UI", "1.3");
    for (n, set) in [study, image].into_iter().enumerate() {
        let file = set.file(IMPLICIT);
        // Behind the header, which only has the transfer syntax.
        let set = &file[132 + 8 + IMPLICIT.len().next_multiple_of(2)..];
        for kind in [0, 2, 3, 5, 18, 0x80, 0x81] {
            out.choice("net_answers", kind + 8 * n as u8, set);
        }
    }

    // A whole association request, by hand.
    let item =
        |kind: u8, body: &[u8]| [&[kind, 0], &(body.len() as u16).to_be_bytes()[..], body].concat();
    let context = [
        &[1, 0, 0, 0][..],
        &item(0x30, &echo[..17]),
        &item(0x40, IMPLICIT.as_bytes()),
    ]
    .concat();
    let user = [
        item(0x51, &[0, 0, 0x40, 0]),
        item(0x52, b"1.2.3"),
        item(0x54, &[&[0, 5][..], b"1.2.3", &[1, 1]].concat()),
        item(0x55, b"SOMEONE"),
        item(0x58, &[&[1, 0, 0, 4][..], b"user", &[0, 0]].concat()),
    ]
    .concat();
    let body = [
        &[0, 1, 0, 0][..],
        b"OURS            PEER            ",
        &[0; 32],
        &item(0x10, b"1.2.840.10008.3.1.1.1"),
        &item(0x20, &context),
        &item(0x50, &user),
    ]
    .concat();
    let request = [&[1, 0][..], &(body.len() as u32).to_be_bytes(), &body].concat();
    out.choice("net_server", 0, &request);
    out.choice("net_server", 1, &[7, 0, 0, 0, 0, 4, 0, 0, 2, 1]);

    // Answers to us: operation, form, data.
    let mut answer = |operation: u8, kind: u8, data: &[u8]| {
        out.put("net_client", &[&[operation, kind], data].concat());
    };
    let response = |class: &[u8], field: u16, status: u16, data: &[u8]| {
        command(&[
            (2, class),
            (0x100, &(field | 0x8000).to_le_bytes()),
            (0x120, &one),
            (0x800, data),
            (0x900, &status.to_le_bytes()),
            (0x1020, &one),
            (0x1021, &one),
            (0x1022, &some),
            (0x1023, &some),
        ])
    };
    answer(0, 2, &framed(&[(1, 3, &response(echo, 0x30, 0, &none))]));
    let hit = DataSet::default()
        .text(0x0008_0005, "CS", "ISO_IR 192")
        .text(0x0010_0010, "PN", NAME)
        .text(0x0020_000D, "UI", "1.2.3")
        .file(EXPLICIT)[160..]
        .to_vec();
    let pending = response(find, 0x20, 0xFF00, &some);
    let done = response(find, 0x20, 0, &none);
    answer(
        1,
        2,
        &framed(&[
            (1, 3, &pending),
            (1, 2, &hit),
            (1, 3, &pending),
            (1, 2, &hit),
            (1, 3, &done),
        ]),
    );
    let failed = DataSet::default()
        .text(0x0008_0058, "UI", "1.2.3\\1.2.4")
        .file(EXPLICIT)[160..]
        .to_vec();
    let class = b"1.2.840.10008.5.1.4.1.2.2.2\0";
    let warning = response(class, 0x21, 0xB000, &some);
    let progress = response(class, 0x21, 0xFF00, &none);
    answer(
        2,
        2,
        &framed(&[(1, 3, &progress), (1, 3, &warning), (1, 2, &failed)]),
    );
    let class = b"1.2.840.10008.5.1.4.1.2.2.3\0";
    let end = response(class, 0x10, 0, &none);
    // The second context is implicit.
    let implicit = DataSet::default()
        .text(0x0008_0016, "UI", CT)
        .text(0x0008_0018, "UI", "1.2.3.4")
        .file(IMPLICIT)[158..]
        .to_vec();
    answer(
        3,
        2,
        &framed(&[(3, 3, &store), (3, 2, &implicit), (1, 3, &end)]),
    );
    let kept = response(b"1.2.840.10008.5.1.4.1.1.2\0", 1, 0, &none);
    answer(4, 2, &framed(&[(1, 3, &kept)]));
    answer(0, 0, &[3, 0, 0, 0, 0, 4, 0, 1, 1, 1]);
    answer(0, 1, &[7, 0, 0, 0, 0, 4, 0, 0, 2, 1]);
    let reply = [&[2, 0][..], &request[2..]].concat();
    answer(0, 0, &reply);
}

fn rois(out: &mut Out) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates");
    let pair =
        |file: &[u8], other: &[u8]| [&(file.len() as u16).to_le_bytes(), file, other].concat();
    let mut archives = Vec::new();
    for entry in fixtures.join("roi/tests/fixtures").read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "bin") {
            archives.push(path);
        }
    }
    archives.sort();
    for path in archives {
        let archive = std::fs::read(path).unwrap();
        out.put("roi_archive", &archive);
        for tag in [tags::ENCAPSULATED_DOCUMENT, dicom_core::Tag(0x0071, 0x0011)] {
            out.put("roi_read", &pair(&horos_file(&archive, tag), &[]));
        }
    }
    for name in ["foreign_sr.dcm", "foreign_seg.dcm"] {
        let bytes = std::fs::read(fixtures.join("roi-store/tests/fixtures").join(name)).unwrap();
        out.put("roi_read", &pair(&bytes, &[]));
    }
    let structures = fixtures.join("roi-store/tests/fixtures/structures.dcm");
    out.put("structures", &std::fs::read(structures).unwrap());
    let mut random = rois::Random(21);
    let image = rois::ct(1, 24, 16);
    for i in 0..12 {
        let one = vec![RoiEntry::from(random.roi(i, (24, 16), 1.0))];
        let saved = rois::save(&rois::set(vec![(&image, 0, one)]));
        let mask = saved.segmentations.first().map_or(&[][..], |s| &s.bytes);
        out.put("roi_read", &pair(&saved.report.bytes, mask));
        if !mask.is_empty() {
            out.put("roi_read", &pair(mask, &[]));
            out.choice("deid", 0x3C, mask);
        }
        out.choice("deid", 0x3C, &saved.report.bytes);
        out.put("library_import", &saved.report.bytes);
    }
}

/// As Horos wraps an archive.
fn horos_file(archive: &[u8], tag: dicom_core::Tag) -> Vec<u8> {
    use rois::{put, put_items};
    let mut o = InMemDicomObject::new_empty();
    let class = "1.2.840.10008.5.1.4.1.1.88.11";
    put(&mut o, tags::SOP_CLASS_UID, VR::UI, class);
    put(&mut o, tags::SOP_INSTANCE_UID, VR::UI, "2.25.5");
    put(&mut o, tags::MODALITY, VR::CS, "SR");
    put(&mut o, tags::SERIES_DESCRIPTION, VR::LO, "OsiriX ROI SR");
    put(&mut o, tags::STUDY_INSTANCE_UID, VR::UI, "2.25.3");
    put(&mut o, tags::SERIES_INSTANCE_UID, VR::UI, "2.25.4");
    put(&mut o, tags::INSTANCE_NUMBER, VR::IS, "0");
    let mut target = InMemDicomObject::new_empty();
    put(&mut target, tags::REFERENCED_SOP_CLASS_UID, VR::UI, CT);
    put(
        &mut target,
        tags::REFERENCED_SOP_INSTANCE_UID,
        VR::UI,
        "2.25.77.3",
    );
    let mut name = InMemDicomObject::new_empty();
    put(&mut name, tags::CODE_VALUE, VR::SH, "IHE.10");
    put(&mut name, tags::CODING_SCHEME_DESIGNATOR, VR::SH, "99HUG");
    let mut image = InMemDicomObject::new_empty();
    put_items(&mut image, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![name]);
    put_items(&mut image, tags::REFERENCED_SOP_SEQUENCE, vec![target]);
    put_items(&mut o, tags::CONTENT_SEQUENCE, vec![image]);
    let mut bytes = archive.to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    put(&mut o, tag, VR::OB, dicom_core::PrimitiveValue::from(bytes));
    rois::encode(o, class, "2.25.5")
}

/// A DICOMDIR with one patient, study, series and image, and one whose records
/// refer to themselves. The offsets do not have to be right to start with.
fn dicomdir(out: &mut Out) {
    let ds = DataSet::default;
    let long = |n: u32| words(&[n as u16, (n >> 16) as u16]);
    let record = |kind: &str, next: u32, lower: u32| {
        ds().put(0x0004_1400, "UL", long(next))
            .us(0x0004_1410, 0xFFFF)
            .put(0x0004_1420, "UL", long(lower))
            .text(0x0004_1430, "CS", kind)
    };
    // One name that leads out of the folder, and one of a file in targets/media.rs.
    let names = ["IMAGES\\..\\I0001", "IMAGES\\IM000001"];
    for (next, lower, name) in [(0, 400, names[0]), (400, 400, names[1]), (0, 0, names[1])] {
        let records = vec![
            record("PATIENT", next, lower)
                .text(0x0010_0010, "PN", NAME)
                .text(0x0010_0020, "LO", ID),
            record("STUDY", next, lower).text(0x0020_000D, "UI", "1.2.3"),
            record("SERIES", next, lower)
                .text(0x0020_000E, "UI", "1.2.3.5")
                .text(0x0008_0060, "CS", "CT"),
            record("IMAGE", next, 0).text(0x0004_1500, "CS", name).text(
                0x0004_1511,
                "UI",
                "1.2.3.4",
            ),
        ];
        let set = ds()
            .text(0x0004_1130, "CS", "DISC")
            .put(0x0004_1200, "UL", long(400))
            .put(0x0004_1202, "UL", long(400))
            .us(0x0004_1212, 0)
            .seq(0x0004_1220, records);
        let file = set.file(EXPLICIT);
        for target in ["media", "dicom_file", "library_import"] {
            out.put(target, &file);
        }
    }
}

fn settings(out: &mut Out) {
    for (choice, text) in [
        (
            0,
            r#"{"program":{"graphics_memory_mb":512},"viewer":{"annotations":false,"hide_identity":true},"browser":{},"pacs":{},"mpr":{}}"#,
        ),
        (0, r#"{ "annotations": false, "hide_identity": true }"#),
        (
            1,
            r#"{"studies":[{"view":{"version":1,"study":3,"layout":[2,2],"active":1,"tiles":[{"series":4,"image":5,"window":{"Fixed":{"center":40.0,"width":400.0,"function":"Sigmoid"}},"invert":true,"flip_h":true,"flip_v":false,"rotation":90.0,"zoom":2.5,"interpolation":"Linear"},null]},"own_window":{"size":[800.0,600.0],"maximised":false}}],"tabs":[{"feature":"Mpr","number":1,"own_window":null}],"features":{"Mpr":{}},"front":0,"window":{"size":[1200.0,800.0],"maximised":true},"import_stopped":true}"#,
        ),
    ] {
        out.choice("settings", choice, text.as_bytes());
    }
}

/// Method, target, headers, an empty line and the body, as `viewer_web::fuzz` reads them.
fn web(out: &mut Out) {
    let host = "host: 127.0.0.1:3333\n";
    let origin = "origin: http://127.0.0.1:3333\ncontent-type: application/json\n";
    for text in [
        format!("GET\n/api/studies?text=a%20b&from=20240101\n{host}cookie: viewer=abc\n"),
        format!("POST\n/api/login\n{host}{origin}\n{{\"name\":\"a\",\"password\":\"b\"}}"),
        format!("GET\n/dicom-web/studies?PatientID=1&limit=5\n{host}authorization: Basic YTpi\n"),
        format!(
            "GET\n/dicom-web/studies/1.2/series/1.3/instances/1.4/frames/1,2\n{host}accept: \
             multipart/related; type=\"application/octet-stream\"; transfer-syntax=*, */*;q=0.1\n"
        ),
        "GET\n/\nhost: [::1]:3333\n".into(),
        "GET\n/\nhost: viewer.example\nsec-fetch-site: cross-site\n".into(),
    ] {
        out.put("web", text.as_bytes());
    }
}

/// Files with albums, as Horos writes them, as this program does, and in the binary form.
fn albums(out: &mut Out) {
    const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \
                        \"-//Apple//DTD PLIST 1.0//EN\" \
                        \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n";
    let smart = |rule: &str, more: &str| {
        let rule = rule.replace('&', "&amp;").replace('<', "&lt;");
        format!(
            "<dict><key>name</key><string>A &amp; B</string><key>predicateString</key>\
             <string>{rule}</string><key>smartAlbum</key><true/>{more}</dict>"
        )
    };
    for rule in [
        "(dateAdded >= $NSDATE_LASTHOUR)",
        "(modality CONTAINS[cd] 'MR') AND (date >= $NSDATE_YESTERDAY AND date <= $NSDATE_TODAY)",
        "(comment != '' AND comment != NIL)",
        "date >= CAST(94588200.000000, \"NSDate\") AND date <= CAST(315512940.000000, \"NSDate\")",
        "NOT (stateText IN {1, 2} || lockedStudy == 1) && date BETWEEN {-1.5e3, CAST(0, \"NSDate\")}",
        "ANY series.modality == \"CT\" OR patientID BEGINSWITH \"A\\\"\" OR name LIKE[c] '*a?'",
        "TRUEPREDICATE",
    ] {
        let text = format!("{HEAD}<array>{}</array></plist>\n", smart(rule, ""));
        out.put("albums", text.as_bytes());
    }
    let own = "<key>horosViewerFilter</key><string>{\"patient_name\":\"m\"}</string>\
               <key>horosViewerVersion</key><integer>1</integer>";
    let studies = "<dict><key>name</key><string>&#xDC;bung</string><key>studies</key><array><dict>\
                   <key>date</key><date>2020-01-02T03:04:05Z</date><key>patientID</key>\
                   <string>P1</string><key>studyInstanceUID</key><string>2.25.1</string></dict>\
                   <dict/></array><key>x</key><data>AAAA</data><key>y</key><real>-1.5</real></dict>";
    let text = format!("{HEAD}<array>{}{studies}</array></plist>", smart("", own));
    out.put("albums", text.as_bytes());
    out.put(
        "albums",
        include_bytes!("../../crates/migrate/tests/fixtures/plistlib.bin"),
    );
}

/// Lists of nodes as `viewer_pacs` writes them.
fn nodes(out: &mut Out) {
    use viewer_pacs::{NodeConfig, NodeTls, NodeWeb, RetrieveMethod, SendFormat};
    let mut one = NodeConfig::new("Archive", "192.0.2.1", 11112, "ARCHIVE");
    one.tls = Some(NodeTls::default());
    one.options.send_as = SendFormat::Jpeg2000;
    one.options.character_set = Some("ISO_IR 100".into());
    let mut two = NodeConfig::new("Web", "192.0.2.2", 104, "WEB");
    two.retrieve = RetrieveMethod::WadoRs;
    two.web = Some(NodeWeb::new("https://192.0.2.2/dicom-web"));
    let text = viewer_pacs::write_nodes([&one, &two]);
    out.put("nodes", text.as_bytes());
    out.put(
        "nodes",
        br#"{"format":"dicom-nodes","version":1,"nodes":[{"name":"A","host":"192.0.2.1","ae_title":"A"},{}]}"#,
    );
}

/// "Export to XML" of Horos: one ROI, and those of a series.
fn roi_xml(out: &mut Out) {
    use viewer_migrate::{XmlRoi, write_roi_xml};
    let roi = |slice, points: &[[f64; 2]]| XmlRoi {
        slice,
        name: "A & B".into(),
        comments: "<\u{dc}bung>".into(),
        points: points.to_vec(),
        summary: vec![("AreaCM2", 1.25), ("Mean", -3.0)],
        values: vec![-3.0, 0.1, 1e6],
    };
    let line = [[10.5, 20.0], [30.25, 20.0]];
    let corners = [[1.0, 2.0], [1.0, 7.5], [9.125, 7.5], [9.125, 2.0]];
    out.put(
        "roi_xml",
        write_roi_xml(&[roi(None, &corners)], false).as_bytes(),
    );
    let all = [
        roi(Some(1), &line),
        roi(Some(3), &corners[..1]),
        roi(Some(70), &corners),
    ];
    out.put("roi_xml", write_roi_xml(&all, true).as_bytes());
    // The binary form.
    out.put(
        "roi_xml",
        include_bytes!("../../crates/migrate/tests/fixtures/plistlib.bin"),
    );
}

/// Answers of web servers as `viewer_fetch::fuzz` reads them, and zip files.
fn fetched(out: &mut Out) {
    for (address, answers) in [
        (
            "https://a.example/x?y=1",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Type: application/dicom\r\n\r\nhello",
        ),
        (
            "http://[::1]:8080/a/b",
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
             5;x=y\r\nhello\r\nA\r\n0123456789\r\n0\r\n\r\n",
        ),
        (
            "a.example",
            "HTTP/1.1 302 Found\r\nLocation: ../c/./d?e#f\r\n\r\nHTTP/1.0 301 Moved\r\nLocation: \
             //b.example:81\r\n\r\nHTTP/1.1 307 T\r\nlocation: http://c.example\r\n\r\n\
             HTTP/1.1 200 OK\r\nContent-Encoding: identity\r\n\r\nto the end",
        ),
        (
            "HTTP://1.2.3.4",
            "HTTP/1.1 401 No\r\nWWW-Authenticate: Basic realm=\"x\"\r\n\r\n",
        ),
    ] {
        out.put("fetch_http", format!("{address}\n{answers}").as_bytes());
    }
    let set = gray16(4, 4, 16, false).file(EXPLICIT);
    for method in [
        zip::CompressionMethod::Stored,
        zip::CompressionMethod::Deflated,
    ] {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        zip.add_directory("study/", options).unwrap();
        for name in ["study/1.dcm", "../2.dcm", "DICOMDIR", "__MACOSX/x"] {
            zip.start_file(name, options).unwrap();
            zip.write_all(&set).unwrap();
        }
        zip.add_symlink("link", "../secret", options).unwrap();
        zip.start_file("zeros", options.large_file(true)).unwrap();
        zip.write_all(&[0; 5000]).unwrap();
        out.put("fetch_zip", &zip.finish().unwrap().into_inner());
    }
}

/// The manifests of the examples, a package, a module that uses every function, and results.
/// The files that the tests of `viewer-formats` read.
fn other_formats(out: &mut Out) {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/formats/tests/data");
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        match path.extension().and_then(|e| e.to_str()) {
            Some("nii" | "gz") => out.put("nifti", &bytes),
            Some("jpg" | "png" | "tif") => out.put("pictures", &bytes),
            _ => {}
        }
    }
    out.put("pictures", b"%PDF-1.4\n%%EOF\n");
}

fn plugins(out: &mut Out) {
    let manifests: [&[u8]; 3] = [
        include_bytes!("../../plugins/median-filter/plugin.json"),
        include_bytes!("../../plugins/roi-threshold/plugin.json"),
        include_bytes!("../../plugins/series-table/plugin.json"),
    ];
    let module = wat::parse_str(
        r#"(module
        (import "viewer_v1" "input_length" (func $length (result i32)))
        (import "viewer_v1" "input_read" (func $input (param i32)))
        (import "viewer_v1" "frame_read" (func $read (param i32 i32 i32)))
        (import "viewer_v1" "frame_write" (func $write (param i32 i32 i32)))
        (import "viewer_v1" "output" (func $output (param i32 i32)))
        (import "viewer_v1" "progress" (func $progress (param f64)))
        (import "viewer_v1" "fail" (func $fail (param i32 i32)))
        (memory (export "memory") 1) (data (i32.const 100) "{\"message\":\"a\"}")
        (table 2 funcref) (elem (i32.const 0) $one)
        (func $one (param $n i32)
          (call $read (local.get $n) (i32.const 0) (i32.const 16))
          (f32.store (i32.const 4) (f32.mul (f32.load (i32.const 0)) (f32.const 2)))
          (call $write (local.get $n) (i32.const 0) (i32.const 16)))
        (func (export "run") (local $n i32)
          (call $input (i32.const 1000))
          (if (i32.eqz (call $length)) (then (call $fail (i32.const 100) (i32.const 5))))
          (loop $l
            (call_indirect (param i32) (local.get $n) (i32.const 0))
            (call $progress (f64.convert_i32_u (local.get $n)))
            (local.set $n (i32.add (local.get $n) (i32.const 1)))
            (br_if $l (i32.lt_u (local.get $n) (i32.const 2))))
          (drop (memory.grow (i32.const 1)))
          (memory.fill (i32.const 0) (i32.const 1) (i32.const 50))
          (call $output (i32.const 100) (i32.const 15))))"#,
    );
    let module = module.unwrap();
    for manifest in manifests {
        out.choice("plugin", 0, manifest);
        let package = viewer_plugin::pack(manifest, &module, Some(b"MIT"), None);
        out.choice("plugin", 1, &package.unwrap());
    }
    out.choice("plugin", 2, &module);
    for result in [
        r#"{"rois":[{"image":1,"name":"a","comment":"b","color":[1,0,0.5],"shape":{"polygon":[[0,0],[1,0],[1,2.5]]}},{"image":0,"shape":{"mask":{"column":1,"row":0,"width":2,"height":2,"runs":[1,3]}}}]}"#,
        r#"{"rois":[{"image":0,"shape":{"oval":{"center":[1,2],"radii":[1,1]}}},{"image":0,"shape":{"curve":[[0,0],[1,0],[1,2]]}},{"image":0,"shape":{"line":[[0,0],[1,1]]}}]}"#,
        r#"{"message":"a","table":{"title":"t","columns":[{"name":"a","unit":"mm","decimals":2},{"name":"b"}],"rows":[[1.5,"x"],[null,"=1"]]}}"#,
    ] {
        out.choice("plugin", 3, result.as_bytes());
    }
}
