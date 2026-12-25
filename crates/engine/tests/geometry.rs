//! Reference lines, the 3D cursor and synchronisation, against answers known by hand.

mod common;

use common::*;
use viewer_engine::*;
use viewer_types::dot;

fn rules() -> SpaceRules {
    SpaceRules::default()
}

// ----------------------------------------------------------- reference lines

#[test]
fn axial_line_on_sagittal_and_coronal() {
    let ax = slice([0.0, 0.0, 50.0], AXIAL, [100, 100], 1.0);
    // Sagittal at x = 30: columns run along +y, rows along -z from z = 100.
    let sag = slice([30.0, 0.0, 100.0], SAGITTAL, [100, 101], 1.0);
    let line = reference_line(&sag, &ax).unwrap();
    close(line.from[1], 50.0);
    close(line.to[1], 50.0);
    let ends = [line.from[0], line.to[0]];
    close(ends[0].min(ends[1]), -0.5);
    close(ends[0].max(ends[1]), 99.5);
    // On the axial image it is the column at x = 30.
    let back = reference_line(&ax, &sag).unwrap();
    close(back.from[0], 30.0);
    close(back.to[0], 30.0);
}

#[test]
fn line_is_clipped_to_both_images() {
    let wide = slice([-100.0, 30.0, 100.0], CORONAL, [300, 100], 1.0);
    // This axial image covers x from 9.5 to 59.5 only.
    let small = slice([10.0, 0.0, 50.0], AXIAL, [50, 100], 1.0);
    let line = reference_line(&wide, &small).unwrap();
    let ends = [line.from[0], line.to[0]];
    close(ends[0].min(ends[1]), 109.5);
    close(ends[0].max(ends[1]), 159.5);
    // The same plane with an image that does not reach the coronal plane.
    let far = slice([10.0, 40.0, 50.0], AXIAL, [50, 100], 1.0);
    assert_eq!(reference_line(&wide, &far), None);
}

#[test]
fn unequal_spacing_and_oblique_line() {
    // A plane tilted 45 degrees about the y axis: z = x.
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let tilted = slice(
        [0.0, 0.0, 0.0],
        ([s, 0.0, s], [0.0, 1.0, 0.0]),
        [200, 200],
        1.0,
    );
    let mut cor = slice([0.0, 50.0, 60.0], CORONAL, [61, 31], 1.0);
    cor.plane.row_spacing = 2.0;
    let line = reference_line(&cor, &tilted).unwrap();
    for p in [line.from, line.to] {
        let [x, _, z] = cor.plane.pixel_to_patient(p[0], p[1]);
        close(x, z);
    }
    // From x = z = -0.5 * s, the edge of the tilted image, to the right edge of the coronal.
    let x = [line.from[0], line.to[0]];
    close(x[0].min(x[1]), -0.5 * s);
    close(x[0].max(x[1]), 60.5);
}

#[test]
fn parallel_planes_have_no_line_whatever_their_direction() {
    let a = slice([0.0; 3], AXIAL, [100, 100], 1.0);
    let mut flipped = a;
    flipped.plane.col_dir = [0.0, -1.0, 0.0];
    assert_eq!(reference_line(&a, &a), None);
    assert_eq!(reference_line(&a, &flipped), None);
    // 0.005 rad is still parallel, 0.02 rad is not.
    for (angle, found) in [(0.005f64, false), (0.02, true)] {
        let (s, c) = angle.sin_cos();
        let b = slice(
            [0.0, 0.0, -50.0 * s],
            ([c, 0.0, s], [0.0, 1.0, 0.0]),
            [100, 100],
            1.0,
        );
        assert_eq!(reference_line(&a, &b).is_some(), found, "{angle}");
    }
}

#[test]
fn random_lines_lie_in_both_planes_and_inside_both_images() {
    let mut random = Random::new(1);
    let mut found = 0;
    for _ in 0..3000 {
        let (on, of) = (random.slice(), random.slice());
        let line = reference_line(&on, &of);
        let reverse = reference_line(&of, &on);
        assert_eq!(line.is_some(), reverse.is_some());
        let (Some(line), Some(reverse)) = (line, reverse) else {
            continue;
        };
        found += 1;
        let world = |s: &Slice, p: [f64; 2]| s.plane.pixel_to_patient(p[0], p[1]);
        let mut touches = 0;
        for p in [line.from, line.to] {
            let (c, r, d) = of.plane.patient_to_pixel(world(&on, p));
            assert!(d.abs() < 1e-6, "off the plane by {d}");
            for (q, size) in [(p, on.size), ([c, r], of.size)] {
                for i in 0..2 {
                    let (low, high) = (-0.5, f64::from(size[i]) - 0.5);
                    assert!(q[i] > low - 1e-6 && q[i] < high + 1e-6);
                    touches += usize::from((q[i] - low).abs() < 1e-6 || (q[i] - high).abs() < 1e-6);
                }
            }
        }
        // Each end is on an edge of one of the images, so nothing was cut too short.
        assert!(touches >= 2);
        let length = |s: &Slice, l: Line| {
            let (a, b) = (world(s, l.from), world(s, l.to));
            let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            dot(d, d).sqrt()
        };
        close(length(&on, line), length(&of, reverse));
    }
    assert!(found > 200, "{found}");
}

#[test]
fn first_and_last_lines_skip_a_localizer() {
    let mut ct = axial(11, 0.0, 10.0);
    ct.slices
        .insert(0, Some(slice([0.0, 50.0, 100.0], CORONAL, [100, 100], 1.0)));
    let sag = series(vec![slice([30.0, 0.0, 100.0], SAGITTAL, [100, 101], 1.0)]);
    let lines = reference_lines(&sag, 0, &ct, 4, &rules()).unwrap();
    close(lines.first.unwrap().from[1], 100.0);
    close(lines.current.unwrap().from[1], 70.0);
    close(lines.last.unwrap().from[1], 0.0);
    // The localizer has no neighbours of its own.
    let lines = reference_lines(&sag, 0, &ct, 0, &rules()).unwrap();
    assert!(lines.current.is_some() && lines.first.is_none() && lines.last.is_none());
}

#[test]
fn lines_need_a_common_frame_of_reference() {
    let sag = series(vec![slice([30.0, 0.0, 100.0], SAGITTAL, [100, 101], 1.0)]);
    let mut ct = axial(3, 40.0, 10.0);
    ct.frame_of_reference_uid = Some("other".into());
    let refused = Err(Refusal::DifferentFrameOfReference);
    assert_eq!(reference_lines(&sag, 0, &ct, 0, &rules()), refused);
    ct.frame_of_reference_uid = None;
    assert_eq!(reference_lines(&sag, 0, &ct, 0, &rules()), refused);
    let trusting = SpaceRules {
        any_frame_of_reference: true,
        ..rules()
    };
    assert!(reference_lines(&sag, 0, &ct, 0, &trusting).is_ok());
    assert_eq!(
        reference_lines(&sag, 5, &ct, 0, &trusting),
        Err(Refusal::NoGeometry)
    );
}

// ----------------------------------------------------------------- 3D cursor

#[test]
fn cursor_finds_slice_and_pixel() {
    let ct = axial(20, 0.0, 5.0);
    let sag = series(vec![slice([30.0, 0.0, 100.0], SAGITTAL, [100, 101], 1.0)]);
    let point = sag.slice(0).unwrap().plane.pixel_to_patient(20.0, 58.0);
    let hit = locate_point(point, &sag, &ct, 0, &rules()).unwrap();
    assert_eq!(hit.index, 8);
    close2(hit.pixel, [30.0, 20.0]);
    close(hit.distance, 2.0);
}

#[test]
fn cursor_has_a_distance_limit_and_an_outside() {
    let ct = axial(20, 0.0, 5.0);
    let at = |p| locate_point(p, &ct, &ct, 0, &rules());
    assert_eq!(at([10.0, 10.0, 99.0]).unwrap().index, 19);
    assert!(matches!(
        at([10.0, 10.0, 120.0]),
        Err(Refusal::TooFar { distance }) if (distance - 25.0).abs() < 1e-9
    ));
    assert_eq!(at([-10.0, 10.0, 0.0]), Err(Refusal::OutsideImage));
    let strict = SpaceRules {
        max_distance: Some(1.0),
        ..rules()
    };
    assert!(locate_point([10.0, 10.0, 2.4], &ct, &ct, 0, &strict).is_err());
    let empty = series(Vec::new());
    assert_eq!(
        locate_point([0.0; 3], &ct, &empty, 0, &rules()),
        Err(Refusal::Empty)
    );
}

#[test]
fn cursor_round_trip_on_gantry_tilted_stack() {
    // Images tilted by 20 degrees, stacked along the table and not along their normal.
    let (s, c) = 20f64.to_radians().sin_cos();
    let tilt = ([1.0, 0.0, 0.0], [0.0, c, -s]);
    let ct = series(
        (0..30)
            .map(|i| slice([-50.0, -50.0, 5.0 * i as f64], tilt, [101, 101], 1.0))
            .collect(),
    );
    let mut random = Random::new(2);
    for _ in 0..500 {
        let index = random.range(0.0, 30.0) as usize;
        let pixel = [random.range(0.0, 100.0), random.range(0.0, 100.0)];
        let point = ct
            .slice(index)
            .unwrap()
            .plane
            .pixel_to_patient(pixel[0], pixel[1]);
        let hit = locate_point(point, &ct, &ct, 0, &rules()).unwrap();
        assert_eq!(hit.index, index);
        close2(hit.pixel, pixel);
        close(hit.distance, 0.0);
    }
    // The distance between slices is measured along the normal.
    close(ct.spacing_at(3).unwrap(), 5.0 * c);
}

// ------------------------------------------------------------------- sync

fn follow(a: &SeriesGeometry, i: usize, b: &SeriesGeometry) -> Result<usize, Refusal> {
    sync_frame(FrameSync::Position, &rules(), a, i, b, 0)
}

#[test]
fn position_sync_with_different_spacing_and_reversed_order() {
    let thick = axial(20, 0.0, 5.0);
    let thin = axial(100, -10.0, 1.25);
    assert_eq!(follow(&thick, 4, &thin), Ok(24));
    assert_eq!(follow(&thin, 24, &thick), Ok(4));
    let mut reversed = thin.clone();
    reversed.slices.reverse();
    assert_eq!(follow(&thick, 4, &reversed), Ok(75));
}

#[test]
fn position_sync_accepts_an_opposite_normal() {
    let a = axial(20, 0.0, 5.0);
    let mut b = a.clone();
    for s in b.slices.iter_mut().flatten() {
        // Turned over: rows run the other way, so the normal points down.
        s.plane.origin[1] = 99.0;
        s.plane.col_dir = [0.0, -1.0, 0.0];
    }
    assert_eq!(follow(&a, 7, &b), Ok(7));
}

#[test]
fn position_sync_measures_along_the_normal_of_tilted_stacks() {
    let (s, c) = 20f64.to_radians().sin_cos();
    let tilt = ([1.0, 0.0, 0.0], [0.0, c, -s]);
    // The second stack is shifted within its planes, which changes z but not the plane.
    let stack = |shift: f64| {
        series(
            (0..30)
                .map(|i| {
                    let z = 5.0 * i as f64;
                    let origin = [0.0, shift * c, z - shift * s];
                    slice(origin, tilt, [100, 100], 1.0)
                })
                .collect(),
        )
    };
    let (a, b) = (stack(0.0), stack(40.0));
    for i in 0..30 {
        assert_eq!(follow(&a, i, &b), Ok(i));
    }
}

#[test]
fn position_sync_refuses_what_it_cannot_do() {
    let ct = axial(20, 0.0, 5.0);
    let sag = series(vec![slice([30.0, 0.0, 100.0], SAGITTAL, [100, 101], 1.0)]);
    assert_eq!(follow(&ct, 3, &sag), Err(Refusal::NotParallel));
    let far = axial(5, 500.0, 5.0);
    assert!(matches!(follow(&ct, 3, &far), Err(Refusal::TooFar { .. })));
    let blank = SeriesGeometry {
        slices: vec![None; 4],
        ..ct.clone()
    };
    assert_eq!(follow(&ct, 3, &blank), Err(Refusal::NoGeometry));
    assert_eq!(follow(&blank, 3, &ct), Err(Refusal::NoGeometry));
    let mut other = ct.clone();
    other.study_uid = Some("another".into());
    assert_eq!(follow(&ct, 3, &other), Err(Refusal::DifferentStudy));
    let trusting = SpaceRules {
        any_study: true,
        ..rules()
    };
    let mode = FrameSync::Position;
    assert_eq!(sync_frame(mode, &trusting, &ct, 3, &other, 0), Ok(3));
}

#[test]
fn position_sync_stays_in_the_same_phase() {
    // Three phases of the same ten positions, one after another.
    let one = axial(10, 0.0, 5.0);
    let dynamic = SeriesGeometry {
        slices: [&one, &one, &one].map(|s| s.slices.clone()).concat(),
        ..one.clone()
    };
    let to = |current| sync_frame(FrameSync::Position, &rules(), &one, 4, &dynamic, current);
    assert_eq!(to(3), Ok(4));
    assert_eq!(to(13), Ok(14));
    assert_eq!(to(29), Ok(24));
}

#[test]
fn position_offset_for_series_aligned_by_hand() {
    let a = axial(20, 0.0, 5.0);
    let mut b = axial(20, 1000.0, 5.0);
    b.frame_of_reference_uid = Some("other".into());
    let mode = FrameSync::PositionOffset(1000.0);
    assert_eq!(
        sync_frame(mode, &rules(), &a, 6, &b, 0),
        Err(Refusal::DifferentFrameOfReference)
    );
    let trusting = SpaceRules {
        any_frame_of_reference: true,
        ..rules()
    };
    assert_eq!(sync_frame(mode, &trusting, &a, 6, &b, 0), Ok(6));
}

#[test]
fn counting_modes() {
    let (a, b) = (axial(11, 0.0, 5.0), axial(21, 0.0, 5.0));
    let go = |mode, i| sync_frame(mode, &rules(), &a, i, &b, 0);
    assert_eq!(go(FrameSync::Index, 7), Ok(7));
    assert_eq!(
        sync_frame(FrameSync::Index, &rules(), &b, 18, &a, 0),
        Ok(10)
    );
    assert_eq!(go(FrameSync::Proportional, 0), Ok(0));
    assert_eq!(go(FrameSync::Proportional, 5), Ok(10));
    assert_eq!(go(FrameSync::Proportional, 10), Ok(20));
    let pair = FrameSync::Relative {
        source: 4,
        target: 9,
    };
    assert_eq!(go(pair, 4), Ok(9));
    assert_eq!(go(pair, 6), Ok(11));
    let low = FrameSync::Relative {
        source: 4,
        target: 1,
    };
    // Stops at the end, and finds the way back.
    assert_eq!((go(low, 0), go(low, 5)), (Ok(0), Ok(2)));
    assert_eq!(go(FrameSync::Off, 1), Err(Refusal::Off));
    assert_eq!(go(FrameSync::Index, 11), Err(Refusal::Empty));
    let sag = series(vec![
        slice([30.0, 0.0, 100.0], SAGITTAL, [100, 101], 1.0);
        11
    ]);
    assert_eq!(
        sync_frame(FrameSync::Index, &rules(), &a, 2, &sag, 0),
        Err(Refusal::NotParallel)
    );
}

// ------------------------------------------------------- whole viewports

fn header(modality: &str, unit: PixelUnit) -> FrameHeader {
    FrameHeader {
        file: std::sync::Arc::new(FileHeader {
            modality: Some(modality.into()),
            ..FileHeader::default()
        }),
        unit,
        ..FrameHeader::default()
    }
}

#[test]
fn letters_that_are_a_guess_say_so() {
    let mut header = header("OT", PixelUnit::Other(String::new()));
    header.geometry = Some(slice([0.0; 3], AXIAL, [100, 100], 1.0).plane);
    let view = ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    let of = |header: &FrameHeader| {
        let l = header_edge_labels(header, &view);
        [l.left, l.right, l.top, l.bottom]
    };
    assert_eq!(of(&header), ["R", "L", "A", "P"]);
    std::sync::Arc::make_mut(&mut header.file).sides_unknown = true;
    assert_eq!(of(&header), ["R?", "L?", "A?", "P?"]);
    header.geometry = None;
    assert_eq!(of(&header), [""; 4]);
}

#[test]
fn viewports_follow_with_separate_switches() {
    let ct = axial(20, 0.0, 5.0);
    // Half the pixel size, and an origin moved by 10 mm in x.
    let fine = series(
        (0..20)
            .map(|i| slice([10.0, 0.0, 5.0 * i as f64], AXIAL, [200, 200], 0.5))
            .collect(),
    );
    let mut a = Viewport::new(20, [400.0, 400.0]);
    let mut b = Viewport::new(20, [300.0, 200.0]);
    a.set_image(image([100, 100]));
    b.set_image(image([200, 200]));
    a.apply(Command::GoTo(7));
    a.apply(Command::SetZoom(Zoom::Scale(3.0)));
    a.apply(Command::Pan {
        dx: -30.0,
        dy: 15.0,
    });
    a.apply(Command::DragWindow { dx: 20.0, dy: 5.0 });
    let (ha, hb) = (
        header("CT", PixelUnit::Hounsfield),
        header("CT", PixelUnit::Hounsfield),
    );
    let peer_a = SyncPeer {
        geometry: &ct,
        header: &ha,
    };
    let peer_b = SyncPeer {
        geometry: &fine,
        header: &hb,
    };
    let mut settings = SyncSettings::default();
    let before = b.clone();
    let done = sync_viewport(&settings, &a, peer_a, &mut b, peer_b);
    assert_eq!(done.frame, Ok(7));
    assert_eq!(
        (done.window, done.zoom_pan),
        (Err(Refusal::Off), Err(Refusal::Off))
    );
    assert_eq!(b.windowing(), before.windowing());
    assert_eq!(b.view(), before.view());

    settings.window = true;
    settings.zoom_pan = true;
    let done = sync_viewport(&settings, &a, peer_a, &mut b, peer_b);
    assert_eq!((done.window, done.zoom_pan), (Ok(()), Ok(())));
    assert_eq!(b.windowing(), a.windowing());
    assert!(!b.can_undo());
    // The same patient point in the middle, and a point 10 mm away equally far on screen.
    let patient = |v: &Viewport, g: &SeriesGeometry, dx: f64| {
        let [w, h] = v.size();
        let p = v.screen_to_pixel([w / 2.0 + dx, h / 2.0]).unwrap();
        g.slice(7).unwrap().plane.pixel_to_patient(p[0], p[1])
    };
    for dx in [0.0, 30.0] {
        let (p, q) = (patient(&a, &ct, dx), patient(&b, &fine, dx));
        (0..3).for_each(|i| close(p[i], q[i]));
    }

    let mr = header("MR", PixelUnit::Unspecified);
    let peer_mr = SyncPeer {
        geometry: &fine,
        header: &mr,
    };
    let done = sync_viewport(&settings, &a, peer_a, &mut b, peer_mr);
    assert_eq!(done.window, Err(Refusal::DifferentUnit));
}
