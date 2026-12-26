mod common;

use common::*;
use viewer_dicom_core::*;
use viewer_types::{Frame, Pixels, VoiFunction, Window};

const PIXELS: u32 = 0x7FE0_0010;

fn open(set: &DataSet, ts: &str) -> DicomFile {
    DicomFile::from_bytes(set.file(ts)).unwrap()
}

fn gray(frame: &Frame) -> &[f32] {
    match &frame.pixels {
        Pixels::Gray(v) => v,
        Pixels::Rgba8(_) => panic!("expected grayscale"),
    }
}

fn rgba(frame: &Frame) -> &[u8] {
    match &frame.pixels {
        Pixels::Rgba8(v) => v,
        Pixels::Gray(_) => panic!("expected colour"),
    }
}

fn decode(set: &DataSet, ts: &str) -> Frame {
    open(set, ts).decode_frame(0).unwrap()
}

// ------------------------------------------------------- pixel values

#[test]
fn signed_12_in_16_in_every_native_syntax() {
    // The four unused bits hold rubbish and must be ignored.
    let set = gray16(1, 4, 12, true)
        .text(0x0028_1052, "DS", "-10")
        .text(0x0028_1053, "DS", "2")
        .put(PIXELS, "OW", words(&[0x0FFF, 0xF7FF, 0x5800, 0x0001]));
    for ts in [EXPLICIT, IMPLICIT, BIG_ENDIAN, DEFLATED] {
        let f = decode(&set, ts);
        assert_eq!(gray(&f), [-12.0, 4084.0, -4106.0, -8.0], "{ts}");
        assert!(!f.inverted);
    }
}

#[test]
fn high_bit_above_bits_stored() {
    let set =
        gray16(1, 2, 12, false)
            .us(0x0028_0102, 15)
            .put(PIXELS, "OW", words(&[0xABCF, 0x0010]));
    assert_eq!(gray(&decode(&set, EXPLICIT)), [f32::from(0xABCu16), 1.0]);
}

#[test]
fn slope_zero_is_one_and_monochrome1_is_only_flagged() {
    let set = gray16(1, 2, 16, false)
        .text(0x0028_0004, "CS", "MONOCHROME1")
        .text(0x0028_1052, "DS", "5")
        .text(0x0028_1053, "DS", "0")
        .put(PIXELS, "OW", words(&[1, 60000]));
    let f = decode(&set, EXPLICIT);
    assert_eq!(gray(&f), [6.0, 60005.0]);
    assert!(f.inverted);
}

#[test]
fn eight_bit_frames_of_odd_length_in_big_endian_words() {
    let pixels = [1u8, 2, 3, 4, 5, 6];
    let set = gray16(1, 3, 8, false)
        .us(0x0028_0100, 8)
        .text(0x0028_0008, "IS", "2")
        .put(PIXELS, "OW", Value::Bytes(pixels.to_vec()));
    let little = open(&set, EXPLICIT);
    let swapped = set.put(PIXELS, "OW", Value::Bytes(vec![2, 1, 4, 3, 6, 5]));
    let big = open(&swapped, BIG_ENDIAN);
    for file in [little, big] {
        assert_eq!(gray(&file.decode_frame(0).unwrap()), [1.0, 2.0, 3.0]);
        assert_eq!(gray(&file.decode_frame(1).unwrap()), [4.0, 5.0, 6.0]);
    }
}

#[test]
fn one_bit_frames_not_on_byte_boundaries() {
    let set = gray16(1, 5, 1, false)
        .us(0x0028_0100, 1)
        .text(0x0028_0008, "IS", "2")
        .put(PIXELS, "OB", Value::Bytes(vec![0b0110_0001, 0b10]));
    let file = open(&set, EXPLICIT);
    assert_eq!(
        gray(&file.decode_frame(0).unwrap()),
        [1.0, 0.0, 0.0, 0.0, 0.0]
    );
    assert_eq!(
        gray(&file.decode_frame(1).unwrap()),
        [1.0, 1.0, 0.0, 0.0, 1.0]
    );
}

#[test]
fn modality_lut_is_used_instead_of_rescale() {
    let lut = DataSet::default()
        .put(0x0028_3002, "US", words(&[3, 10, 16]))
        .put(0x0028_3006, "OW", words(&[100, 200, 40000]));
    let set = gray16(1, 4, 16, false).seq(0x0028_3000, vec![lut]).put(
        PIXELS,
        "OW",
        words(&[0, 10, 11, 99]),
    );
    assert_eq!(
        gray(&decode(&set, EXPLICIT)),
        [100.0, 100.0, 200.0, 40000.0]
    );
}

// ------------------------------------------------------------- colour

#[test]
fn colour_layouts() {
    let interleaved =
        color8(1, 2, "RGB", 0).put(PIXELS, "OB", Value::Bytes(vec![1, 2, 3, 4, 5, 6]));
    let planar = color8(1, 2, "RGB", 1).put(PIXELS, "OB", Value::Bytes(vec![1, 4, 2, 5, 3, 6]));
    for set in [interleaved, planar] {
        assert_eq!(rgba(&decode(&set, EXPLICIT)), [1, 2, 3, 255, 4, 5, 6, 255]);
    }
    let red = [76, 85, 255];
    let full = color8(1, 2, "YBR_FULL", 0).put(PIXELS, "OB", Value::Bytes([red, red].concat()));
    assert_eq!(
        rgba(&decode(&full, EXPLICIT)),
        [254, 0, 0, 255, 254, 0, 0, 255]
    );
    let sub = color8(1, 2, "YBR_FULL_422", 0).put(PIXELS, "OB", Value::Bytes(vec![76, 0, 85, 255]));
    let expected = [254, 0, 0, 255, 178, 0, 0, 255];
    assert_eq!(rgba(&decode(&sub, EXPLICIT)), expected);
    // Declared as subsampled, but every pixel has its own chroma.
    let wrong = color8(1, 2, "YBR_FULL_422", 0).put(
        PIXELS,
        "OB",
        Value::Bytes(vec![76, 85, 255, 0, 85, 255]),
    );
    assert_eq!(rgba(&decode(&wrong, EXPLICIT)), expected);
}

#[test]
fn sixteen_bit_colour_keeps_the_high_bits() {
    let set = color8(1, 1, "RGB", 0)
        .us(0x0028_0100, 16)
        .us(0x0028_0101, 16)
        .us(0x0028_0102, 15)
        .put(PIXELS, "OW", words(&[0xFF01, 0x8002, 0x0103]));
    assert_eq!(rgba(&decode(&set, EXPLICIT)), [0xFF, 0x80, 0x01, 255]);
}

#[test]
fn palette_with_signed_first_value() {
    let mut set = gray16(1, 4, 8, true).text(0x0028_0004, "CS", "PALETTE COLOR");
    for i in 0..3 {
        let table = [10, 20, 30].map(|v| (v + i as u16) << 8);
        set = set
            .put(0x0028_1101 + i, "SS", words(&[3, -1i16 as u16, 16]))
            .put(0x0028_1201 + i, "OW", words(&table));
    }
    let set = set.put(PIXELS, "OW", words(&[0x80, 0xFF, 0x00, 0x05]));
    let expected = [
        [10, 11, 12, 255],
        [10, 11, 12, 255],
        [20, 21, 22, 255],
        [30, 31, 32, 255],
    ];
    assert_eq!(rgba(&decode(&set, EXPLICIT)), expected.concat());
}

// ------------------------------------------------ per-frame attributes

#[test]
fn spacing_source_and_order() {
    let base = gray16(1, 1, 16, false).put(PIXELS, "OW", words(&[0]));
    let imager = base.clone().text(0x0018_1164, "DS", "0.3\\0.4");
    let s = open(&imager, EXPLICIT)
        .frame_info(0)
        .unwrap()
        .spacing
        .unwrap();
    assert_eq!((s.row, s.column), (0.3, 0.4));
    assert_eq!(s.source, SpacingSource::ImagerPixelSpacing);
    let frame = decode(&imager, EXPLICIT);
    assert!(frame.geometry.is_none());
    assert_eq!(frame.pixel_spacing, Some([0.4, 0.3]));
    assert_eq!(decode(&base, EXPLICIT).pixel_spacing, None);
    let both = plane(imager, "1\\2\\3", AXIAL, "0.5\\0.6");
    let info = open(&both, EXPLICIT).frame_info(0).unwrap();
    assert_eq!(info.spacing.unwrap().source, SpacingSource::PixelSpacing);
    // The same in both means the detector, unless the file speaks of a calibration.
    let same =
        base.clone()
            .text(0x0018_1164, "DS", "0.14\\0.14")
            .text(0x0028_0030, "DS", "0.140\\0.1400");
    let source = |set| {
        let info = open(set, EXPLICIT).frame_info(0).unwrap();
        info.spacing.unwrap().source
    };
    assert_eq!(source(&same), SpacingSource::ImagerPixelSpacing);
    let calibrated = same.clone().text(0x0028_0A02, "CS", "FIDUCIAL");
    assert_eq!(source(&calibrated), SpacingSource::PixelSpacing);
    let g = info.geometry.unwrap();
    assert_eq!((g.row_spacing, g.col_spacing), (0.5, 0.6));
    assert_eq!(g.origin, [1.0, 2.0, 3.0]);
}

#[test]
fn window_and_function() {
    let base = gray16(1, 1, 16, false)
        .put(PIXELS, "OW", words(&[0]))
        .text(0x0028_1050, "DS", "0.25\\40")
        .text(0x0028_1051, "DS", "0.5\\400");
    let first = Some(Window {
        center: 0.25,
        width: 0.5,
    });
    let f = decode(&base, EXPLICIT);
    assert_eq!(
        (f.default_window, f.voi_function),
        (first, VoiFunction::Linear)
    );
    let exact = base.clone().text(0x0028_1056, "CS", "LINEAR_EXACT");
    let f = decode(&exact, EXPLICIT);
    assert_eq!(
        (f.default_window, f.voi_function),
        (first, VoiFunction::LinearExact)
    );
    let f = decode(&base.clone().text(0x0028_1056, "CS", "SIGMOID"), EXPLICIT);
    assert_eq!(
        (f.default_window, f.voi_function),
        (first, VoiFunction::Sigmoid)
    );
    let unknown = open(&base.text(0x0028_1056, "CS", "OTHER"), EXPLICIT);
    let info = unknown.frame_info(0).unwrap();
    assert_eq!(
        info.voi_function,
        VoiLutFunction::Unsupported("OTHER".into())
    );
    assert_eq!(unknown.decode_frame(0).unwrap().default_window, None);
}

fn voi_lut(descriptor: [u16; 3], entries: &[u16]) -> DataSet {
    DataSet::default()
        .put(0x0028_3002, "US", words(&descriptor))
        .text(0x0028_3003, "LO", "BY HAND")
        .put(0x0028_3006, "OW", words(entries))
}

/// Stored values -3 to 3, in a signed image without rescale.
fn signed_image() -> DataSet {
    let stored = [-3i16, -2, -1, 0, 1, 2, 3].map(|v| v as u16);
    gray16(1, 7, 16, true).put(PIXELS, "OW", words(&stored))
}

fn shown(frame: &Frame) -> Vec<f64> {
    let lut = frame.voi_lut.as_ref().unwrap();
    gray(frame)
        .iter()
        .map(|v| lut.fraction((*v).into()))
        .collect()
}

#[test]
fn voi_lut_with_negative_first_value() {
    let lut = voi_lut([4, -2i16 as u16, 8], &[0, 51, 255, 102]);
    for ts in [EXPLICIT, IMPLICIT, BIG_ENDIAN, DEFLATED] {
        let f = decode(&signed_image().seq(0x0028_3010, vec![lut.clone()]), ts);
        assert_eq!(shown(&f), [0.0, 0.0, 0.2, 1.0, 0.4, 0.4, 0.4], "{ts}");
        // Without a window the file starts with its LUT.
        assert_eq!((f.default_window, f.voi_function), (None, VoiFunction::Lut));
        let lut = f.voi_lut.as_ref().unwrap();
        assert_eq!((lut.first(), lut.bits()), (-2, 8));
        assert_eq!(lut.explanation(), Some("BY HAND"));
        // The pixel values stay as they are.
        assert_eq!(gray(&f), [-3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0]);
    }
}

/// 0xFFFE is -2 or 65534, depending on what the values before the LUT can be.
#[test]
fn sign_of_the_first_mapped_value() {
    let sequence = |set: DataSet| set.seq(0x0028_3010, vec![voi_lut([1, 0xFFFE, 16], &[0])]);
    let first = |set: DataSet| {
        let info = open(&sequence(set), EXPLICIT).frame_info(0).unwrap();
        info.voi_luts[0].first()
    };
    let image = |signed| gray16(1, 1, 12, signed).put(PIXELS, "OW", words(&[0]));
    let rescaled = |signed, slope: &str, intercept: &str| {
        image(signed)
            .text(0x0028_1052, "DS", intercept)
            .text(0x0028_1053, "DS", slope)
    };
    assert_eq!(first(image(true)), -2);
    assert_eq!(first(image(false)), 65_534);
    assert_eq!(first(rescaled(false, "1", "-1024")), -2);
    assert_eq!(first(rescaled(false, "-1", "0")), -2);
    assert_eq!(first(rescaled(true, "1", "2048")), 65_534);
    assert_eq!(first(rescaled(true, "1", "2047")), -2);
    // The output of a modality LUT is unsigned.
    let modality = DataSet::default()
        .put(0x0028_3002, "US", words(&[1, 0, 16]))
        .put(0x0028_3006, "OW", words(&[7]));
    assert_eq!(first(image(true).seq(0x0028_3000, vec![modality])), 65_534);
}

#[test]
fn voi_lut_beside_a_window() {
    let luts = vec![
        voi_lut([1, 0, 7], &[1]),
        voi_lut([2, 0, 8], &[0, 255]),
        voi_lut([2, 0, 16], &[0xFFFF, 0]),
    ];
    let set = signed_image()
        .seq(0x0028_3010, luts)
        .text(0x0028_1050, "DS", "1")
        .text(0x0028_1051, "DS", "4");
    let file = open(&set, EXPLICIT);
    let f = file.decode_frame(0).unwrap();
    // The window comes first, but the first usable LUT can be chosen.
    assert_eq!(f.voi_function, VoiFunction::Linear);
    assert_eq!(f.default_window.unwrap().width, 4.0);
    assert_eq!(f.voi_lut.as_ref().unwrap().entries(), [0, 255]);
    let info = file.frame_info(0).unwrap();
    assert_eq!(info.voi_luts.len(), 2);
    assert_eq!(info.voi_luts[1].fraction(0.0), 1.0);
    assert_eq!(info.voi_lut_errors.len(), 1);

    // An unknown function hides the window, so the LUT is next.
    let f = decode(&set.clone().text(0x0028_1056, "CS", "OTHER"), EXPLICIT);
    assert_eq!((f.default_window, f.voi_function), (None, VoiFunction::Lut));

    // A LUT in the functional groups goes before a window of the whole file.
    let item = DataSet::default().seq(0x0028_3010, vec![voi_lut([1, 0, 8], &[255])]);
    let groups = DataSet::default().seq(0x0028_9132, vec![item]);
    let set = set.without(0x0028_3010).seq(0x5200_9229, vec![groups]);
    let f = decode(&set, EXPLICIT);
    assert_eq!((f.default_window, f.voi_function), (None, VoiFunction::Lut));

    // Neither means anything for colour.
    let colour = color8(1, 1, "RGB", 0)
        .seq(0x0028_3010, vec![voi_lut([1, 0, 8], &[255])])
        .put(PIXELS, "OB", Value::Bytes(vec![1, 2, 3]));
    assert!(decode(&colour, EXPLICIT).voi_lut.is_none());
}

#[test]
fn full_and_padded_voi_luts() {
    // 0 entries means 65536.
    let entries: Vec<u16> = (0..=u16::MAX).rev().collect();
    let set = signed_image().seq(0x0028_3010, vec![voi_lut([0, 0x8000, 16], &entries)]);
    let lut = decode(&set, EXPLICIT).voi_lut.unwrap();
    assert_eq!((lut.first(), lut.entries().len()), (-32_768, 65_536));
    assert_eq!(
        (lut.fraction(-32_768.0), lut.fraction(32_767.0)),
        (1.0, 0.0)
    );
    // 8-bit entries stored as bytes. The other tests have them in words.
    let mut packed = voi_lut([3, 0, 8], &[]);
    packed = packed.put(0x0028_3006, "OW", Value::Bytes(vec![0, 51, 255]));
    let f = decode(&signed_image().seq(0x0028_3010, vec![packed]), EXPLICIT);
    assert_eq!(f.voi_lut.unwrap().entries(), [0, 51, 255]);
}

#[test]
fn damaged_voi_luts_are_dropped_with_a_reason() {
    let good = voi_lut([4, 0, 16], &[0, 1, 2, 3]);
    for bad in [
        DataSet::default(),
        good.clone().without(0x0028_3002),
        good.clone().without(0x0028_3006),
        // Claims 65536 entries but holds four.
        voi_lut([0, 0, 16], &[0, 1, 2, 3]),
        voi_lut([5, 0, 16], &[0, 1, 2, 3]),
        voi_lut([4, 0, 0], &[0, 1, 2, 3]),
        voi_lut([4, 0, 17], &[0, 1, 2, 3]),
        voi_lut([4, 0, 0xFFFF], &[0, 1, 2, 3]),
        good.clone().put(0x0028_3002, "US", words(&[4, 0])),
        good.clone().put(0x0028_3002, "US", words(&[])),
        good.clone().text(0x0028_3002, "LO", "x\\y\\z"),
    ] {
        let file = open(&signed_image().seq(0x0028_3010, vec![bad]), EXPLICIT);
        let info = file.frame_info(0).unwrap();
        assert_eq!((info.voi_luts.len(), info.voi_lut_errors.len()), (0, 1));
        let f = file.decode_frame(0).unwrap();
        assert_eq!(
            (f.default_window, f.voi_function),
            (None, VoiFunction::Linear)
        );
        assert_eq!(f.voi_lut, None);
    }
}

fn group(sequence: u32, item: DataSet) -> DataSet {
    DataSet::default().seq(sequence, vec![item])
}

fn merge(sets: Vec<DataSet>) -> DataSet {
    let mut out = DataSet(sets.into_iter().flat_map(|s| s.0).collect());
    out.0.sort_by_key(|e| e.0);
    out
}

fn enhanced() -> DataSet {
    let ds = DataSet::default;
    let position = |z: &str| {
        group(
            0x0020_9113,
            ds().text(0x0020_0032, "DS", &format!("0\\0\\{z}")),
        )
    };
    let rescale = |slope: &str| {
        let item = ds()
            .text(0x0028_1052, "DS", "1")
            .text(0x0028_1053, "DS", slope);
        group(0x0028_9145, item)
    };
    let window = |c: &str| {
        let item = ds()
            .text(0x0028_1050, "DS", c)
            .text(0x0028_1051, "DS", "10");
        group(0x0028_9132, item)
    };
    let shared = merge(vec![
        group(0x0020_9116, ds().text(0x0020_0037, "DS", AXIAL)),
        group(0x0028_9110, ds().text(0x0028_0030, "DS", "0.5\\0.7")),
        rescale("2"),
        window("5"),
    ]);
    let frames = vec![
        position("4"),
        merge(vec![position("2"), rescale("3"), window("50")]),
        position("0"),
    ];
    gray16(1, 1, 16, false)
        .text(0x0028_0008, "IS", "3")
        // Decoys: the functional groups win over the top level.
        .text(0x0028_1053, "DS", "99")
        .text(0x0028_0030, "DS", "9\\9")
        .seq(0x5200_9229, vec![shared])
        .seq(0x5200_9230, frames)
        .put(PIXELS, "OW", words(&[10, 20, 30]))
}

#[test]
fn enhanced_multiframe_overrides_and_volume() {
    for ts in [EXPLICIT, IMPLICIT] {
        let file = open(&enhanced(), ts);
        let frames: Vec<_> = (0..3).map(|i| file.decode_frame(i).unwrap()).collect();
        assert_eq!(gray(&frames[0]), [21.0]);
        assert_eq!(gray(&frames[1]), [61.0]);
        assert_eq!(frames[1].default_window.unwrap().center, 50.0);
        assert_eq!(frames[2].default_window.unwrap().center, 5.0);
        let g = frames[1].geometry.unwrap();
        assert_eq!((g.origin[2], g.row_spacing, g.col_spacing), (2.0, 0.5, 0.7));

        let volume = build_volume(&[(&file, 0), (&file, 1), (&file, 2)]).unwrap();
        assert_eq!(volume.dims, [1, 1, 3]);
        assert_eq!(*volume.voxels, [61.0, 61.0, 21.0]);
        assert_eq!(volume.slice_step, [0.0, 0.0, 2.0]);
        assert_eq!(volume.first_slice.origin, [0.0; 3]);
        assert!(matches!(
            build_volume(&[(&file, 0), (&file, 1), (&file, 1)]),
            Err(VolumeError::DuplicatePosition {
                first: 1,
                second: 2
            })
        ));
        assert!(matches!(
            file.decode_frame(3),
            Err(DicomError::FrameOutOfRange { frame: 3, count: 3 })
        ));
    }
}

// ----------------------------------------------------------- overlays

#[test]
fn overlay_origin_is_row_then_column() {
    let set = gray16(4, 4, 12, false)
        .put(PIXELS, "OW", words(&[0; 16]))
        .us(0x6002_0010, 2)
        .us(0x6002_0011, 5)
        .text(0x6002_0040, "CS", "G")
        .put(0x6002_0050, "SS", words(&[3, -1i16 as u16]))
        .us(0x6002_0100, 1)
        .us(0x6002_0102, 0)
        .put(0x6002_3000, "OW", words(&[0b10_0001_0001]));
    let overlays = open(&set, EXPLICIT).overlays(0).unwrap();
    let o = &overlays[0];
    assert_eq!((o.group, o.width, o.height), (0x6002, 5, 2));
    assert_eq!((o.origin_row, o.origin_column), (2, -2));
    assert_eq!(*o.mask, [1, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
}

#[test]
fn overlay_in_unused_pixel_bits() {
    let set = gray16(1, 3, 12, false)
        .put(PIXELS, "OW", words(&[0x1005, 0x0006, 0x1007]))
        .us(0x6000_0010, 1)
        .us(0x6000_0011, 3)
        .us(0x6000_0100, 16)
        .us(0x6000_0102, 12);
    let file = open(&set, EXPLICIT);
    assert_eq!(*file.overlays(0).unwrap()[0].mask, [1, 0, 1]);
    assert_eq!(gray(&file.decode_frame(0).unwrap()), [5.0, 6.0, 7.0]);
}

#[test]
fn multiframe_overlay_applies_to_its_frames() {
    let set = gray16(1, 1, 16, false)
        .text(0x0028_0008, "IS", "4")
        .put(PIXELS, "OW", words(&[0; 4]))
        .us(0x6000_0010, 1)
        .us(0x6000_0011, 1)
        .text(0x6000_0015, "IS", "2")
        .us(0x6000_0051, 2)
        .put(0x6000_3000, "OW", words(&[0b10]));
    let file = open(&set, EXPLICIT);
    let mask = |f| file.overlays(f).unwrap().first().map(|o| o.mask[0]);
    assert_eq!(
        [mask(0), mask(1), mask(2), mask(3)],
        [None, Some(0), Some(1), None]
    );
}

// ---------------------------------------------------------------- SUV

fn pet(injection: &str) -> DataSet {
    let drug = DataSet::default()
        .text(0x0018_1072, "TM", injection)
        .text(0x0018_1074, "DS", "370000000")
        .text(0x0018_1075, "DS", "6600");
    gray16(1, 1, 16, false)
        .put(PIXELS, "OW", words(&[0]))
        .text(0x0008_0021, "DA", "20240301")
        .text(0x0008_0022, "DA", "20240301")
        .text(0x0008_0031, "TM", "010000")
        .text(0x0008_0032, "TM", "010500")
        .text(0x0010_1030, "DS", "70")
        .text(0x0054_1001, "CS", "BQML")
        .text(0x0054_1102, "CS", "START")
        .seq(0x0054_0016, vec![drug])
}

#[test]
fn suv_with_injection_before_midnight() {
    let same_day = open(&pet("001000"), EXPLICIT).suv_factor().unwrap();
    let day_before = open(&pet("231000"), EXPLICIT).suv_factor().unwrap();
    for (suv, seconds) in [(same_day, 3000.0), (day_before, 6600.0)] {
        let dose = 3.7e8 * 0.5f64.powf(seconds / 6600.0);
        assert!((suv.factor / (70_000.0 / dose) - 1.0).abs() < 1e-12);
        let SuvBasis::Dose { decay_seconds, .. } = suv.basis else {
            panic!("{suv:?}");
        };
        assert_eq!(decay_seconds, seconds);
    }
    let admin = pet("001000").text(0x0054_1102, "CS", "ADMIN");
    assert_eq!(
        open(&admin, EXPLICIT).suv_factor().unwrap().factor,
        7e4 / 3.7e8
    );
}

#[test]
fn suv_never_guesses() {
    let error = |set: DataSet| open(&set, EXPLICIT).suv_factor().unwrap_err();
    let base = || pet("001000");
    for tag in [
        0x0054_1001,
        0x0054_1102,
        0x0010_1030,
        0x0054_0016,
        0x0008_0021,
        0x0008_0031,
        0x0008_0032,
    ] {
        assert!(
            matches!(error(base().without(tag)), SuvError::Missing(_)),
            "{tag:x}"
        );
    }
    let zero = base().text(0x0010_1030, "DS", "0");
    assert!(matches!(error(zero), SuvError::Invalid { .. }));
    let none = base().text(0x0054_1102, "CS", "NONE");
    assert!(matches!(
        error(none),
        SuvError::UnsupportedDecayCorrection(_)
    ));
    let counts = base().text(0x0054_1001, "CS", "CNTS");
    assert!(matches!(error(counts), SuvError::Missing(_)));
    // An hour after the scan would otherwise become 23 hours of decay.
    let late = error(pet("020000"));
    assert!(matches!(late, SuvError::ImplausibleInjectionTime { .. }));
    let rewritten = base().text(0x0008_0031, "TM", "120000");
    let file = open(&rewritten, EXPLICIT);
    assert!(matches!(
        file.suv_factor(),
        Err(SuvError::SeriesAfterAcquisition)
    ));
    assert!(file.suv_factor_at(file.acquisition_time().unwrap()).is_ok());
}

// ------------------------------------------------------------- codecs

fn signed_bits(v: u16, bits: u32) -> f32 {
    f32::from((v << (16 - bits)) as i16 >> (16 - bits))
}

#[test]
fn rle_gray_and_colour() {
    let values = ramp(20, 13, u16::MAX);
    let bytes = |shift: u32| {
        values
            .iter()
            .map(|v| (v >> shift) as u8)
            .collect::<Vec<_>>()
    };
    let set = gray16(13, 20, 16, true).fragments(vec![], vec![rle_frame(&[bytes(8), bytes(0)])]);
    let expected: Vec<_> = values.iter().map(|v| signed_bits(*v, 16)).collect();
    assert_eq!(gray(&decode(&set, RLE)), expected);

    let set = color8(1, 2, "RGB", 0).fragments(
        vec![],
        vec![rle_frame(&[vec![1, 4], vec![2, 5], vec![3, 6]])],
    );
    assert_eq!(rgba(&decode(&set, RLE)), [1, 2, 3, 255, 4, 5, 6, 255]);
}

#[test]
fn jpeg_lossless_every_predictor_with_sign() {
    for predictor in 1..=7 {
        for bits in [8, 10, 12, 16] {
            let max = ((1u32 << bits) - 1) as u16;
            let values = ramp(33, 17, max);
            let stream = jpeg(&values, 33, 1, bits as i32, JpegKind::Lossless(predictor));
            for signed in [false, true] {
                let set =
                    gray16(17, 33, bits as u16, signed).fragments(vec![], vec![stream.clone()]);
                let expected: Vec<_> = values
                    .iter()
                    .map(|v| {
                        if signed {
                            signed_bits(*v, bits)
                        } else {
                            f32::from(*v)
                        }
                    })
                    .collect();
                assert_eq!(
                    gray(&decode(&set, JPEG_LOSSLESS)),
                    expected,
                    "{predictor} {bits}"
                );
            }
        }
    }
}

#[test]
fn jpeg_12_bit_extended() {
    let values = ramp(40, 24, 4095);
    let stream = jpeg(&values, 40, 1, 12, JpegKind::Lossy(98));
    let check = |stream: Vec<u8>| {
        let set = gray16(24, 40, 12, false).fragments(vec![], vec![stream]);
        let frame = decode(&set, JPEG_EXTENDED);
        for (a, b) in gray(&frame).iter().zip(&values) {
            assert!((a - f32::from(*b)).abs() < 40.0, "{a} {b}");
        }
    };
    check(stream.clone());
    // Written by some modalities: spectral range 0 to 0 in the scan header.
    let mut bad = stream.clone();
    let scan = bad.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    assert_eq!(bad[scan + 7..scan + 10], [0, 63, 0]);
    bad[scan + 8] = 0;
    check(bad);
    // Cut off in the middle: an error, not an image that is partly gray.
    let half = stream[..stream.len() / 2].to_vec();
    let set = gray16(24, 40, 12, false).fragments(vec![], vec![half]);
    let e = open(&set, JPEG_EXTENDED).decode_frame(0).unwrap_err();
    assert!(matches!(e, DicomError::Codec { .. }), "{e}");
}

#[test]
fn jpeg_baseline_colour_follows_header_then_stream() {
    let rgb: Vec<u16> = [200u16, 40, 90].repeat(16 * 16);
    let stream = jpeg(&rgb, 16, 3, 8, JpegKind::Lossy(100));
    // The stream is subsampled YCbCr, so even a file that says RGB is converted.
    for photometric in ["YBR_FULL_422", "RGB"] {
        let set = color8(16, 16, photometric, 0).fragments(vec![], vec![stream.clone()]);
        let frame = decode(&set, JPEG_BASELINE);
        for p in rgba(&frame).as_chunks::<4>().0 {
            let near = p
                .iter()
                .zip([200, 40, 90, 255])
                .all(|(a, b)| a.abs_diff(b) <= 2);
            assert!(near, "{p:?}");
        }
    }
}

#[test]
fn jpeg_ls_gray_and_interleaving() {
    let values = ramp(30, 11, 4095);
    let info = |bits, components| charls::FrameInfo {
        width: 30,
        height: 11,
        bits_per_sample: bits,
        component_count: components,
    };
    let stream = charls::CharLS::default()
        .encode(info(12, 1), 0, &le_bytes(&values))
        .unwrap();
    let set = gray16(11, 30, 12, true).fragments(vec![], vec![stream]);
    let expected: Vec<_> = values.iter().map(|v| signed_bits(*v, 12)).collect();
    assert_eq!(gray(&decode(&set, JPEG_LS)), expected);

    let rgb: Vec<u8> = (0..30 * 11 * 3).map(|i| (i % 251) as u8).collect();
    let planes: Vec<u8> = (0..3)
        .flat_map(|c| rgb.iter().skip(c).step_by(3).copied())
        .collect();
    let expected: Vec<u8> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    use charls::InterleaveMode as Mode;
    for (mode, source) in [
        (Mode::None, &planes),
        (Mode::Line, &rgb),
        (Mode::Sample, &rgb),
    ] {
        let mut encoder = charls::CharLS::default();
        encoder.set_interleave_mode(mode).unwrap();
        let stream = encoder.encode(info(8, 3), 0, source).unwrap();
        let set = color8(11, 30, "RGB", 0).fragments(vec![], vec![stream]);
        assert_eq!(rgba(&decode(&set, JPEG_LS)), expected, "{mode:?}");
    }
}

fn jpeg_2000(planes: &[Vec<i32>], width: u32, bits: u32, signed: bool) -> Vec<u8> {
    let height = planes[0].len() as u32 / width;
    let mut core = openjp2::CoreImage::new();
    core.x1 = width;
    core.y1 = height;
    assert!(core.alloc_comps(planes.len() as u32));
    for (component, plane) in core.comps_mut().unwrap().iter_mut().zip(planes) {
        component.dx = 1;
        component.dy = 1;
        component.prec = bits;
        component.sgnd = signed.into();
        component.set_dims(width, height);
        component.data = plane.clone();
    }
    openjp2::Image::from_core_image(core)
        .encode(openjp2::EncodeParameters::new().num_resolutions(3))
        .unwrap()
}

/// 8 x 8 signed 16-bit samples, `i * 900 - 30000`, encoded with the C library
/// OpenJPEG. The encoder of openjp2 0.7.2 drops the sign of 16-bit input.
fn signed_jpeg_2000() -> Vec<u8> {
    let hex = concat!(
        "ff4fff51002900000000000800000008000000000000000000000008000000080000000000000000",
        "00018f0101ff52000c00000001000004040001ff5c00044080ff6400250001437265617465642062",
        "79204f70656e4a5045472076657273696f6e20322e352e34ff90000a0000000000810001ff93cffc",
        "31bc10dc423d1b54ede73c8ca0f1960dcf91a106f410165787964a333147de8d4ec31587e8d28aa4",
        "d4a540a61dd98b6867e9c80608e35166879f42df3dcd55a2fbfe872626738a3e86784d7261080510",
        "65b13200a18286947f5ae0842d25b5d5c2f27d89d700e1b0d86c361b0d86bf1a5fffd9",
    );
    let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).unwrap() as u8).collect();
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|d| d[0] << 4 | d[1])
        .collect()
}

#[test]
fn jpeg_2000_gray_and_colour() {
    let expected: Vec<_> = (0..64).map(|i| (i * 900 - 30000) as f32).collect();
    let set = gray16(8, 8, 16, true).fragments(vec![], vec![signed_jpeg_2000()]);
    assert_eq!(gray(&decode(&set, JPEG_2000)), expected);
    // The header decides about the sign even if the stream disagrees.
    let values = ramp(40, 32, 65535);
    let stream = jpeg_2000(
        &[values.iter().map(|v| i32::from(*v)).collect()],
        40,
        16,
        false,
    );
    for signed in [true, false] {
        let set = gray16(32, 40, 16, signed).fragments(vec![], vec![stream.clone()]);
        let expected: Vec<_> = values
            .iter()
            .map(|v| {
                if signed {
                    signed_bits(*v, 16)
                } else {
                    f32::from(*v)
                }
            })
            .collect();
        assert!(gray(&decode(&set, JPEG_2000)) == expected, "{signed}");
    }
    let planes: Vec<Vec<i32>> = (1..4)
        .map(|c| (0..64 * 64).map(|i| i * c % 256).collect())
        .collect();
    let stream = jpeg_2000(&planes, 64, 8, false);
    let expected: Vec<u8> = (0..64 * 64)
        .flat_map(|i| {
            [
                planes[0][i] as u8,
                planes[1][i] as u8,
                planes[2][i] as u8,
                255,
            ]
        })
        .collect();
    for photometric in ["YBR_RCT", "RGB"] {
        let set = color8(64, 64, photometric, 0).fragments(vec![], vec![stream.clone()]);
        assert_eq!(rgba(&decode(&set, JPEG_2000)), expected, "{photometric}");
    }
}

#[test]
fn frames_split_over_fragments() {
    let frames: Vec<_> = (1..4u16).map(|n| ramp(16, 16, 1000 * n)).collect();
    let mut fragments = Vec::new();
    let mut table = Vec::new();
    let mut offset = 0;
    for (n, values) in frames.iter().enumerate() {
        table.push(offset);
        let stream = jpeg(values, 16, 1, 16, JpegKind::Lossless(1));
        for part in stream.chunks((stream.len() / (n + 1) + 1).next_multiple_of(2)) {
            fragments.push(part.to_vec());
            offset += part.len().next_multiple_of(2) as u32 + 8;
        }
    }
    assert!(fragments.len() > 3);
    // With a table, without one, and with a wrong one.
    for table in [table, vec![], vec![0, 2, 4]] {
        let set = gray16(16, 16, 16, false)
            .text(0x0028_0008, "IS", "3")
            .fragments(table, fragments.clone());
        let file = open(&set, JPEG_LOSSLESS);
        for (i, values) in frames.iter().enumerate() {
            let expected: Vec<_> = values.iter().map(|v| f32::from(*v)).collect();
            assert_eq!(gray(&file.decode_frame(i as u32).unwrap()), expected);
        }
    }
    // Nothing marks the start of an RLE frame.
    let set = gray16(16, 16, 16, false)
        .text(0x0028_0008, "IS", "2")
        .fragments(vec![], vec![vec![0; 4]; 3]);
    let e = open(&set, RLE).decode_frame(0).unwrap_err();
    assert!(matches!(
        e,
        DicomError::AmbiguousFragments {
            fragments: 3,
            frames: 2
        }
    ));
}

// ---------------------------------------------------- malformed input

#[test]
fn typed_errors() {
    assert!(matches!(
        DicomFile::from_bytes(vec![]),
        Err(DicomError::NotDicom)
    ));
    assert!(matches!(
        DicomFile::from_bytes(vec![7; 500]),
        Err(DicomError::NotDicom)
    ));
    let set = gray16(2, 2, 16, false).put(PIXELS, "OW", words(&[1, 2, 3]));
    let short = open(&set, EXPLICIT);
    assert!(matches!(
        short.decode_frame(0),
        Err(DicomError::Truncated {
            needed: 8,
            available: 6
        })
    ));
    let none = open(&gray16(2, 2, 16, false), EXPLICIT);
    assert_eq!(none.frame_count(), 0);
    assert!(matches!(none.decode_frame(0), Err(DicomError::NoPixelData)));
    let mpeg = gray16(2, 2, 16, false).fragments(vec![], vec![vec![0; 4]]);
    assert!(matches!(
        open(&mpeg, "1.2.840.10008.1.2.4.102").decode_frame(0),
        Err(DicomError::UnsupportedTransferSyntax(_))
    ));
    // The stream is a different size from the header.
    let stream = jpeg(&ramp(8, 8, 255), 8, 1, 16, JpegKind::Lossless(1));
    let set = gray16(8, 9, 16, false).fragments(vec![], vec![stream]);
    assert!(matches!(
        open(&set, JPEG_LOSSLESS).decode_frame(0),
        Err(DicomError::CodestreamMismatch { .. })
    ));
}

#[test]
fn huge_claims_do_not_allocate() {
    // 65535 x 65535 pixels from a few bytes of compressed data.
    for ts in [RLE, JPEG_BASELINE, JPEG_LS, JPEG_2000] {
        let set = gray16(65535, 65535, 16, false).fragments(vec![], vec![vec![0; 100]]);
        assert!(open(&set, ts).decode_frame(0).is_err());
    }
    // An element that claims 4 GB.
    let mut raw = vec![0x10, 0, 0x10, 0, b'O', b'B', 0, 0];
    raw.extend(0xFFFF_FFF0u32.to_le_bytes());
    let set = DataSet::default().put(0x0010_0010, "OB", Value::Raw(raw));
    let e = DicomFile::from_bytes(set.file(EXPLICIT)).err().unwrap();
    assert!(matches!(e, DicomError::Malformed { .. }), "{e}");
}

#[test]
fn deep_nesting_is_an_error() {
    let mut raw = Vec::new();
    for _ in 0..100_000 {
        raw.extend([0x40, 0, 0x30, 0xA7, b'S', b'Q', 0, 0, 255, 255, 255, 255]);
        raw.extend([0xFE, 0xFF, 0, 0xE0, 255, 255, 255, 255]);
    }
    let set = DataSet::default().put(0x0040_A730, "SQ", Value::Raw(raw));
    let e = DicomFile::from_bytes(set.file(EXPLICIT)).err().unwrap();
    assert!(matches!(e, DicomError::Malformed { .. }), "{e}");
}

#[test]
fn undefined_length_un_does_not_hide_the_rest() {
    // An implicit VR sequence inside an explicit VR file, PS3.5 6.2.2.
    let mut raw = vec![0x09, 0, 0x10, 0x10, b'U', b'N', 0, 0, 255, 255, 255, 255];
    raw.extend([0xFE, 0xFF, 0, 0xE0, 255, 255, 255, 255]);
    raw.extend([0x09, 0, 0x11, 0x10, 4, 0, 0, 0, 1, 2, 3, 4]);
    raw.extend([0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0]);
    raw.extend([0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    let set = gray16(1, 1, 16, false)
        .put(0x0009_1010, "UN", Value::Raw(raw))
        .text(0x0010_0010, "PN", "A^B")
        .put(PIXELS, "OW", words(&[7]));
    let file = open(&set, EXPLICIT);
    assert_eq!(file.metadata().patient_name.as_deref(), Some("A^B"));
    assert_eq!(gray(&file.decode_frame(0).unwrap()), [7.0]);
}

/// Touch everything a caller can reach.
fn exercise(bytes: Vec<u8>) {
    if let Ok(file) = DicomFile::from_bytes(bytes) {
        for frame in [0, 1, file.frame_count().saturating_sub(1)] {
            let _ = file.frame_info(frame);
            let _ = file.overlays(frame);
            let _ = file.decode_frame(frame);
            let _ = file.decode_stored(frame);
        }
        let _ = file.us_regions();
        let _ = file.suv_factor();
        let _ = file.acquisition_time();
    }
}

#[test]
fn damaged_files_never_panic() {
    let values = ramp(16, 16, 4095);
    let gray12 = || gray16(16, 16, 12, false);
    let bytes = |shift: u32| {
        values
            .iter()
            .map(|v| (v >> shift) as u8)
            .collect::<Vec<_>>()
    };
    let ls = charls::FrameInfo {
        width: 16,
        height: 16,
        bits_per_sample: 12,
        component_count: 1,
    };
    let ls = charls::CharLS::default()
        .encode(ls, 0, &le_bytes(&values))
        .unwrap();
    let j2k = jpeg_2000(
        &[values.iter().map(|v| i32::from(*v)).collect()],
        16,
        12,
        false,
    );
    let one = |stream: Vec<u8>| gray12().fragments(vec![0], vec![stream]);
    let files = [
        enhanced().file(EXPLICIT),
        enhanced().file(IMPLICIT),
        enhanced().file(BIG_ENDIAN),
        pet("231000").file(EXPLICIT),
        one(rle_frame(&[bytes(8), bytes(0)])).file(RLE),
        one(jpeg(&values, 16, 1, 12, JpegKind::Lossy(90))).file(JPEG_EXTENDED),
        one(jpeg(&values, 16, 1, 12, JpegKind::Lossless(1))).file(JPEG_LOSSLESS),
        one(ls).file(JPEG_LS),
        one(j2k).file(JPEG_2000),
    ];
    // Small xorshift generator, so that failures can be repeated.
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize
    };
    for file in files {
        for end in (0..file.len()).step_by(7) {
            exercise(file[..end].to_vec());
        }
        for _ in 0..400 {
            let mut bytes = file.clone();
            for _ in 0..1 + next() % 4 {
                let at = 132 + next() % (bytes.len() - 132);
                bytes[at] = [0, 0xFF, 0x7F, next() as u8][next() % 4];
            }
            exercise(bytes);
        }
    }
}

#[test]
fn files_are_shareable_between_threads() {
    fn check<T: Send + Sync>() {}
    check::<DicomFile>();
}

#[test]
fn text_with_code_extensions_and_unknown_character_sets() {
    let name = |set: &str, bytes: &[u8]| {
        let ds = gray16(1, 1, 16, false)
            .text(0x0008_0005, "CS", set)
            .put(0x0010_0010, "PN", Value::Bytes(bytes.to_vec()))
            .put(PIXELS, "OW", words(&[0]));
        [EXPLICIT, IMPLICIT, BIG_ENDIAN].map(|ts| open(&ds, ts).metadata().patient_name.clone())
    };
    // PS3.5 annex H.3.1, example 1.
    let japanese = b"Yamada^Tarou=\x1b$B;3ED\x1b(B^\x1b$BB@O:\x1b(B";
    let expected = Some("Yamada^Tarou=\u{5C71}\u{7530}^\u{592A}\u{90CE}".to_owned());
    assert_eq!(
        name("\\ISO 2022 IR 87", japanese),
        [(); 3].map(|()| expected.clone())
    );
    // Latin alphabet no. 5, which dicom-rs does not know.
    let expected = Some("\u{15E}ahin".to_owned());
    assert_eq!(
        name("ISO_IR 148", b"\xDEahin "),
        [(); 3].map(|()| expected.clone())
    );
    // Escape sequences cut short, and a set nobody knows.
    for bytes in [
        &b"\x1b"[..],
        b"\x1b$",
        b"\x1b$)C\xFB",
        b"\x1b$B;",
        b"\x1b$(Dm",
    ] {
        name("\\ISO 2022 IR 149", bytes);
        name("ISO_IR 99999", bytes);
    }
}

#[test]
fn known_attributes_stored_as_un_are_used() {
    let ds = gray16(1, 1, 16, false)
        .put(0x0028_1052, "UN", Value::Bytes(b"-5".to_vec()))
        .put(0x0028_1053, "UN", Value::Bytes(b"2 ".to_vec()))
        .put(PIXELS, "OW", words(&[10]));
    assert_eq!(gray(&decode(&ds, EXPLICIT)), [15.0]);
}

#[test]
fn jpeg_2000_cut_short_is_an_error() {
    let values = ramp(64, 64, 4095);
    let stream = jpeg_2000(
        &[values.iter().map(|v| i32::from(*v)).collect()],
        64,
        16,
        false,
    );
    for keep in [stream.len() / 2, stream.len() - 20, 60, 4] {
        let ds = gray16(64, 64, 16, false).fragments(vec![], vec![stream[..keep].to_vec()]);
        assert!(open(&ds, JPEG_2000).decode_frame(0).is_err(), "{keep}");
    }
}

// ------------------------------------------------------ stored samples

/// Write what `decode_stored` returns into an uncompressed file.
fn transcode(set: &DataSet, ts: &str) -> (StoredFrame, DicomFile) {
    let stored = open(set, ts).decode_stored(0).unwrap();
    let i = stored.image;
    let term = i.photometric.defined_term().unwrap();
    let vr = if i.bits_allocated == 8 { "OB" } else { "OW" };
    let out = set
        .clone()
        .text(0x0028_0004, "CS", term)
        .us(0x0028_0006, u16::from(i.planar))
        .us(0x0028_0100, i.bits_allocated as u16)
        .us(0x0028_0101, i.bits_stored as u16)
        .us(0x0028_0102, i.high_bit as u16)
        .us(0x0028_0103, u16::from(i.signed))
        .put(PIXELS, vr, Value::Bytes(stored.data.clone()));
    let file = open(&out, EXPLICIT);
    (stored, file)
}

#[test]
fn stored_samples_are_neither_rescaled_nor_dirty() {
    // 12 bits at bits 2..=13 with rubbish around them; -1, -2048 and 2047.
    let set = gray16(1, 3, 12, true)
        .us(0x0028_0102, 13)
        .text(0x0028_1052, "DS", "-10")
        .text(0x0028_1053, "DS", "2")
        .put(PIXELS, "OW", words(&[0xFFFF, 0xE001, 0x1FFC]));
    for ts in [EXPLICIT, IMPLICIT, BIG_ENDIAN, DEFLATED] {
        let (stored, again) = transcode(&set, ts);
        assert_eq!(stored.data, [0xFF, 0xFF, 0x00, 0xF8, 0xFF, 0x07], "{ts}");
        assert_eq!((stored.image.bits_stored, stored.image.high_bit), (12, 11));
        assert!(stored.image.signed && !stored.drops_overlay);
        assert_eq!(
            gray(&again.decode_frame(0).unwrap()),
            [-12.0, -4106.0, 4084.0]
        );
    }
}

#[test]
fn stored_samples_of_other_cells() {
    let bits = gray16(1, 5, 1, false).us(0x0028_0100, 1).put(
        PIXELS,
        "OB",
        Value::Bytes(vec![0b0001_0011]),
    );
    let (stored, _) = transcode(&bits, EXPLICIT);
    assert_eq!(stored.data, [1, 1, 0, 0, 1]);
    assert_eq!(
        (stored.image.bits_allocated, stored.image.bits_stored),
        (8, 1)
    );

    let wide = gray16(1, 1, 32, true).us(0x0028_0100, 32).put(
        PIXELS,
        "OW",
        Value::Bytes(vec![1, 2, 3, 0x84]),
    );
    assert_eq!(transcode(&wide, EXPLICIT).0.data, [1, 2, 3, 0x84]);

    let float = gray16(1, 1, 32, true).us(0x0028_0100, 32).put(
        0x7FE0_0008,
        "OF",
        Value::Bytes(1f32.to_le_bytes().to_vec()),
    );
    assert!(matches!(
        open(&float, EXPLICIT).decode_stored(0),
        Err(DicomError::Unsupported(_))
    ));

    // An overlay in bit 15 of the cells is announced.
    let overlay = gray16(1, 1, 12, false)
        .us(0x6000_0010, 1)
        .us(0x6000_0011, 1)
        .us(0x6000_0100, 16)
        .us(0x6000_0102, 15)
        .put(PIXELS, "OW", words(&[0x8001]));
    let (stored, _) = transcode(&overlay, EXPLICIT);
    assert_eq!(stored.data, [1, 0]);
    assert!(stored.drops_overlay);
}

#[test]
fn stored_colour_is_by_pixel_and_not_converted() {
    let planar = color8(1, 2, "RGB", 1).put(PIXELS, "OB", Value::Bytes(vec![1, 4, 2, 5, 3, 6]));
    let (stored, _) = transcode(&planar, EXPLICIT);
    assert_eq!(stored.data, [1, 2, 3, 4, 5, 6]);
    assert!(!stored.image.planar);

    let sub = color8(1, 2, "YBR_FULL_422", 0).put(PIXELS, "OB", Value::Bytes(vec![76, 0, 85, 255]));
    let (stored, again) = transcode(&sub, EXPLICIT);
    assert_eq!(stored.data, [76, 85, 255, 0, 85, 255]);
    assert_eq!(stored.image.photometric, Photometric::YbrFull);
    let expected = decode(&sub, EXPLICIT);
    assert_eq!(rgba(&again.decode_frame(0).unwrap()), rgba(&expected));

    // The palette index is kept, not the colour.
    let palette = gray16(1, 2, 8, false)
        .us(0x0028_0100, 8)
        .text(0x0028_0004, "CS", "PALETTE COLOR")
        .put(PIXELS, "OB", Value::Bytes(vec![7, 200]));
    let (stored, _) = transcode(&palette, EXPLICIT);
    assert_eq!(stored.data, [7, 200]);
    assert_eq!(stored.image.photometric, Photometric::Palette);
}

#[test]
fn compressed_files_transcode_to_the_same_image() {
    let samples = ramp(16, 8, 255);
    let rgb: Vec<u16> = samples.iter().flat_map(|v| [*v, 255 - *v, 7]).collect();
    let jpeg_colour = color8(8, 16, "YBR_FULL_422", 0)
        .fragments(vec![], vec![jpeg(&rgb, 16, 3, 8, JpegKind::Lossy(90))]);
    let bytes: Vec<u8> = samples.iter().map(|v| *v as u8).collect();
    let rle_colour = color8(8, 16, "RGB", 0).fragments(
        vec![],
        vec![rle_frame(&[bytes.clone(), vec![9; 128], bytes])],
    );
    let lossless = gray16(8, 16, 12, true)
        .text(0x0028_1052, "DS", "-1024")
        .text(0x0028_1053, "DS", "1")
        .fragments(
            vec![],
            vec![jpeg(&ramp(16, 8, 4095), 16, 1, 12, JpegKind::Lossless(1))],
        );
    for (set, ts) in [
        (jpeg_colour, JPEG_BASELINE),
        (rle_colour, RLE),
        (lossless, JPEG_LOSSLESS),
    ] {
        let expected = decode(&set, ts);
        let (_, again) = transcode(&set, ts);
        assert_eq!(
            again.decode_frame(0).unwrap().pixels,
            expected.pixels,
            "{ts}"
        );
    }
}

// --------------------------------------------------------- ultrasound

/// A region; `units` and `deltas` are `[x, y]`.
fn region(format: u16, bounds: [u32; 4], flags: u32, units: [u16; 2], deltas: [f64; 2]) -> DataSet {
    let ul = |v: u32| Value::U16(vec![v as u16, (v >> 16) as u16]);
    let fd = |v: f64| Value::Bytes(v.to_le_bytes().to_vec());
    let mut set = DataSet::default()
        .us(0x0018_6012, format)
        .us(0x0018_6014, 1)
        .put(0x0018_6016, "UL", ul(flags))
        .us(0x0018_6024, units[0])
        .us(0x0018_6026, units[1])
        .put(0x0018_602C, "FD", fd(deltas[0]))
        .put(0x0018_602E, "FD", fd(deltas[1]));
    for (tag, v) in (0x0018_6018..).step_by(2).zip(bounds) {
        set = set.put(tag, "UL", ul(v));
    }
    set
}

fn regions(items: Vec<DataSet>) -> Vec<UsRegion> {
    let set = gray16(1, 1, 16, false)
        .seq(0x0018_6011, items)
        .put(PIXELS, "OW", words(&[0]));
    let file = open(&set, EXPLICIT);
    // The calibration must not leak into the frame.
    assert_eq!(file.decode_frame(0).unwrap().pixel_spacing, None);
    file.us_regions()
}

#[test]
fn ultrasound_regions_keep_their_own_scale() {
    let doppler_reference = region(3, [10, 60, 99, 89], 4, [4, 7], [0.01, -0.5])
        .put(
            0x0018_6020,
            "SL",
            Value::Bytes((-5i32).to_le_bytes().to_vec()),
        )
        .put(
            0x0018_6022,
            "SL",
            Value::Bytes(15i32.to_le_bytes().to_vec()),
        )
        .put(0x0018_6028, "FD", Value::Bytes(0f64.to_le_bytes().to_vec()))
        .put(
            0x0018_602A,
            "FD",
            Value::Bytes(1.5f64.to_le_bytes().to_vec()),
        );
    let found = regions(vec![
        region(1, [10, 5, 49, 44], 0, [3, 3], [0.02, -0.03]),
        region(1, [50, 5, 99, 44], 0, [3, 3], [0.05, 0.05]),
        doppler_reference,
    ]);
    let at = |c, r| us_region_at(&found, c, r);
    let near = |found: Option<[f64; 2]>, expected: [f64; 2]| {
        found.is_some_and(|f| (0..2).all(|i| (f[i] - expected[i]).abs() < 1e-12))
    };
    // Both corners belong to a region.
    for (c, r) in [(10, 5), (49, 44)] {
        let (region, mm) = at(c, r).unwrap();
        assert_eq!(region, &found[0]);
        assert!(near(mm, [0.2, 0.3]), "{mm:?}");
    }
    assert!(near(at(50, 5).unwrap().1, [0.5, 0.5]));
    assert_eq!(at(9, 5), None);
    assert_eq!(at(10, 45), None);

    let (doppler, mm) = at(10, 60).unwrap();
    assert_eq!(mm, None);
    assert_eq!(doppler.spatial_format, UsSpatialFormat::Spectral);
    assert_eq!(doppler.units, [UsUnit::Second, UsUnit::CentimetrePerSecond]);
    assert_eq!(doppler.deltas, [Some(0.01), Some(-0.5)]);
    assert_eq!(doppler.reference_pixel, Some([-5, 15]));
    assert_eq!(doppler.reference_values, [Some(0.0), Some(1.5)]);
    assert_eq!((doppler.data_type, doppler.flags), (Some(1), Some(4)));
}

#[test]
fn ultrasound_regions_without_millimetres() {
    let all = [0, 0, 9, 9];
    let good = region(1, all, 0, [3, 3], [0.1, 0.1]);
    for bad in [
        good.clone().without(0x0018_602C),
        good.clone().without(0x0018_6024),
        good.clone().without(0x0018_6012),
        region(1, all, 0, [3, 4], [0.1, 0.1]),
        region(2, all, 0, [3, 3], [0.1, 0.1]),
        region(1, all, 0, [3, 3], [0.0, 0.1]),
        region(1, all, 0, [3, 3], [0.1, f64::NAN]),
        region(1, all, 0, [3, 3], [f64::MAX, 0.1]),
    ] {
        let found = regions(vec![bad]);
        let (_, mm) = us_region_at(&found, 5, 5).unwrap();
        assert_eq!(mm, None, "{found:?}");
    }
    // Without usable bounds a region covers nothing, but is still listed.
    for bad in [
        good.clone().without(0x0018_601E),
        region(1, [5, 0, 4, 9], 0, [3, 3], [0.1, 0.1]),
        DataSet::default(),
    ] {
        let found = regions(vec![bad]);
        assert_eq!((found.len(), found[0].bounds), (1, None));
        assert_eq!(us_region_at(&found, 5, 5), None);
    }
}

#[test]
fn overlapping_ultrasound_regions() {
    let of = |flags, mm| region(1, [0, 0, 9, 9], flags, [3, 3], [mm, mm]);
    let mm = |items| {
        let found = regions(items);
        let (region, mm) = us_region_at(&found, 5, 5).unwrap();
        (region.flags.unwrap(), mm)
    };
    // Bit 0 set means low priority.
    assert_eq!(mm(vec![of(1, 0.1), of(0, 0.2)]), (0, Some([2.0, 2.0])));
    assert_eq!(mm(vec![of(0, 0.2), of(1, 0.1)]), (0, Some([2.0, 2.0])));
    // The same priority and scale is no conflict, another scale is.
    assert_eq!(mm(vec![of(2, 0.2), of(0, 0.2)]), (2, Some([2.0, 2.0])));
    assert_eq!(mm(vec![of(2, 0.2), of(0, 0.1)]), (2, None));
}

/// Mammograms name their view by a code.
#[test]
fn the_view_of_a_mammogram_has_a_short_name() {
    let base = gray16(1, 1, 16, false).put(PIXELS, "OW", words(&[0]));
    let view = |code: &str, meaning: &str| {
        let item =
            DataSet::default()
                .text(0x0008_0100, "SH", code)
                .text(0x0008_0104, "LO", meaning);
        let set = base.clone().text(0x0020_0062, "CS", "R");
        let file = open(&set.seq(0x0054_0220, vec![item]), EXPLICIT);
        let m = file.metadata();
        (m.laterality, m.projection.clone())
    };
    let short = |text: &str| (Some('R'), Some(text.to_owned()));
    assert_eq!(view("R-10242", "cranio-caudal"), short("CC"));
    assert_eq!(view("399368009", "medio-lateral oblique"), short("MLO"));
    assert_eq!(view("R-99999", "tangential"), short("tangential"));
    let plain = open(&base, EXPLICIT);
    let m = plain.metadata();
    assert_eq!((m.laterality, m.projection.as_deref()), (None, None));
}

/// The corners and edges in a file are counted from 1, the row before the column.
#[test]
fn shutters_of_files() {
    let base = gray16(4, 6, 16, false).put(PIXELS, "OW", words(&[7; 24]));
    let free = |set: &DataSet, frame| {
        let file = open(set, EXPLICIT);
        let shutter = file.shutter(frame).unwrap().expect("a shutter");
        let image = file.image().unwrap();
        let cover = Cover::new(&shutter, [image.columns, image.rows], 1.0).unwrap();
        // The values are those of the file.
        assert!(
            gray(&file.decode_frame(frame).unwrap())
                .iter()
                .all(|v| *v == 7.0)
        );
        let cover = &cover;
        let row = |y| (0..6).filter(move |x| !cover.hides([f64::from(*x), f64::from(y)]));
        (0..4).map(|y| row(y).collect()).collect::<Vec<Vec<i32>>>()
    };
    assert_eq!(open(&base, EXPLICIT).shutter(0).unwrap(), None);
    let edges = |set: DataSet| {
        set.text(0x0018_1602, "IS", "2")
            .text(0x0018_1604, "IS", "5")
            .text(0x0018_1606, "IS", "2")
            .text(0x0018_1608, "IS", "3")
    };
    let rect = edges(base.clone()).text(0x0018_1600, "CS", "RECTANGULAR");
    let middle = vec![vec![], vec![1, 2, 3, 4], vec![1, 2, 3, 4], vec![]];
    assert_eq!(free(&rect, 0), middle);
    // Row 2, column 5, and a radius of one pixel.
    let circle = base
        .clone()
        .text(0x0018_1600, "CS", "CIRCULAR")
        .text(0x0018_1610, "IS", "2\\5")
        .text(0x0018_1612, "IS", "1")
        .us(0x0018_1622, 0xFFFF);
    assert_eq!(free(&circle, 0), [vec![4], vec![3, 4, 5], vec![4], vec![]]);
    let white = open(&circle, EXPLICIT).shutter(0).unwrap().unwrap();
    assert_eq!(white.gray, 255);
    // Both, and a triangle too.
    let both = edges(circle.clone()).text(0x0018_1600, "CS", "RECTANGULAR\\CIRCULAR");
    assert_eq!(free(&both, 0), [vec![], vec![3, 4], vec![4], vec![]]);
    let three = both
        .text(0x0018_1600, "CS", "RECTANGULAR\\CIRCULAR\\POLYGONAL")
        .text(0x0018_1620, "IS", "1\\5\\1\\6\\4\\6\\4\\5");
    assert_eq!(free(&three, 0), [vec![], vec![4], vec![4], vec![]]);

    // One of its own for the second frame.
    let two =
        gray16(4, 6, 16, false)
            .text(0x0028_0008, "IS", "2")
            .put(PIXELS, "OW", words(&[7; 48]));
    let item = |set: DataSet| DataSet::default().seq(0x0018_9472, vec![set]);
    let one = edges(DataSet::default()).text(0x0018_1600, "CS", "RECTANGULAR");
    let per_frame = two.seq(0x5200_9230, vec![DataSet::default(), item(one)]);
    assert_eq!(open(&per_frame, EXPLICIT).shutter(0).unwrap(), None);
    assert_eq!(free(&per_frame, 1), middle);

    // A bitmap in an overlay: what is set is covered.
    let bits = base
        .clone()
        .us(0x6000_0010, 4)
        .us(0x6000_0011, 6)
        .us(0x6000_0100, 1)
        .us(0x6000_0102, 0)
        .put(0x6000_3000, "OW", words(&[0b1111_1100_0001, 0]))
        .text(0x0018_1600, "CS", "BITMAP")
        .us(0x0018_1623, 0x6000);
    let all = vec![0, 1, 2, 3, 4, 5];
    let shown = [vec![1, 2, 3, 4, 5], vec![], all.clone(), all];
    assert_eq!(free(&bits, 0), shown);

    // Those that cannot be read say so, and the image is there all the same.
    for bad in [
        base.clone().text(0x0018_1600, "CS", "RECTANGULAR"),
        base.clone().text(0x0018_1600, "CS", "HEXAGONAL"),
        base.clone()
            .text(0x0018_1600, "CS", "BITMAP")
            .us(0x0018_1623, 0x6002),
        base.text(0x0018_1600, "CS", "POLYGONAL")
            .text(0x0018_1620, "IS", "1\\1\\2"),
    ] {
        let file = open(&bad, EXPLICIT);
        assert!(file.shutter(0).is_err());
        assert!(file.decode_frame(0).is_ok());
    }
}
