//! What sets repeated positions apart, from DICOM files written here. Every expected value is
//! one that this file wrote into a header.

use std::path::Path;
use std::sync::Arc;

use viewer_engine::{CancelToken, DicomSource, FrameHeader};
use viewer_mpr::*;
use viewer_types::FrameRef;

use crate::common::*;

/// Tag, VR and value of one element.
type Element = (u32, &'static str, Vec<u8>);

fn text(tag: u32, vr: &'static str, value: impl ToString) -> Element {
    (tag, vr, value.to_string().into_bytes())
}

fn doubles(tag: u32, values: &[f64]) -> Element {
    let bytes = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    (tag, "FD", bytes)
}

fn encode(mut elements: Vec<Element>) -> Vec<u8> {
    elements.sort_by_key(|e| e.0);
    let mut out = Vec::new();
    for (tag, vr, mut value) in elements {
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

fn items(tag: u32, items: Vec<Vec<Element>>) -> Element {
    let mut bytes = Vec::new();
    for item in items {
        let item = encode(item);
        bytes.extend([0xFE, 0xFF, 0x00, 0xE0]);
        bytes.extend((item.len() as u32).to_le_bytes());
        bytes.extend(item);
    }
    (tag, "SQ", bytes)
}

fn save(name: &str, elements: Vec<Element>) -> std::path::PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let meta = encode(vec![text(0x0002_0010, "UI", "1.2.840.10008.1.2.1")]);
    let mut bytes = vec![0; 128];
    bytes.extend(b"DICM");
    let length = (meta.len() as u32).to_le_bytes().to_vec();
    bytes.extend(encode(vec![(0x0002_0000, "UL", length)]));
    bytes.extend(meta);
    bytes.extend(encode(elements));
    std::fs::write(&path, bytes).unwrap();
    path
}

/// 2 x 2 images whose pixels are all `value`.
fn image(value: u16, frames: usize) -> Vec<Element> {
    let us = |tag, v: u16| (tag, "US", v.to_le_bytes().to_vec());
    vec![
        text(0x0008_0060, "CS", "MR"),
        text(0x0018_0050, "DS", 3),
        text(0x0020_000D, "UI", "1.2.1"),
        text(0x0020_000E, "UI", "1.2.2"),
        text(0x0020_0052, "UI", "1.2.4"),
        us(0x0028_0002, 1),
        text(0x0028_0004, "CS", "MONOCHROME2"),
        text(0x0028_0008, "IS", frames),
        us(0x0028_0010, 2),
        us(0x0028_0011, 2),
        text(0x0028_0030, "DS", "1\\1"),
        us(0x0028_0100, 16),
        us(0x0028_0101, 16),
        us(0x0028_0102, 15),
        us(0x0028_0103, 0),
        (0x7FE0_0010, "OW", value.to_le_bytes().repeat(4 * frames)),
    ]
}

const SLICES: usize = 3;

/// A series of classic files: `stacks` stacks of three slices, with the elements of `extra`
/// for the stack and slice. The pixels hold the number of the stack. Written with the last
/// stack first, and numbered in that order.
fn series(
    name: &str,
    stacks: usize,
    extra: impl Fn(usize, usize) -> Vec<Element>,
) -> Arc<dyn Frames> {
    let mut frames = Vec::new();
    for stack in (0..stacks).rev() {
        for slice in 0..SLICES {
            let number = frames.len() + 1;
            let mut set = image(stack as u16, 1);
            set.push(text(0x0008_0018, "UI", format!("1.2.3.{number}")));
            set.push(text(0x0020_0013, "IS", number));
            set.push(text(0x0020_0032, "DS", format!("0\\0\\{}", 3 * slice)));
            set.push(text(0x0020_0037, "DS", "1\\0\\0\\0\\1\\0"));
            set.extend(extra(stack, slice));
            frames.push(FrameRef {
                path: save(&format!("mpr_{name}_{number}.dcm"), set),
                frame: 0,
            });
        }
    }
    Arc::new(SourceFrames::new(Arc::new(DicomSource::new(true)), frames))
}

fn plan(frames: &Arc<dyn Frames>) -> Result<TimePlan, TimeError> {
    TimePlan::from_repeated(
        Arc::clone(frames),
        BuildOptions::default(),
        &CancelToken::default(),
        &mut |_| {},
    )
}

/// The series is played in the order of its stacks, with these values.
fn plays(frames: &Arc<dyn Frames>, kind: DimensionKind, attribute: &str, values: &[f64]) {
    let plan = plan(frames).unwrap();
    let d = plan.dimension();
    assert_eq!((d.kind, d.attribute), (kind, attribute));
    assert!(d.is_time() && d.values.len() == values.len());
    for (a, b) in d.values.iter().zip(values) {
        assert!((a - b).abs() < 1e-3, "{:?} {values:?}", d.values);
    }
    for phase in 0..plan.len() {
        let volume = plan
            .load(phase, &CancelToken::default(), &mut |_| {})
            .unwrap();
        // The pixels tell which stack it is.
        assert_eq!(volume.range(), [phase as f32; 2]);
    }
}

fn refused(frames: &Arc<dyn Frames>) -> TimeError {
    let error = plan(frames).err().unwrap();
    assert!(!error.to_string().is_empty());
    error
}

fn trigger(ms: f64) -> Element {
    text(0x0018_1060, "DS", ms)
}

fn acquired(seconds: usize) -> [Element; 2] {
    [
        text(0x0008_0022, "DA", "20240102"),
        text(0x0008_0032, "TM", format!("1000{seconds:02}")),
    ]
}

fn echo(ms: f64) -> Element {
    text(0x0018_0081, "DS", ms)
}

fn position_in_time(n: usize) -> Element {
    text(0x0020_0100, "IS", n)
}

#[test]
fn time_is_named_by_its_attribute() {
    use DimensionKind::Time;
    let frames = series("pet", 3, |k, _| vec![text(0x0054_1300, "DS", 60_000 * k)]);
    plays(&frames, Time, "Frame Reference Time", &[0.0, 60e3, 120e3]);

    // Slices one second apart, and stacks ten seconds: values from the first image on.
    let frames = series("dce", 4, |k, s| acquired(10 * k + s + 3).to_vec());
    plays(&frames, Time, "Acquisition Time", &[0.0, 10.0, 20.0, 30.0]);
    let plan_ = plan(&frames).unwrap();
    assert_eq!(plan_.dimension().label(2), "20 s");
    assert_eq!(
        plan_.dimension().to_string(),
        "Acquisition Time: 0 s, 10 s, 20 s, 30 s"
    );

    let frames = series("tpi", 3, |k, _| vec![position_in_time(k + 1)]);
    plays(
        &frames,
        Time,
        "Temporal Position Identifier",
        &[1.0, 2.0, 3.0],
    );

    // Trigger times that do not fit in one heartbeat.
    let frames = series("ge", 3, |k, _| vec![trigger(4000.0 * k as f64)]);
    plays(&frames, Time, "Trigger Time", &[0.0, 4000.0, 8000.0]);
}

#[test]
fn cardiac_phase() {
    use DimensionKind::CardiacPhase;
    // The heart beats a little differently for each slice: the mean of the slices.
    let frames = series("cine", 4, |k, s| {
        vec![trigger((200.0 + 10.0 * s as f64) * k as f64)]
    });
    plays(
        &frames,
        CardiacPhase,
        "Trigger Time",
        &[0.0, 210.0, 420.0, 630.0],
    );
    let percent = |k: usize| {
        let value = 25.0 * k as f32 + 5.0;
        (0x0020_9241, "FL", value.to_le_bytes().to_vec())
    };
    // The clock of a retrospective reconstruction may run in any order.
    let frames = series("percent", 3, |k, _| {
        let mut set = vec![percent(k), trigger(200.0 * k as f64)];
        set.extend(acquired(30 - 10 * k));
        set
    });
    plays(
        &frames,
        CardiacPhase,
        "Nominal Percentage of Cardiac Phase",
        &[5.0, 30.0, 55.0],
    );
    assert_eq!(plan(&frames).unwrap().dimension().label(1), "30 %");
    let frames = series("percent2", 3, |k, _| {
        vec![percent(k), trigger(900.0 - 200.0 * k as f64)]
    });
    assert_eq!(
        refused(&frames),
        TimeError::Contradiction {
            attributes: ["Nominal Percentage of Cardiac Phase", "Trigger Time"]
        }
    );
}

/// Not time, but stacks that can be opened one by one.
fn split(frames: &Arc<dyn Frames>) -> Split {
    let TimeError::NotTime(split) = refused(frames) else {
        panic!("not refused as something known");
    };
    assert!(!split.dimension.is_time());
    for (k, stack) in split.stacks.iter().enumerate() {
        let one = Selection::new(Arc::clone(frames), stack.clone());
        let volume = build_volume(
            &one,
            &BuildOptions::default(),
            &CancelToken::default(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(volume.range(), [k as f32; 2]);
        assert_eq!(volume.volume().dims, [2, 2, SLICES as u32]);
    }
    *split
}

#[test]
fn echoes_are_not_time() {
    // With clocks that go on from echo to echo, as in separate measurements.
    let frames = series("echo", 3, |k, _| {
        let mut set = vec![echo(10.0 + 15.0 * k as f64)];
        set.extend(acquired(10 * k));
        set
    });
    let s = split(&frames);
    assert_eq!(s.dimension.kind, DimensionKind::Echo);
    assert_eq!(s.dimension.values, [10.0, 25.0, 40.0]);
    assert_eq!(
        refused(&frames).to_string(),
        "This is not a series in time. The images differ in Echo Time: 10 ms, 25 ms, 40 ms."
    );
    // Only numbers.
    let frames = series("echo_number", 2, |k, _| {
        vec![text(0x0018_0086, "IS", k + 1)]
    });
    let s = split(&frames);
    assert_eq!(s.dimension.kind, DimensionKind::Echo);
    assert_eq!(
        (s.dimension.attribute, s.dimension.unit),
        ("Echo Number", "")
    );
    assert_eq!(s.dimension.values, [1.0, 2.0]);
}

fn weighting(b: f64, direction: Option<[f64; 3]>) -> Vec<Element> {
    let direction = direction.map(|d| doubles(0x0018_9089, &d));
    [doubles(0x0018_9087, &[b])]
        .into_iter()
        .chain(direction)
        .collect()
}

#[test]
fn diffusion_is_not_time() {
    let (x, y) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let weightings = [(0.0, None), (500.0, Some(x)), (1000.0, Some(x))];
    let frames = series("dwi", 3, |k, _| {
        let mut set = weighting(weightings[k].0, weightings[k].1);
        set.extend(acquired(10 * k));
        set
    });
    let s = split(&frames);
    assert_eq!(s.dimension.kind, DimensionKind::BValue);
    assert_eq!(s.dimension.values, [0.0, 500.0, 1000.0]);
    assert_eq!(s.dimension.unit, "s/mm²");
    assert_eq!(s.dimension.directions, [None, Some(x), Some(x)]);
    assert_eq!(s.dimension.label(2), "1000 s/mm² (1.00, 0.00, 0.00)");

    // One b-value in two directions: each direction is a whole stack. Which one comes first
    // is not told by the values.
    let frames = series("dti", 2, |k, _| weighting(800.0, Some([x, y][k])));
    let TimeError::NotTime(s) = refused(&frames) else {
        panic!();
    };
    assert_eq!(s.dimension.values, [800.0, 800.0]);
    // The files hold the last stack first.
    assert_eq!(s.dimension.directions, [Some(y), Some(x)]);
    assert_eq!(s.stacks, [[0, 1, 2], [3, 4, 5]]);

    // Averages: the same weighting twice.
    let frames = series("averages", 3, |k, _| {
        weighting([0.0, 500.0, 500.0][k], None)
    });
    assert_eq!(
        refused(&frames),
        TimeError::Mixed {
            varying: vec!["Diffusion b-value"]
        }
    );
    // The scanner keeps its b-values in private elements, and only the clock is left. Named
    // as time this would mislead.
    let frames = series("private", 3, |k, _| {
        let mut set = vec![text(0x0008_0008, "CS", "ORIGINAL\\PRIMARY\\DIFFUSION")];
        set.extend(acquired(10 * k));
        set
    });
    assert_eq!(refused(&frames), TimeError::DiffusionWithoutBValues);
}

#[test]
fn numbered_acquisitions_are_not_time() {
    let frames = series("acquisitions", 2, |k, _| {
        vec![text(0x0020_0012, "IS", k + 4)]
    });
    let s = split(&frames);
    assert_eq!(s.dimension.kind, DimensionKind::Acquisition);
    assert_eq!(s.dimension.values, [4.0, 5.0]);
}

#[test]
fn mixed_and_unknown_are_refused() {
    let varying = |frames: Arc<dyn Frames>| match refused(&frames) {
        TimeError::Mixed { varying } => varying,
        other => panic!("{other:?}"),
    };
    // Two echoes at two times.
    let frames = series("echo_time", 4, |k, _| {
        vec![echo(10.0 * (k % 2 + 1) as f64), position_in_time(k / 2)]
    });
    assert_eq!(
        varying(frames),
        ["Echo Time", "Temporal Position Identifier"]
    );
    // Two phases at two times.
    let frames = series("cine_time", 4, |k, _| {
        vec![trigger(300.0 * (k % 2) as f64), position_in_time(k / 2)]
    });
    assert_eq!(
        varying(frames),
        ["Temporal Position Identifier", "Trigger Time"]
    );
    // The same echo everywhere but in one image, and one image without an echo.
    let frames = series("odd_echo", 2, |k, s| {
        vec![
            echo(if (k, s) == (1, 1) { 20.0 } else { 10.0 }),
            position_in_time(k),
        ]
    });
    assert!(varying(frames).contains(&"Echo Time"));
    let frames = series("lost_echo", 2, |k, s| {
        let mut set = vec![position_in_time(k)];
        if (k, s) != (1, 1) {
            set.push(echo(10.0));
        }
        set
    });
    assert!(varying(frames).contains(&"Echo Time"));
    // Echo times that are not the same for all slices.
    let frames = series("sloped_echo", 2, |k, s| vec![echo((10 * k + s) as f64)]);
    assert_eq!(varying(frames), ["Echo Time"]);
    // One image has no time.
    let frames = series("lost_time", 2, |k, s| {
        if (k, s) == (0, 2) {
            vec![]
        } else {
            vec![position_in_time(k)]
        }
    });
    assert_eq!(varying(frames), ["Temporal Position Identifier"]);
    // Contrast that is changed on purpose, with a clock that goes on.
    type Change = fn(usize) -> Element;
    let changes: [(&str, Change); 5] = [
        ("Flip Angle", |k| text(0x0018_1314, "DS", 5 * (k + 1))),
        ("Inversion Time", |k| text(0x0018_0082, "DS", 100 * k)),
        ("KVP", |k| text(0x0018_0060, "DS", 80 + 60 * k)),
        ("Image Type", |k| {
            text(0x0008_0008, "CS", ["DERIVED\\WATER", "DERIVED\\FAT"][k])
        }),
        ("Convolution Kernel", |k| {
            text(0x0018_1210, "SH", ["B30", "B70"][k])
        }),
    ];
    for (i, (name, element)) in changes.into_iter().enumerate() {
        let frames = series(&format!("contrast{i}"), 2, |k, _| {
            let mut set = vec![element(k)];
            set.extend(acquired(10 * k));
            set
        });
        assert_eq!(varying(frames), [name]);
    }

    // Image numbers and the time of reconstruction say nothing.
    let frames = series("content", 2, |k, _| {
        vec![
            text(0x0008_0023, "DA", "20240102"),
            text(0x0008_0033, "TM", format!("1000{k:02}")),
        ]
    });
    assert_eq!(refused(&frames), TimeError::Unknown);
}

#[test]
fn clocks_that_do_not_agree_are_refused() {
    let frames = series("against", 3, |k, _| {
        let mut set = vec![position_in_time(k)];
        set.extend(acquired(50 - 10 * k));
        set
    });
    assert!(matches!(refused(&frames), TimeError::Contradiction { .. }));
    // Slice after slice, each at all times: no stack is one moment.
    let frames = series("by_slice", 2, |k, s| acquired(20 * s + k).to_vec());
    assert_eq!(
        refused(&frames),
        TimeError::Overlap {
            attribute: "Acquisition Time"
        }
    );
    // Unless the scanner says which ones belong together.
    let frames = series("by_slice_counted", 2, |k, s| {
        let mut set = vec![position_in_time(k + 1)];
        set.extend(acquired(20 * s + k));
        set
    });
    plays(
        &frames,
        DimensionKind::Time,
        "Temporal Position Identifier",
        &[1.0, 2.0],
    );
    // Clocks in two time zones cannot be compared.
    let frames = series("zones", 2, |k, _| {
        let zone = ["+0100", "+0200"][k];
        vec![text(0x0008_002A, "DT", format!("20240102100{k}00{zone}"))]
    });
    assert!(plan(&frames).is_err());
}

#[test]
fn an_enhanced_file_with_phases() {
    // Frame by frame through all phases of a slice, the last phase first.
    let (phases, slices) = (3usize, 4usize);
    let at = |i: usize| (phases - 1 - i % phases, i / phases);
    let group = |i: usize| {
        let (phase, slice) = at(i);
        let position = text(0x0020_0032, "DS", format!("0\\0\\{}", 3 * slice));
        let orientation = text(0x0020_0037, "DS", "1\\0\\0\\0\\1\\0");
        let percent = 30.0 * phase as f32;
        let cardiac = (0x0020_9241, "FL", percent.to_le_bytes().to_vec());
        vec![
            items(0x0020_9113, vec![vec![position]]),
            items(0x0020_9116, vec![vec![orientation]]),
            items(0x0018_9118, vec![vec![cardiac]]),
        ]
    };
    let n = phases * slices;
    let mut set = image(0, n);
    set.push(items(0x5200_9230, (0..n).map(group).collect()));
    set.push(text(0x0008_0018, "UI", "1.2.3"));
    let path = save("mpr_enhanced.dcm", set);
    let refs = (0..n as u32)
        .map(|frame| FrameRef {
            path: path.clone(),
            frame,
        })
        .collect();
    let frames: Arc<dyn Frames> =
        Arc::new(SourceFrames::new(Arc::new(DicomSource::new(true)), refs));
    let plan = plan(&frames).unwrap();
    assert_eq!(plan.dimension().kind, DimensionKind::CardiacPhase);
    assert_eq!(plan.dimension().values, [0.0, 30.0, 60.0]);
    for phase in 0..phases {
        let order: Vec<_> = plan.stack(phase).unwrap().order().to_vec();
        let expected: Vec<_> = (0..slices).map(|s| (phase, s)).collect();
        assert_eq!(order.into_iter().map(at).collect::<Vec<_>>(), expected);
    }
}

#[test]
fn a_selection_has_only_its_own_frames() {
    let frames = series("selection", 2, |k, _| vec![echo(k as f64 + 1.0)]);
    let one = Selection::new(Arc::clone(&frames), vec![4, 99]);
    let cancel = CancelToken::default();
    let header: Arc<FrameHeader> = one.header(0, &cancel).unwrap();
    // The fifth file is the second slice of the first echo.
    assert_eq!(header.acquisition.echo_time_ms, Some(1.0));
    assert_eq!(pixel(&header.geometry.unwrap(), 0.0, 0.0), [0.0, 0.0, 3.0]);
    assert!(one.header(1, &cancel).is_err() && one.load(2, &cancel).is_err());
}
