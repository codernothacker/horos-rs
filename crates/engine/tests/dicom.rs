//! [`DicomSource`] on small files made here, and on the public corpus when it is available.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use viewer_engine::*;
use viewer_types::{FrameRef, Pixels, VoiFunction};

/// Explicit VR little endian data set. Elements must be added in tag order.
#[derive(Clone, Default)]
struct Data(Vec<u8>);

impl Data {
    fn put(mut self, tag: u32, vr: &str, value: &[u8]) -> Self {
        let mut value = value.to_vec();
        if value.len() % 2 == 1 {
            value.push(if vr == "UI" { 0 } else { b' ' });
        }
        self.0.extend(((tag >> 16) as u16).to_le_bytes());
        self.0.extend((tag as u16).to_le_bytes());
        self.0.extend(vr.as_bytes());
        if matches!(vr, "OW" | "SQ" | "OB") {
            self.0.extend([0, 0]);
            self.0.extend((value.len() as u32).to_le_bytes());
        } else {
            self.0.extend((value.len() as u16).to_le_bytes());
        }
        self.0.extend(value);
        self
    }

    fn text(self, tag: u32, vr: &str, value: &str) -> Self {
        self.put(tag, vr, value.as_bytes())
    }

    fn us(self, tag: u32, value: u16) -> Self {
        self.put(tag, "US", &value.to_le_bytes())
    }

    fn item(self, tag: u32, item: Data) -> Self {
        self.items(tag, [item])
    }

    fn items(self, tag: u32, items: impl IntoIterator<Item = Data>) -> Self {
        let mut bytes = Vec::new();
        for item in items {
            bytes.extend([0xFE, 0xFF, 0x00, 0xE0]);
            bytes.extend((item.0.len() as u32).to_le_bytes());
            bytes.extend(item.0);
        }
        self.put(tag, "SQ", &bytes)
    }

    /// Image attributes of a 2 x 2 image with 16 bits, then the pixels.
    fn image(self, extra: impl Fn(Data) -> Data, pixels: &[u16]) -> Self {
        let set = self
            .us(0x0028_0002, 1)
            .text(0x0028_0004, "CS", "MONOCHROME2")
            .text(0x0028_0008, "IS", &(pixels.len() / 4).to_string())
            .us(0x0028_0010, 2)
            .us(0x0028_0011, 2);
        let bytes: Vec<u8> = pixels.iter().flat_map(|v| v.to_le_bytes()).collect();
        extra(set).put(0x7FE0_0010, "OW", &bytes)
    }

    fn save(self, name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let meta = Data::default().text(0x0002_0010, "UI", "1.2.840.10008.1.2.1");
        let mut bytes = vec![0; 128];
        bytes.extend(b"DICM");
        let length = (meta.0.len() as u32).to_le_bytes();
        bytes.extend(Data::default().put(0x0002_0000, "UL", &length).0);
        bytes.extend(meta.0);
        bytes.extend(self.0);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

fn bits(d: Data) -> Data {
    d.us(0x0028_0100, 16)
        .us(0x0028_0101, 16)
        .us(0x0028_0102, 15)
        .us(0x0028_0103, 0)
}

fn ct(name: &str, z: i32) -> PathBuf {
    Data::default()
        .text(0x0008_0060, "CS", "CT")
        .text(0x0010_0010, "PN", "Test^Phantom")
        .text(0x0018_0050, "DS", "2.5")
        .text(0x0020_000D, "UI", "1.2.3")
        .text(0x0020_0032, "DS", &format!("-10\\-20\\{z}"))
        .text(0x0020_0037, "DS", "1\\0\\0\\0\\1\\0")
        .text(0x0020_0052, "UI", "1.2.3.4")
        .image(
            |d| {
                bits(d.text(0x0028_0030, "DS", "0.75\\0.5"))
                    .text(0x0028_1050, "DS", "40\\-600")
                    .text(0x0028_1051, "DS", "400\\1500")
                    .text(0x0028_1052, "DS", "-1024")
                    .text(0x0028_1053, "DS", "1")
                    .text(0x0028_1055, "LO", "SOFT\\LUNG")
            },
            &[1024, 0, 1064, 2048],
        )
        .save(name)
}

/// PET whose factor to SUVbw is 0.001: 70 kg and 70 MBq, corrected to the injection.
fn pet(name: &str) -> PathBuf {
    let drug = Data::default().text(0x0018_1074, "DS", "70000000");
    let lut = Data::default()
        .put(0x0028_3002, "US", &[2, 0, 0, 0, 8, 0])
        .put(0x0028_3006, "OW", &[0, 0, 255, 0]);
    Data::default()
        .text(0x0008_0060, "CS", "PT")
        .text(0x0010_1030, "DS", "70")
        .image(
            |d| {
                bits(d)
                    .text(0x0028_1050, "DS", "5000.5")
                    .text(0x0028_1051, "DS", "10001")
                    .item(0x0028_3010, Data(lut.0.clone()))
            },
            &[0, 5000, 10000, 2000],
        )
        .splice(drug)
        .save(name)
}

impl Data {
    /// Puts the PET attributes, which come between the image attributes and the pixels.
    fn splice(mut self, drug: Data) -> Self {
        let pixels = self.0.split_off(self.0.len() - 12 - 8);
        self = self
            .item(0x0054_0016, drug)
            .text(0x0054_1001, "CS", "BQML")
            .text(0x0054_1102, "CS", "ADMIN");
        self.0.extend(pixels);
        self
    }
}

fn at(path: &Path, frame: u32) -> FrameRef {
    FrameRef {
        path: path.to_owned(),
        frame,
    }
}

fn gray(f: &LoadedFrame) -> &[f32] {
    match &f.frame.pixels {
        Pixels::Gray(v) => v,
        Pixels::Rgba8(_) => panic!("expected grayscale"),
    }
}

/// A made-up X-ray without a position. `more` comes before the attributes of the image.
fn x_ray(name: &str, animal: Option<&str>, more: impl Fn(Data) -> Data) -> FrameHeader {
    let mut set = Data::default().text(0x0008_0060, "CS", "DX");
    if let Some(kind) = animal {
        set = set.text(0x0010_2210, "CS", kind);
    }
    let path = more(set).image(bits, &[0, 1, 2, 3]).save(name);
    let frame = FrameRef { path, frame: 0 };
    DicomSource::default().header(&frame).unwrap()
}

/// Left, right, top and bottom.
fn edges(header: &FrameHeader, viewport: &Viewport) -> [String; 4] {
    let e = header_edge_labels(header, &viewport.view().unwrap());
    [e.left, e.right, e.top, e.bottom]
}

fn shown(rotation: f64, flip: bool, aspect: f64) -> Viewport {
    let mut v = Viewport::new(1, [500.0, 300.0]);
    v.set_image(ImageInfo {
        size: [2, 2],
        pixel_aspect: aspect,
        window: None,
        function: VoiFunction::Linear,
        lut_range: None,
        range: Some([0.0, 3.0]),
        usual: None,
        fractional: false,
    });
    if flip {
        v.apply(Command::FlipHorizontal);
    }
    v.apply(Command::Rotate(rotation));
    v
}

#[test]
fn letters_of_x_rays_follow_every_turn_and_flip() {
    // Right and bottom edge as stored, and all four by hand.
    for (value, stored) in [
        ("L\\F", ["R", "L", "H", "F"]),
        ("A\\F", ["P", "A", "H", "F"]),
        ("AL\\FP", ["PR", "AL", "HA", "FP"]),
        ("P\\FL", ["A", "P", "HR", "FL"]),
    ] {
        let header = x_ray("turns", None, |set| set.text(0x0020_0020, "CS", value));
        assert_eq!(header.geometry, None);
        for flip in [false, true] {
            let [mut left, mut right, mut top, mut bottom] = stored;
            if flip {
                (left, right) = (right, left);
            }
            for quarter in 0..4 {
                let turn = f64::from(quarter) * std::f64::consts::FRAC_PI_2;
                for (aspect, more) in [(1.0, 0.0), (0.5, 0.0), (1.0, 0.15), (2.0, -0.15)] {
                    let v = shown(turn + more, flip, aspect);
                    let expected = [left, right, top, bottom];
                    assert_eq!(
                        edges(&header, &v),
                        expected,
                        "{value} {flip} {quarter} {more}"
                    );
                }
                // A quarter turn clockwise.
                (top, right, bottom, left) = (left, top, right, bottom);
            }
        }
    }
}

#[test]
fn letters_between_the_edges_are_combined_or_left_out() {
    let header = |value: &str| x_ray("between", None, |set| set.text(0x0020_0020, "CS", value));
    // As for a calculated direction: 30 degrees clockwise.
    let v = shown(std::f64::consts::FRAC_PI_6, false, 1.0);
    assert_eq!(edges(&header("L\\F"), &v), ["RF", "LH", "HR", "FL"]);
    let v = shown(std::f64::consts::FRAC_PI_3, false, 1.0);
    assert_eq!(edges(&header("L\\F"), &v), ["FR", "HL", "RH", "LF"]);
    // The shares of A and L are not known.
    assert_eq!(edges(&header("AL\\F"), &v), [""; 4]);
}

#[test]
fn doubtful_letters_are_not_shown() {
    let none = |header: FrameHeader| {
        assert_eq!(header.sides, None);
        assert_eq!(edges(&header, &shown(0.0, false, 1.0)), [""; 4]);
    };
    for value in [
        "", "L", "\\F", "L\\", "L\\F\\H", "LR\\F", "ALP\\F", "LL\\F", "L\\R", "L\\L", "AL\\PF",
        "l\\f", "LE\\V", "RT\\CD", "CR\\V", "LAHF\\F", "X\\Y", "L/F",
    ] {
        none(x_ray("doubtful", None, |set| {
            set.text(0x0020_0020, "CS", value)
        }));
    }
    // Of an animal these are plantar and distal, or left and right of something else.
    for value in ["PL\\A", "R\\L", "L\\F"] {
        let animal = Some("QUADRUPED");
        none(x_ray("animal", animal, |set| {
            set.text(0x0020_0020, "CS", value)
        }));
    }
    let biped = x_ray("biped", Some("BIPED"), |set| {
        set.text(0x0020_0020, "CS", "L\\F")
    });
    assert!(biped.sides.is_some());
    // The side of the body that is shown says nothing about the edges.
    none(x_ray("laterality", None, |set| {
        set.text(0x0020_0060, "CS", "R")
            .text(0x0020_0062, "CS", "L")
    }));
    let both = x_ray("both", None, |set| {
        set.text(0x0020_0020, "CS", "P\\F")
            .text(0x0020_0062, "CS", "R")
    });
    let letters = ["P", "F"].map(String::from);
    assert_eq!(both.sides, Some(ImageSides::Letters(letters)));
}

#[test]
fn a_calculated_side_wins() {
    let with = |vectors: &str| {
        x_ray("wins", None, |set| {
            set.text(0x0020_0020, "CS", "L\\F")
                .text(0x0020_0037, "DS", vectors)
        })
    };
    let v = shown(0.0, false, 1.0);
    // No position, so there is no geometry, but the directions are known: sagittal.
    let header = with("0\\1\\0\\0\\0\\-1");
    assert_eq!(header.geometry, None);
    assert_eq!(edges(&header, &v), ["A", "P", "H", "F"]);
    for invalid in ["0\\0\\0\\0\\0\\0", "1\\0\\0\\1\\0\\0", "1\\0\\0"] {
        assert_eq!(edges(&with(invalid), &v), ["R", "L", "H", "F"], "{invalid}");
    }
}

#[test]
fn letters_of_single_frames() {
    let stated = |value: &str| {
        let item = Data::default().text(0x0020_0020, "CS", value);
        Data::default().item(0x0020_9450, item)
    };
    let path = Data::default()
        .text(0x0008_0060, "CS", "XA")
        .image(
            |set| {
                bits(set).item(0x5200_9229, stated("L\\F")).items(
                    0x5200_9230,
                    [stated("P\\F"), Data::default(), stated("Q\\F")],
                )
            },
            &[0; 12],
        )
        .save("frames");
    let source = DicomSource::default();
    let v = shown(0.0, false, 1.0);
    let of = |frame| {
        let path = path.clone();
        edges(&source.header(&FrameRef { path, frame }).unwrap(), &v)
    };
    assert_eq!(of(0), ["A", "P", "H", "F"]);
    assert_eq!(of(1), ["R", "L", "H", "F"]);
    // Its own value is unusable. That of the others is not taken for it.
    assert_eq!(of(2), [""; 4]);
}

#[test]
fn ct_header_and_pixels() {
    let path = ct("engine_ct.dcm", 30);
    let source = DicomSource::new(true);
    let h = source.header(&at(&path, 0)).unwrap();
    assert_eq!(h.unit, PixelUnit::Hounsfield);
    assert_eq!((h.width, h.height), (2, 2));
    assert_eq!(h.pixel_spacing, Some([0.5, 0.75]));
    assert_eq!((h.pixel_aspect, h.slice_thickness), (1.5, Some(2.5)));
    assert_eq!(h.geometry.unwrap().origin, [-10.0, -20.0, 30.0]);
    let names: Vec<_> = h.presets.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["SOFT", "LUNG"]);
    assert_eq!((h.presets[1].center, h.presets[1].width), (-600.0, 1500.0));
    let f = source
        .decode(&at(&path, 0), &CancelToken::default())
        .unwrap();
    assert_eq!(gray(&f), [0.0, -1024.0, 40.0, 1024.0]);
    assert_eq!((f.range, f.fractional), (Some([-1024.0, 1024.0]), false));
    assert_eq!(*f.header, h);
    assert!(source.header(&at(&path, 1)).is_err());
    let cancel = CancelToken::default();
    cancel.cancel();
    let cancelled = source.decode(&at(&path, 0), &cancel).unwrap_err();
    assert_eq!(cancelled, LoadError::Cancelled);
}

#[test]
fn pet_as_suv_and_as_stored() {
    let path = pet("engine_pet.dcm");
    let decode = |convert| {
        DicomSource::new(convert)
            .decode(&at(&path, 0), &CancelToken::default())
            .unwrap()
    };
    let suv = decode(true);
    assert_eq!(suv.header.unit, PixelUnit::SuvBodyWeight);
    assert_eq!(gray(&suv), [0.0, 5.0, 10.0, 2.0]);
    assert!(suv.fractional);
    assert!(suv.frame.voi_lut.is_none(), "its input is Bq/ml, not SUV");
    let w = suv.frame.default_window.unwrap();
    assert!((w.center - 5.0).abs() < 1e-9 && (w.width - 10.0).abs() < 1e-9);
    assert_eq!(suv.frame.voi_function, VoiFunction::LinearExact);
    assert!((suv.header.presets[0].width - 10.0).abs() < 1e-9);

    // The same from memory, for an image that is not on the disk.
    let source = DicomSource::new(true);
    let unsaved = source.decode_bytes(std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(gray(&unsaved), gray(&suv));
    assert_eq!(unsaved.header, suv.header);
    assert!(source.decode_bytes(vec![0; 200]).is_err());

    let stored = decode(false);
    assert_eq!(stored.header.unit, PixelUnit::Other("Bq/ml".into()));
    assert_eq!(gray(&stored)[1], 5000.0);
    assert!(stored.frame.voi_lut.is_some());
    let p = probe(&stored, [1.0, 0.0]).unwrap();
    assert_eq!(p.to_string(), "X: 1 Y: 0 Value: 5000 Bq/ml SUV: 5.00");
    // Both show the same grey.
    for i in 0..4 {
        let shade = |f: &LoadedFrame| {
            let w = f.frame.default_window.unwrap();
            w.apply(f.frame.voi_function, f64::from(gray(f)[i]))
                .unwrap()
        };
        assert!((shade(&suv) - shade(&stored)).abs() < 1e-6);
    }
}

#[test]
fn cine_attributes_and_pixel_aspect() {
    let clip = |d: Data| d.text(0x0008_0060, "CS", "US");
    let pixels = [0; 12];
    let path = clip(Data::default())
        .text(0x0018_1065, "DS", "0\\40\\60")
        .us(0x0018_1244, 1)
        .image(|d| bits(d.text(0x0028_0034, "IS", "4\\3")), &pixels)
        .save("engine_us.dcm");
    let source = DicomSource::default();
    let h = source.header(&at(&path, 2)).unwrap();
    assert_eq!(h.file.frame_count, 3);
    assert_eq!((h.file.cine.rate, h.file.cine.bounce), (Some(20.0), true));
    assert!((h.pixel_aspect - 4.0 / 3.0).abs() < 1e-12);
    assert!(h.geometry.is_none() && h.pixel_spacing.is_none());
    assert_eq!(h.unit, PixelUnit::Unspecified);

    let path = clip(Data::default().text(0x0008_0005, "CS", "ISO_IR 100"))
        .text(0x0018_1063, "DS", "33.333")
        .image(bits, &pixels)
        .save("engine_us2.dcm");
    let rate = source
        .header(&at(&path, 0))
        .unwrap()
        .file
        .cine
        .rate
        .unwrap();
    assert!((rate - 30.0).abs() < 0.01);
}

#[test]
fn series_from_files_with_one_missing() {
    let mut frames: Vec<FrameRef> = (0..4)
        .map(|i| at(&ct(&format!("engine_series_{i}.dcm"), 5 * i), 0))
        .collect();
    let missing = Path::new(env!("CARGO_TARGET_TMPDIR")).join("engine_late.dcm");
    let _ = std::fs::remove_file(&missing);
    frames.push(at(&missing, 0));
    let source = Arc::new(DicomSource::new(true));
    let l = FrameLoader::new(source, LoaderConfig::default(), || {}).unwrap();
    let s = l.open(frames);
    s.set_focus(Focus::frame(1));
    let wait = |condition: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(20), "timeout");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait(&|| s.frames_ready() == 4 && matches!(s.get(4), FrameStatus::Failed(_)));
    wait(&|| s.headers_done() == 5);
    assert_eq!(s.geometry().spacing_at(1), Some(5.0));
    // The file arrives late, for example from the network.
    ct("engine_late.dcm", 20);
    s.retry_all();
    wait(&|| s.frames_ready() == 5 && s.headers_done() == 5);
    assert_eq!(s.geometry().slices.iter().flatten().count(), 5);
}

fn find(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            find(&path, out);
        } else if path.metadata().is_ok_and(|m| m.len() < 20_000_000) {
            out.push(path);
        }
    }
}

/// Every readable file goes through the whole engine without a panic, and gives values that
/// agree with each other.
#[test]
fn corpus() {
    let Some(root) = std::env::var_os("VIEWER_CORPUS") else {
        eprintln!("notice: VIEWER_CORPUS is not set, the corpus test is skipped");
        return;
    };
    let mut files = Vec::new();
    find(&Path::new(&root).join("data"), &mut files);
    files.sort();
    assert!(!files.is_empty(), "no files in the corpus");
    let source = DicomSource::new(true);
    let (mut shown, mut failed, mut with_overlays) = (0, 0, 0);
    let mut stated = Vec::new();
    for path in &files {
        let frame = at(path, 0);
        let f = match source.decode(&frame, &CancelToken::default()) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("not shown: {}: {e:?}", path.display());
                failed += 1;
                continue;
            }
        };
        shown += 1;
        if let Some(e) = &f.overlay_error {
            eprintln!("overlay not shown: {}: {e}", path.display());
        }
        with_overlays += usize::from(f.overlay_image(1, [0; 3]).is_some());
        assert_eq!(source.header(&frame).unwrap(), *f.header, "{path:?}");
        assert_eq!(f.frame.pixel_spacing, f.header.pixel_spacing);
        let mut v = Viewport::new(f.header.file.frame_count as usize, [640.0, 480.0]);
        v.set_image(ImageInfo::of(&f));
        v.apply(Command::DragWindow { dx: 9.0, dy: -4.0 });
        v.apply(Command::ZoomAbout {
            factor: 1.5,
            anchor: [310.0, 250.0],
        });
        assert_eq!(v.windowing().is_some(), f.range.is_some(), "{path:?}");
        let middle = v.view().unwrap().center;
        assert!(probe(&f, middle).is_some(), "{path:?}");
        let input = AnnotationInput {
            header: &f.header,
            viewport: &v,
            identity: Identity::Hide,
        };
        assert!(
            !annotate(&AnnotationLayout::default(), &input)
                .bottom_left
                .is_empty()
        );
        if let Some(plane) = &f.header.geometry {
            let e = edge_labels(plane, &v.view().unwrap());
            assert!(!e.left.is_empty() && !e.top.is_empty(), "{path:?}");
        }
        if let Some(ImageSides::Letters(letters)) = &f.header.sides {
            let e = header_edge_labels(&f.header, &v.view().unwrap());
            assert_eq!([e.right, e.bottom], *letters, "{path:?}");
            stated.push(format!("{} {}", letters.join("/"), e.left + &e.top));
        }
    }
    eprintln!(
        "corpus: {shown} files shown, {failed} without a first frame, {with_overlays} with overlays"
    );
    eprintln!("sides from Patient Orientation: {stated:?}");
    assert!(with_overlays >= 2);
    // Read with pydicom: two X-rays with L/F, and three with R/F.
    stated.sort();
    assert_eq!(stated.join(","), "L/F RH,L/F RH,R/F LH,R/F LH,R/F LH");
    assert!(shown > failed);
}
