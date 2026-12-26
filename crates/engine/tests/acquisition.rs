//! Timing, echo and diffusion attributes, from files written here byte by byte. Every
//! expected value is one that this file wrote.

use std::path::{Path, PathBuf};

use viewer_engine::*;
use viewer_types::FrameRef;

/// Explicit VR little endian elements, in any order.
#[derive(Clone, Default)]
struct Set(Vec<(u32, &'static str, Vec<u8>)>);

impl Set {
    fn put(mut self, tag: u32, vr: &'static str, value: Vec<u8>) -> Self {
        self.0.retain(|e| e.0 != tag);
        self.0.push((tag, vr, value));
        self
    }

    fn text(self, tag: u32, vr: &'static str, value: &str) -> Self {
        self.put(tag, vr, value.as_bytes().to_vec())
    }

    fn doubles(self, tag: u32, values: &[f64]) -> Self {
        self.put(
            tag,
            "FD",
            values.iter().flat_map(|v| v.to_le_bytes()).collect(),
        )
    }

    fn us(self, tag: u32, value: u16) -> Self {
        self.put(tag, "US", value.to_le_bytes().to_vec())
    }

    fn items(self, tag: u32, items: Vec<Set>) -> Self {
        let mut bytes = Vec::new();
        for item in items {
            let item = item.bytes();
            bytes.extend([0xFE, 0xFF, 0x00, 0xE0]);
            bytes.extend((item.len() as u32).to_le_bytes());
            bytes.extend(item);
        }
        self.put(tag, "SQ", bytes)
    }

    fn bytes(mut self) -> Vec<u8> {
        self.0.sort_by_key(|e| e.0);
        let mut out = Vec::new();
        for (tag, vr, mut value) in self.0 {
            if value.len() % 2 == 1 {
                value.push(if vr == "UI" { 0 } else { b' ' });
            }
            out.extend(((tag >> 16) as u16).to_le_bytes());
            out.extend((tag as u16).to_le_bytes());
            out.extend(vr.as_bytes());
            if matches!(vr, "OW" | "SQ") {
                out.extend([0, 0]);
                out.extend((value.len() as u32).to_le_bytes());
            } else {
                out.extend((value.len() as u16).to_le_bytes());
            }
            out.extend(value);
        }
        out
    }

    fn save(self, name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let meta = Set::default()
            .text(0x0002_0010, "UI", "1.2.840.10008.1.2.1")
            .bytes();
        let mut bytes = vec![0; 128];
        bytes.extend(b"DICM");
        let length = (meta.len() as u32).to_le_bytes().to_vec();
        bytes.extend(Set::default().put(0x0002_0000, "UL", length).bytes());
        bytes.extend(meta);
        bytes.extend(self.bytes());
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

/// 2 x 2 pixels of 16 bits.
fn image(frames: usize) -> Set {
    Set::default()
        .text(0x0008_0060, "CS", "MR")
        .us(0x0028_0002, 1)
        .text(0x0028_0004, "CS", "MONOCHROME2")
        .text(0x0028_0008, "IS", &frames.to_string())
        .us(0x0028_0010, 2)
        .us(0x0028_0011, 2)
        .us(0x0028_0100, 16)
        .us(0x0028_0101, 16)
        .us(0x0028_0102, 15)
        .us(0x0028_0103, 0)
        .put(0x7FE0_0010, "OW", vec![0; frames * 8])
}

fn header(path: &Path, frame: u32) -> FrameHeader {
    let path = path.to_owned();
    DicomSource::new(true)
        .header(&FrameRef { path, frame })
        .unwrap()
}

fn read(set: Set, name: &str) -> AcquisitionInfo {
    header(&set.save(name), 0).acquisition
}

/// 2001-09-09 01:46:40 is a billion seconds after the start of 1970.
const BILLION: f64 = 1e9;

#[test]
fn classic_files() {
    let set = image(1)
        .text(0x0008_0008, "CS", "ORIGINAL\\PRIMARY\\M")
        .text(0x0008_0022, "DA", "20010909")
        .text(0x0008_0032, "TM", "014640.25")
        .text(0x0008_0023, "DA", "20010909")
        .text(0x0008_0033, "TM", "014650")
        .text(0x0018_0060, "DS", "120")
        .text(0x0018_0081, "DS", "4.76")
        .text(0x0018_0082, "DS", "150")
        .text(0x0018_0080, "DS", "612.5")
        .text(0x0018_0086, "IS", "2")
        .text(0x0018_1060, "DS", "312.5")
        .text(0x0018_1210, "SH", "B30f")
        .text(0x0018_1314, "DS", "15")
        .doubles(0x0018_9087, &[1000.0])
        .doubles(0x0018_9089, &[0.0, 0.6, -0.8])
        .text(0x0020_0012, "IS", "7")
        .text(0x0020_0100, "IS", "3")
        .text(0x0054_1300, "DS", "90000");
    let a = read(set.clone(), "acquisition_classic.dcm");
    assert_eq!(
        a.acquisition_time.map(|t| t.seconds()),
        Some(BILLION + 0.25)
    );
    assert_eq!(a.content_time.map(|t| t.seconds()), Some(BILLION + 10.0));
    let d = a.gradient_direction.unwrap();
    assert!((d[1] - 0.6).abs() < 1e-12 && (d[2] + 0.8).abs() < 1e-12);
    let expected = AcquisitionInfo {
        trigger_time_ms: Some(312.5),
        cardiac_phase_percent: None,
        acquisition_time: a.acquisition_time,
        acquisition_utc_offset_min: None,
        content_time: a.content_time,
        series_time: None,
        frame_reference_time_ms: Some(90_000.0),
        temporal_position_identifier: Some(3),
        temporal_position_index: None,
        acquisition_number: Some(7),
        echo_time_ms: Some(4.76),
        repetition_time_ms: Some(612.5),
        echo_number: Some(2),
        b_value: Some(1000.0),
        gradient_direction: a.gradient_direction,
        diffusion: true,
        inversion_time_ms: Some(150.0),
        flip_angle_deg: Some(15.0),
        kvp: Some(120.0),
        image_type: Some("ORIGINAL\\PRIMARY\\M".into()),
        convolution_kernel: Some("B30f".into()),
    };
    assert_eq!(a, expected);

    // Acquisition DateTime goes first, and has a time zone.
    let set = set.text(0x0008_002A, "DT", "20010909014740.5+0530");
    let a = read(set, "acquisition_datetime.dcm");
    assert_eq!(
        a.acquisition_time.map(|t| t.seconds()),
        Some(BILLION + 60.5)
    );
    assert_eq!(a.acquisition_utc_offset_min, Some(330));
}

#[test]
fn absent_and_damaged_values_are_none() {
    assert_eq!(
        read(image(1), "acquisition_none.dcm"),
        AcquisitionInfo::default()
    );
    let set = image(1)
        // A time without its date.
        .text(0x0008_0032, "TM", "014640")
        .text(0x0008_0023, "DA", "20011399")
        .text(0x0008_0033, "TM", "014650")
        .text(0x0018_0081, "DS", "fast")
        .text(0x0018_0086, "IS", "1.5")
        .text(0x0018_1060, "DS", "")
        .doubles(0x0018_9087, &[f64::NAN])
        .doubles(0x0018_9089, &[0.0, 0.0, 0.0])
        .text(0x0020_0012, "IS", "99999999999999999999")
        .text(0x0020_0100, "IS", " ");
    // The tag of the b-value still tells that this is diffusion.
    let expected = AcquisitionInfo {
        diffusion: true,
        ..AcquisitionInfo::default()
    };
    assert_eq!(read(set, "acquisition_bad.dcm"), expected);
}

/// The time on the image, and which one it is when it is not that of the acquisition.
#[test]
fn the_time_on_the_image() {
    let shown = |set: Set, name: &str| {
        let header = header(&set.save(name), 0);
        let input = AnnotationInput {
            header: &header,
            viewport: &Viewport::new(1, [100.0; 2]),
            identity: Identity::Hide,
        };
        annotate(&AnnotationLayout::default(), &input).bottom_right
    };
    let dates = [
        (0x0008_002A, "DT", "20240105142130.5+0100"),
        (0x0008_0022, "DA", "20240105"),
        (0x0008_0023, "DA", "20240106"),
        (0x0008_0021, "DA", "20240104"),
        (0x0008_0020, "DA", "20240103"),
    ];
    let times = [
        (0x0008_0032, "TM", "142125"),
        (0x0008_0033, "TM", "081935.25"),
        (0x0008_0031, "TM", "1420"),
        (0x0008_0030, "TM", "141900"),
    ];
    let mut set = image(1);
    for (tag, vr, value) in dates.into_iter().chain(times) {
        set = set.text(tag, vr, value);
    }
    // One less each time.
    for (i, (gone, text)) in [
        (0, "2024-01-05 14:21:30"),
        (0x0008_002A, "2024-01-05 14:21:25"),
        (0x0008_0032, "Content: 2024-01-06 08:19:35"),
        (0x0008_0023, "Series: 2024-01-04 14:20:00"),
        (0x0008_0031, "Study: 2024-01-03 14:19:00"),
        (0x0008_0030, "Study: 2024-01-03"),
    ]
    .into_iter()
    .enumerate()
    {
        set.0.retain(|e| e.0 != gone);
        assert_eq!(shown(set.clone(), &format!("time_{i}.dcm")), [text]);
    }
    set.0.retain(|e| e.0 != 0x0008_0020);
    assert_eq!(shown(set, "time_none.dcm"), [""; 0]);
}

#[test]
fn signs_of_diffusion_without_a_b_value() {
    let sets = [
        image(1).text(0x0008_0008, "CS", "DERIVED\\PRIMARY\\DIFFUSION\\TRACEW"),
        image(1).text(0x0018_0024, "SH", "*ep_b1000t"),
        image(1).text(0x0008_9209, "CS", "DIFFUSION"),
    ];
    for (i, set) in sets.into_iter().enumerate() {
        let a = read(set, &format!("acquisition_diffusion_{i}.dcm"));
        assert!(a.diffusion && a.b_value.is_none(), "{i}");
    }
}

#[test]
fn enhanced_files_from_the_groups_of_each_frame_and_the_shared_ones() {
    let frame = |i: u32| {
        let content = Set::default()
            .text(0x0018_9074, "DT", &format!("2001090901464{i}"))
            .us(0x0020_9156, i as u16 + 5)
            .put(0x0020_9128, "UL", (i + 1).to_le_bytes().to_vec());
        let cardiac = Set::default()
            .doubles(0x0020_9153, &[100.0 * f64::from(i)])
            .put(0x0020_9241, "FL", (12.5 * i as f32).to_le_bytes().to_vec());
        let diffusion = if i == 0 {
            Set::default().text(0x0018_9075, "CS", "NONE")
        } else {
            let direction = Set::default().doubles(0x0018_9089, &[0.0, 0.0, 1.0]);
            Set::default()
                .text(0x0018_9075, "CS", "DIRECTIONAL")
                .doubles(0x0018_9087, &[500.0 * f64::from(i)])
                .items(0x0018_9076, vec![direction])
        };
        Set::default()
            .items(0x0020_9111, vec![content])
            .items(0x0018_9118, vec![cardiac])
            .items(0x0018_9117, vec![diffusion])
    };
    let kind = Set::default().text(0x0008_9007, "CS", "ORIGINAL\\PRIMARY\\ANGIO\\NONE");
    let shared = Set::default()
        .items(
            0x0018_9114,
            vec![Set::default().doubles(0x0018_9082, &[33.0])],
        )
        .items(
            0x0018_9112,
            vec![Set::default().text(0x0018_1314, "DS", "90")],
        )
        .items(
            0x0018_9115,
            vec![Set::default().doubles(0x0018_9079, &[2200.0])],
        )
        .items(0x0018_9226, vec![kind]);
    let path = image(3)
        // What the file says about itself gives way to the groups.
        .text(0x0008_0008, "CS", "ORIGINAL\\PRIMARY\\MIXED\\NONE")
        .text(0x0008_002A, "DT", "20000101000000")
        .text(0x0018_0081, "DS", "1")
        .text(0x0020_0012, "IS", "1")
        .items(0x5200_9229, vec![shared])
        .items(0x5200_9230, (0..3).map(frame).collect())
        .save("acquisition_enhanced.dcm");
    for i in 0..3u32 {
        let h = header(&path, i);
        let a = &h.acquisition;
        let n = f64::from(i);
        assert_eq!(a.acquisition_time.map(|t| t.seconds()), Some(BILLION + n));
        assert_eq!(a.acquisition_number, Some(i64::from(i) + 5));
        assert_eq!(a.temporal_position_index, Some(i64::from(i) + 1));
        assert_eq!(a.temporal_position_identifier, None);
        assert_eq!(a.trigger_time_ms, Some(100.0 * n));
        assert_eq!(a.cardiac_phase_percent, Some(12.5 * n));
        assert_eq!(a.b_value, Some(500.0 * n));
        let direction = (i > 0).then_some([0.0, 0.0, 1.0]);
        assert_eq!(a.gradient_direction, direction);
        assert!(a.diffusion);
        assert_eq!(a.echo_time_ms, Some(33.0));
        assert_eq!(a.flip_angle_deg, Some(90.0));
        assert_eq!(a.inversion_time_ms, Some(2200.0));
        assert_eq!(
            a.image_type.as_deref(),
            Some("ORIGINAL\\PRIMARY\\ANGIO\\NONE")
        );
    }
}

#[test]
fn colour_is_known_from_the_header() {
    let gray = image(1).save("acquisition_gray.dcm");
    assert!(!header(&gray, 0).color);
    let rgb = image(1)
        .us(0x0028_0002, 3)
        .us(0x0028_0006, 0)
        .text(0x0028_0004, "CS", "RGB")
        .us(0x0028_0100, 8)
        .us(0x0028_0101, 8)
        .us(0x0028_0102, 7)
        .put(0x7FE0_0010, "OW", vec![0; 12])
        .save("acquisition_rgb.dcm");
    assert!(header(&rgb, 0).color);
}

#[test]
fn lost_details_are_told() {
    let whole = image(1).save("acquisition_whole.dcm");
    assert!(!header(&whole, 0).file.lossy);
    let lossy = image(1)
        .text(0x0028_2110, "CS", "01")
        .text(0x0028_2112, "DS", "10.2")
        .save("acquisition_lossy.dcm");
    let header = header(&lossy, 0);
    assert_eq!(
        (header.file.lossy, header.file.lossy_ratio),
        (true, Some(10.2))
    );
    let viewport = viewer_engine::Viewport::new(1, [200.0; 2]);
    let input = viewer_engine::AnnotationInput {
        header: &header,
        viewport: &viewport,
        identity: viewer_engine::Identity::Hide,
    };
    let field = viewer_engine::AnnotationField::Lossy;
    let text = viewer_engine::annotation_field(field, &input);
    assert_eq!(text.as_deref(), Some("Lossy compression 10:1"));
}

#[test]
fn side_and_projection_are_told() {
    let text = |name: &str, set: &[(u32, &'static str, &'static str)]| {
        let image = set.iter().fold(image(1), |i, (t, vr, v)| i.text(*t, vr, v));
        let header = header(&image.save(name), 0);
        let input = viewer_engine::AnnotationInput {
            header: &header,
            viewport: &viewer_engine::Viewport::new(1, [200.0; 2]),
            identity: viewer_engine::Identity::Hide,
        };
        viewer_engine::annotation_field(viewer_engine::AnnotationField::Projection, &input)
    };
    assert_eq!(text("side_none.dcm", &[]), None);
    let left = (0x0020_0062, "CS", "L");
    let mlo = (0x0018_5101, "CS", "MLO");
    assert_eq!(text("side_left.dcm", &[left]).as_deref(), Some("Left"));
    let both = text("side_mlo.dcm", &[mlo, left]);
    assert_eq!(both.as_deref(), Some("Left MLO"));
    let series = (0x0020_0060, "CS", "R");
    let ap = (0x0018_5101, "CS", "AP");
    let hand = text("side_ap.dcm", &[ap, series]);
    assert_eq!(hand.as_deref(), Some("Right AP"));
}
