//! What the 2D viewer adds: reference lines and side letters against values worked out apart
//! from this code, overlays, the rate of a cine loop, and the default layouts.

mod common;

use common::*;
use std::sync::Arc;
use std::time::Duration;
use viewer_engine::*;
use viewer_types::{Frame, Pixels, PlaneGeometry, Vec3, VoiFunction};

/// `spacing` is between columns, then between rows; `size` is columns, then rows.
fn plane(
    origin: Vec3,
    row_dir: Vec3,
    col_dir: Vec3,
    [col_spacing, row_spacing]: [f64; 2],
    size: [u32; 2],
) -> Slice {
    Slice {
        plane: PlaneGeometry {
            origin,
            row_dir,
            col_dir,
            col_spacing,
            row_spacing,
        },
        size,
        thickness: None,
    }
}

const TILT: (Vec3, Vec3) = (
    [1.0, 0.0, 0.0],
    [0.0, 0.965_925_826_289_07, -0.258_819_045_102_5],
);
const OBLIQUE: (Vec3, Vec3) = (
    [
        0.957_426_131_532_83,
        0.069_993_384_206_7,
        0.280_064_508_328_68,
    ],
    [
        -0.188_431_984_404_1,
        0.886_502_787_416_26,
        0.422_618_261_740_7,
    ],
);

/// Slices of three made-up series of the corpus: a tilted gantry, a double oblique one, and a
/// sagittal one, as if they were in one space.
fn tilted(origin: Vec3) -> Slice {
    plane(origin, TILT.0, TILT.1, [1.0; 2], [96, 96])
}
fn oblique(origin: Vec3) -> Slice {
    plane(origin, OBLIQUE.0, OBLIQUE.1, [1.5, 1.25], [80, 96])
}
fn sagittal(x: f64) -> Slice {
    plane([x, -63.0, 63.0], SAGITTAL.0, SAGITTAL.1, [2.0; 2], [64, 64])
}

/// The expected ends come from a script that reads the files, cuts the outline of the second
/// image with the plane of the first in exact fractions, and clips by bisection.
#[test]
fn five_reference_lines_from_the_dicom_attributes() {
    let axial = plane([-47.0, -47.0, 2.5], AXIAL.0, AXIAL.1, [2.0; 2], [48, 48]);
    let cases = [
        (
            tilted([-47.5, -45.881_476_748_731, -25.206_095_357_63]),
            sagittal(-2.0),
            [[45.5, 95.5], [45.5, -0.5]],
        ),
        (
            sagittal(14.0),
            oblique([
                -45.101_954_249_481,
                -55.868_413_260_049,
                -43.410_681_262_589,
            ]),
            [[5.4448, 44.7104], [59.4615, 16.0462]],
        ),
        (
            oblique([
                -48.601_114_008_248,
                -63.186_795_316_354,
                -29.619_482_436_505,
            ]),
            tilted([-47.5, -45.881_476_748_731, 19.793_904_642_369_7]),
            [[71.6261, 26.5942], [10.2482, 59.9335]],
        ),
        (axial, sagittal(26.0), [[36.5, 47.5], [36.5, -0.5]]),
        (
            oblique([
                -38.978_424_671_638,
                -43.061_244_661_516,
                -67.545_279_208_235,
            ]),
            sagittal(2.0),
            [[43.7003, 92.4741], [28.4517, -0.5]],
        ),
    ];
    for (n, (on, of, [a, b])) in cases.iter().enumerate() {
        let line = reference_line(on, of).unwrap();
        let far = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
        let same = far(line.from, *a).max(far(line.to, *b));
        let turned = far(line.from, *b).max(far(line.to, *a));
        assert!(same.min(turned) < 0.001, "{n}: {line:?}");
    }
}

/// Letters by hand from the direction cosines: x > 0 is L, y > 0 is P, z > 0 is H; parts under
/// 0.2 are left out, the largest comes first.
#[test]
fn side_letters_of_three_oblique_series() {
    let prostate = (
        [
            0.999_999_210_146_63,
            -0.000_398_610_495_9,
            -0.001_191_979_774_5,
        ],
        [2.003_351e-10, 0.948_376_448_781_15, -0.317_146_829_398_1],
    );
    for (directions, letters) in [
        (TILT, ["R", "L", "AH", "PF"]),
        (OBLIQUE, ["RF", "LH", "AF", "PH"]),
        (prostate, ["R", "L", "AH", "PF"]),
    ] {
        let mut v = Viewport::new(1, [200.0; 2]);
        v.set_image(image([80, 80]));
        let plane = slice([0.0; 3], directions, [80, 80], 1.0).plane;
        let e = edge_labels(&plane, &v.view().unwrap());
        assert_eq!([e.left, e.right, e.top, e.bottom], letters);
    }
}

fn with_overlay(size: [u32; 2], planes: &[(i32, i32, u32, &[u8])]) -> LoadedFrame {
    let [width, height] = size;
    let frame = Frame {
        width,
        height,
        pixels: Pixels::Gray(vec![0.0; (width * height) as usize].into()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    let mut loaded = LoadedFrame::new(frame, Arc::default());
    for (origin_column, origin_row, width, mask) in planes {
        loaded.overlays.push(Overlay {
            group: 0x6000,
            label: None,
            description: None,
            is_roi: false,
            width: *width,
            height: mask.len() as u32 / width,
            origin_column: *origin_column,
            origin_row: *origin_row,
            mask: (*mask).into(),
        });
    }
    loaded
}

/// Which pixels of the picture are set.
fn set(image: &Frame) -> Vec<[u32; 2]> {
    let Pixels::Rgba8(bytes) = &image.pixels else {
        panic!("a colour image");
    };
    let (pixels, _) = bytes.as_chunks::<4>();
    assert!(pixels.iter().all(|p| p[..3] == [1, 2, 3]));
    let on = pixels.iter().enumerate().filter(|(_, p)| p[3] == 255);
    on.map(|(i, _)| [i as u32 % image.width, i as u32 / image.width])
        .collect()
}

#[test]
fn overlays_lie_on_their_pixels() {
    // One plane reaches over the top left corner, one over the right edge.
    let loaded = with_overlay([5, 4], &[(-1, -1, 2, &[1, 1, 1, 1]), (3, 2, 3, &[1, 0, 1])]);
    let color = [1, 2, 3];
    let image = loaded.overlay_image(1, color).unwrap();
    assert_eq!((image.width, image.height), (5, 4));
    assert_eq!(set(&image), [[0, 0], [3, 2]]);
    // Half the size, rounded up. A single pixel stays visible.
    let half = loaded.overlay_image(2, color).unwrap();
    assert_eq!((half.width, half.height), (3, 2));
    assert_eq!(set(&half), [[0, 0], [1, 1]]);
    // Counted in the memory of the cache.
    assert_eq!(loaded.bytes(), 5 * 4 * 4 + 4 + 3);
    assert!(
        with_overlay([5, 4], &[(9, 9, 1, &[1])])
            .overlay_image(1, color)
            .is_none()
    );
    assert!(with_overlay([5, 4], &[]).overlay_image(1, color).is_none());
}

#[test]
fn the_rate_is_that_of_the_images_shown() {
    let s = Duration::from_secs_f64;
    let mut meter = RateMeter::default();
    assert_eq!(meter.rate(s(0.0)), None);
    // 30 a second are wanted, and every third comes.
    for i in 0..50 {
        meter.shown(s(f64::from(i) * 0.1));
    }
    let rate = meter.rate(s(4.9)).unwrap();
    assert!((rate - 10.0).abs() < 1e-6, "{rate}");
    assert_eq!(meter.behind(30.0, s(4.9)), Some(rate));
    assert_eq!(meter.behind(10.0, s(4.9)), None);
    // Nothing comes any more.
    assert!(meter.rate(s(6.9)).unwrap() < 6.0);
    meter.clear();
    assert_eq!(meter.rate(s(7.0)), None);
    // Slow loops need more time to tell, not a lower rate.
    for i in 0..5 {
        meter.shown(s(f64::from(i) * 2.0));
    }
    assert!((meter.rate(s(8.5)).unwrap() - 0.5).abs() < 1e-9);
}

#[test]
fn studies_open_by_their_modality() {
    let protocols = HangingProtocol::defaults();
    let hanging = |modalities: &[&str], series: &[(&str, i32, usize)]| {
        let study = StudySummary {
            modalities: modalities.iter().map(|m| (*m).into()).collect(),
            description: None,
        };
        let series: Vec<SeriesSummary> = series
            .iter()
            .map(|(modality, number, frames)| SeriesSummary {
                modality: Some((*modality).into()),
                number: Some(*number),
                frames: *frames,
                ..SeriesSummary::default()
            })
            .collect();
        let found = hang(select_protocol(&protocols, &study).unwrap(), &series, 1.5);
        let shown: Vec<_> = found.viewports.iter().map(|v| v.series).collect();
        ((found.grid.rows(), found.grid.columns()), shown)
    };
    let ct = [("CT", 1, 60), ("CT", 2, 12)];
    assert_eq!(hanging(&["CT"], &ct), ((1, 1), vec![Some(0)]));
    let mr = [("MR", 1, 20); 6];
    let (grid, shown) = hanging(&["MR"], &mr);
    assert_eq!((grid, shown.len()), ((2, 2), 4));
    assert_eq!(hanging(&["MR"], &mr[..1]), ((1, 1), vec![Some(0)]));
    let pet = [("CT", 1, 1), ("PT", 2, 80), ("CT", 3, 80)];
    // The localizer with one image is not the CT of the pair.
    assert_eq!(
        hanging(&["CT", "PT"], &pet),
        ((1, 2), vec![Some(2), Some(1)])
    );
    assert_eq!(hanging(&["US"], &[("US", 1, 3), ("US", 2, 3)]).0, (1, 1));
    let dx = [("DX", 1, 1), ("DX", 2, 1), ("DX", 3, 1)];
    assert_eq!(hanging(&["DX"], &dx).0, (1, 2));
}

#[test]
fn a_view_can_be_set_up_before_its_image() {
    let mut v = Viewport::new(9, [400.0; 2]);
    assert!(!v.apply(Command::SetCenter(Some([f64::NAN, 1.0]))));
    assert!(v.apply(Command::SetZoom(Zoom::Scale(3.0))));
    assert!(v.apply(Command::SetCenter(Some([20.0, 70.5]))));
    v.set_image(image([100, 100]));
    assert_eq!(v.view().unwrap().center, [20.0, 70.5]);
    // The same middle in another window.
    v.resize([900.0, 300.0]);
    close2(v.screen_to_pixel([450.0, 150.0]).unwrap(), [19.5, 70.0]);
    assert!(v.apply(Command::SetCenter(None)));
    assert_eq!(v.view().unwrap().center, [49.5; 2]);
}

#[test]
fn another_frame_with_the_same_settings() {
    let mut v = Viewport::new(9, [400.0; 2]);
    v.set_image(image([100, 100]));
    v.apply(Command::SetZoom(Zoom::Scale(2.0)));
    v.apply(Command::SetInterpolation(Interpolation::Nearest));
    v.apply(Command::Pan { dx: 20.0, dy: 0.0 });
    let other = v.showing(4, image([200, 200]));
    assert_eq!(other.state().frame, 4);
    assert_eq!(v.state().frame, 0);
    assert_eq!(other.windowing(), v.windowing());
    // The same part of an image with a finer matrix.
    assert_eq!(other.view().unwrap().zoom, 1.0);
    close2(other.view().unwrap().center, [79.5, 99.5]);
    assert!(!other.can_undo());
    // How pixels are drawn is not a property of the view.
    v.apply(Command::Reset);
    assert_eq!(v.state().interpolation, Interpolation::Nearest);
    assert_eq!(v.state().zoom, Zoom::Fit);
}
