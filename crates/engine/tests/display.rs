//! Cine, layout, hanging protocols and annotation text.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use viewer_engine::*;
use viewer_types::{Frame, Pixels, VoiFunction, Window};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// ------------------------------------------------------------------- cine

fn cine(frames: usize, rate: f64) -> Cine {
    Cine::new(
        frames,
        CineTiming {
            rate: Some(rate),
            bounce: false,
        },
    )
}

/// Frames at each multiple of 100 ms from one second on.
fn sequence(c: &Cine, n: u64) -> Vec<usize> {
    (0..n).map(|i| c.frame(ms(1000 + 100 * i))).collect()
}

#[test]
fn cine_sequences() {
    let mut c = cine(4, 10.0);
    c.play(2, ms(1000));
    assert_eq!(sequence(&c, 7), [2, 3, 0, 1, 2, 3, 0]);
    c.set_direction(Direction::Reverse, ms(1000));
    assert_eq!(sequence(&c, 5), [2, 1, 0, 3, 2]);

    let mut c = cine(4, 10.0);
    c.set_mode(CineMode::Bounce, ms(0));
    c.play(1, ms(1000));
    assert_eq!(sequence(&c, 9), [1, 2, 3, 2, 1, 0, 1, 2, 3]);
    c.set_direction(Direction::Reverse, ms(1000));
    assert_eq!(sequence(&c, 5), [1, 0, 1, 2, 3]);

    let mut c = cine(10, 10.0);
    c.set_mode(CineMode::Once, ms(0));
    c.set_range(3..=5, ms(0));
    c.play(0, ms(1000));
    assert_eq!(sequence(&c, 5), [3, 4, 5, 5, 5]);
    assert!(c.is_playing(ms(1100)) && !c.is_playing(ms(1200)));
    assert_eq!(c.next_change(ms(1200)), None);
    assert_eq!(c.stop(ms(5000)), 5);
    c.play(5, ms(1000));
    assert_eq!(c.frame(ms(1000)), 3);
}

#[test]
fn cine_keeps_its_speed_when_repaints_are_late() {
    let mut c = cine(1000, 25.0);
    c.play(0, ms(0));
    // Irregular repaints: the frame is always the one for the time that has passed.
    let mut random = Random::new(7);
    let mut now = 0.0;
    while now < 30.0 {
        now += random.range(0.001, 0.9);
        let shown = c.frame(Duration::from_secs_f64(now));
        assert_eq!(shown, (now * 25.0 + 1e-6) as usize);
    }
    // No drift after ten hours, and no rounding error on exact multiples.
    let mut c = cine(7, 30.0);
    c.play(0, ms(0));
    for i in 0..1000u64 {
        let step = 30 * 36_000 + i;
        let at = Duration::from_secs_f64(step as f64 / 30.0);
        assert_eq!(c.frame(at) as u64, step % 7);
    }
}

#[test]
fn cine_schedules_the_next_repaint() {
    let mut c = cine(5, 20.0);
    assert_eq!(c.next_change(ms(3)), None);
    c.play(0, ms(1000));
    let mut now = ms(1013);
    for expected in 1..20 {
        now += c.next_change(now).unwrap();
        assert_eq!(c.frame(now), expected % 5);
    }
    let mut single = cine(1, 20.0);
    single.play(0, ms(0));
    assert_eq!(
        (single.frame(ms(999)), single.next_change(ms(999))),
        (0, None)
    );
}

#[test]
fn cine_changes_without_a_jump() {
    let mut c = cine(100, 10.0);
    c.play(0, ms(0));
    // Half way through frame 5, at twice the speed: 25 ms left.
    c.set_rate(20.0, ms(550));
    assert_eq!(c.frame(ms(550)), 5);
    assert_eq!((c.frame(ms(574)), c.frame(ms(576))), (5, 6));
    let mut c = cine(10, 10.0);
    c.set_mode(CineMode::Bounce, ms(0));
    c.play(8, ms(0));
    // On the way back at frame 7, and it goes on that way.
    c.set_rate(5.0, ms(300));
    assert_eq!((c.frame(ms(300)), c.frame(ms(500))), (7, 6));
    c.set_range(0..=3, ms(500));
    assert_eq!(c.frame(ms(500)), 3);
}

#[test]
fn cine_defaults() {
    assert_eq!(
        Cine::new(5, CineTiming::default()).rate(),
        Cine::DEFAULT_RATE
    );
    assert_eq!(cine(5, 1e9).rate(), Cine::MAX_RATE);
    let sweep = CineTiming {
        rate: Some(15.0),
        bounce: true,
    };
    assert_eq!(Cine::new(5, sweep).mode(), CineMode::Bounce);
    let mut none = cine(0, 10.0);
    none.play(3, ms(0));
    assert_eq!(none.frame(ms(700)), 0);
}

// ----------------------------------------------------------------- layout

#[test]
fn cells_cover_the_area_without_overlap() {
    let area = Rect {
        x: 10.0,
        y: 20.0,
        width: 1001.0,
        height: 700.0,
    };
    for (rows, columns) in [(1, 1), (2, 3), (5, 7)] {
        let cells = Grid::new(rows, columns).split(area, 4.0);
        assert_eq!(cells.len(), (rows * columns) as usize);
        for (i, r) in cells.iter().enumerate() {
            assert_eq!(r.x.fract() + r.width.fract() + r.height.fract(), 0.0);
            let grid = Grid::new(rows, columns);
            let middle = (r.x + r.width / 2.0, r.y + r.height / 2.0);
            assert_eq!(grid.cell_at(area, 4.0, middle.0, middle.1), Some(i));
            if (i + 1) % columns as usize != 0 {
                assert_eq!(cells[i + 1].x - (r.x + r.width), 4.0);
            } else {
                assert_eq!(r.x + r.width, 1011.0);
            }
        }
    }
    let zero = Grid::new(0, 0);
    assert_eq!((zero.rows(), zero.columns()), (1, 1));
}

#[test]
fn grid_for_a_number_of_series() {
    let grid = |n, aspect| {
        let g = Grid::for_count(n, aspect);
        (g.rows(), g.columns())
    };
    assert_eq!(grid(1, 1.6), (1, 1));
    assert_eq!(grid(2, 1.6), (1, 2));
    assert_eq!(grid(4, 1.6), (2, 2));
    assert_eq!(grid(6, 1.6), (2, 3));
    assert_eq!(grid(2, 0.6), (2, 1));
    assert_eq!(grid(0, 1.6), (1, 1));
}

#[test]
fn tiles() {
    let mut t = Tiling {
        grid: Grid::new(2, 3),
        first: 0,
    };
    t.show(7, 20);
    assert_eq!(t.first, 2);
    t.show(3, 20);
    assert_eq!(t.first, 2);
    t.scroll(100, 20);
    assert_eq!(t.frames(20)[5], Some(19));
    t.scroll(-100, 4);
    assert_eq!(
        t.frames(4),
        [Some(0), Some(1), Some(2), Some(3), None, None]
    );
}

// ------------------------------------------------------- hanging protocols

const PROTOCOLS: &str = r#"[
  {"name": "CT", "modalities": ["CT"], "layout": {"grid": {"rows": 1, "columns": 2}}},
  {"name": "PET/CT", "modalities": ["CT", "PT"], "layout": {"all_series": {"max": 6}}},
  {"name": "Brain", "modalities": ["MR"], "descriptions": ["brain", "Schädel"],
   "layout": {"grid": {"rows": 2, "columns": 2}},
   "series": [
     {"description": ["T1"], "not_description": ["GD"], "plane": "axial"},
     {"description": ["T1", "gd"], "window": {"name": "Gd", "center": 500, "width": 900}},
     {"description": ["FLAIR"], "tiling": {"rows": 2, "columns": 2}}
   ]},
  {"name": "Any", "layout": {"grid": {"rows": 0, "columns": 1}}}
]"#;

fn study(modalities: &[&str], description: &str) -> StudySummary {
    StudySummary {
        modalities: modalities.iter().map(|m| (*m).to_owned()).collect(),
        description: Some(description.to_owned()),
    }
}

#[test]
fn protocols_are_data_and_the_most_specific_wins() {
    let list: Vec<HangingProtocol> = serde_json::from_str(PROTOCOLS).unwrap();
    let text = serde_json::to_string(&list).unwrap();
    assert_eq!(
        serde_json::from_str::<Vec<HangingProtocol>>(&text).unwrap(),
        list
    );
    let name = |s| select_protocol(&list, &s).map(|p| p.name.as_str());
    assert_eq!(name(study(&["CT"], "Chest")), Some("CT"));
    assert_eq!(name(study(&["PT", "CT"], "Whole body")), Some("PET/CT"));
    assert_eq!(name(study(&["MR"], "MR of BRAIN")), Some("Brain"));
    assert_eq!(name(study(&["MR"], "mrt SCHÄDEL")), Some("Brain"));
    assert_eq!(name(study(&["MR"], "Knee")), Some("Any"));
    assert_eq!(select_protocol(&list[..1], &study(&["OCT"], "")), None);
    assert!(serde_json::from_str::<HangingProtocol>(r#"{"name": "x"}"#).is_err());
}

#[test]
fn series_are_hung_by_rule_and_then_by_number() {
    let list: Vec<HangingProtocol> = serde_json::from_str(PROTOCOLS).unwrap();
    let s = |number, description: &str| SeriesSummary {
        modality: Some("MR".into()),
        description: Some(description.into()),
        number: Some(number),
        frames: 20,
        plane: PlaneKind::of([0.1, 0.0, -0.99]),
        ..SeriesSummary::default()
    };
    let series = [
        s(9, "t1 ax GD"),
        s(1, "Localizer"),
        s(3, "T1 ax"),
        s(2, "T2 ax"),
        s(4, "DWI"),
    ];
    let mut brain = list[2].clone();
    let order = |h: &Hanging| h.viewports.iter().map(|v| v.series).collect::<Vec<_>>();
    let h = hang(&brain, &series, 1.6);
    assert_eq!(order(&h), [Some(2), Some(0), Some(1), Some(3)]);
    assert_eq!(h.unplaced, [4]);
    assert_eq!(h.viewports[1].window.as_ref().unwrap().center, 500.0);
    brain.keep_empty = true;
    let h = hang(&brain, &series, 1.6);
    assert_eq!(order(&h), [Some(2), Some(0), None, Some(1)]);
    assert_eq!(h.viewports[2].tiling, Grid::new(2, 2));
    // More rules than cells: the series goes back to the others.
    brain.layout = LayoutRule::Grid(Grid::new(1, 1));
    assert_eq!(hang(&brain, &series, 1.6).unplaced, [1, 3, 4, 0]);
    brain.layout = LayoutRule::AllSeries { max: 3 };
    assert_eq!(hang(&brain, &[], 1.6).grid, Grid::new(1, 3));
    assert_eq!(PlaneKind::of([0.0, 0.7, 0.7]), None);
    assert_eq!(PlaneKind::of([0.0, 0.0, 0.0]), None);
}

/// R CC and L CC in the first row, R MLO and L MLO below, in whatever order they were taken.
#[test]
fn mammograms_hang_by_view_and_side() {
    let study = StudySummary {
        modalities: vec!["MG".into()],
        description: None,
    };
    let protocols = HangingProtocol::defaults();
    let protocol = select_protocol(&protocols, &study).unwrap();
    let hung = |views: &[(char, &'static str)]| {
        let of = |(i, (side, view)): (usize, &(char, &str))| SeriesSummary {
            modality: Some("MG".into()),
            number: Some(i as i32),
            laterality: Some(*side),
            projection: Some((*view).into()),
            frames: 1,
            ..SeriesSummary::default()
        };
        let series: Vec<_> = views.iter().enumerate().map(of).collect();
        let found = hang(protocol, &series, 1.6);
        let shown = found.viewports.iter().map(|v| views[v.series.unwrap()]);
        (found.grid, shown.collect::<Vec<_>>(), found.unplaced)
    };
    let usual = [('R', "CC"), ('L', "CC"), ('R', "MLO"), ('L', "MLO")];
    let taken = [('L', "MLO"), ('L', "CC"), ('R', "MLO"), ('R', "CC")];
    assert_eq!(hung(&taken), (Grid::new(2, 2), usual.to_vec(), vec![]));
    // What was taken in addition comes after them, by number.
    let more = [
        ('R', "XCCL"),
        ('L', "ML"),
        ('L', "MLO"),
        ('L', "CC"),
        ('L', "CC"),
        ('R', "MLO"),
        ('R', "CC"),
    ];
    let found = hung(&more);
    assert_eq!((found.1, found.2), (usual.to_vec(), vec![0, 1, 4]));
    // One breast.
    let one = hung(&[('L', "MLO"), ('L', "CC")]);
    assert_eq!(one.1, [('L', "CC"), ('L', "MLO")]);
    // Not known: as they were made.
    let unknown = [('B', "MLO"), ('R', "SPOT")];
    assert_eq!(hung(&unknown).1, unknown);
}

#[test]
fn a_series_is_shown_again_only_when_asked() {
    let s = |number| SeriesSummary {
        number: Some(number),
        ..SeriesSummary::default()
    };
    let mut p = HangingProtocol {
        layout: LayoutRule::Grid(Grid::new(2, 2)),
        ..HangingProtocol::named("Two by two")
    };
    let order = |p: &HangingProtocol, series: &[SeriesSummary]| {
        let h = hang(p, series, 1.6);
        h.viewports.iter().map(|v| v.series).collect::<Vec<_>>()
    };
    let two = [s(5), s(4)];
    assert_eq!(order(&p, &two), [Some(1), Some(0), None, None]);
    p.repeat = true;
    assert_eq!(order(&p, &two), [Some(1), Some(0), Some(1), Some(0)]);
    assert_eq!(order(&p, &[]), [None; 4]);
    // Those that were kept empty stay so.
    p.keep_empty = true;
    p.series = vec![SeriesRule {
        modality: Some("PT".into()),
        ..SeriesRule::default()
    }];
    assert_eq!(order(&p, &two), [None, Some(1), Some(0), Some(1)]);
}

#[test]
fn protocols_of_anybody_have_sizes_that_can_be_shown() {
    let text = r#"{"name": "x", "modalities": ["PT"], "new in 2040": true,
        "layout": {"grid": {"rows": 4000000000, "columns": 0}},
        "tiling": {"rows": 3, "columns": 900},
        "series": [{"window": {"name": "w", "center": 1, "width": 0}, "other": 1}],
        "window": {"values": {"center": 2.5, "width": -5}},
        "previous": {"same_modality": true}}"#;
    let p: HangingProtocol = serde_json::from_str(text).unwrap();
    let p = p.checked();
    assert_eq!(p.layout, LayoutRule::Grid(Grid::new(8, 1)));
    assert_eq!(p.tiling, Grid::new(3, 8));
    assert_eq!(p.series[0].window, None);
    assert_eq!(p.window, OpeningWindow::OfTheFile);
    assert!(p.window_is_for(Some("PT")) && !p.window_is_for(Some("CT")));
    assert!(HangingProtocol::named("").window_is_for(None));
    let all = |max| HangingProtocol {
        layout: LayoutRule::AllSeries { max },
        ..HangingProtocol::named("")
    };
    assert_eq!(all(0).checked(), all(1));
    assert_eq!(all(u32::MAX).checked(), all(16));
    for p in HangingProtocol::defaults() {
        assert_eq!(p.clone().checked(), p);
    }
}

#[test]
fn an_earlier_study_is_chosen_by_what_it_is() {
    let earlier = [
        study(&["MR"], "Knee"),
        study(&["CT", "PT"], " chest "),
        study(&["CT"], ""),
    ];
    let choose = |same_modality, same_description, now: &StudySummary| {
        let p = Previous {
            same_modality,
            same_description,
        };
        p.choose(now, &earlier)
    };
    let now = study(&["CT"], "Chest");
    assert_eq!(choose(false, false, &now), Some(0));
    assert_eq!(choose(true, false, &now), Some(1));
    assert_eq!(choose(true, true, &now), Some(1));
    assert_eq!(choose(true, true, &study(&["MR"], "Chest")), None);
    // Nothing is not a description.
    assert_eq!(choose(false, true, &study(&["CT"], "")), None);
    assert_eq!(Previous::default().choose(&now, &[]), None);
}

// ------------------------------------------------------------- annotations

#[test]
fn direction_letters() {
    assert_eq!(direction_label([1.0, 0.0, 0.0]), "L");
    assert_eq!(direction_label([-1.0, 0.0, 0.0]), "R");
    assert_eq!(direction_label([0.0, -1.0, 0.0]), "A");
    assert_eq!(direction_label([0.0, 0.0, 1.0]), "H");
    assert_eq!(direction_label([0.5, -0.8, 0.1]), "AL");
    assert_eq!(direction_label([-0.5, 0.6, -0.55]), "PFR");
    assert_eq!(direction_label([0.0; 3]), "");
}

#[test]
fn edge_letters_stay_right() {
    let mut v = Viewport::new(1, [500.0, 500.0]);
    v.set_image(image([100, 100]));
    let plane = |p| slice([0.0; 3], p, [100, 100], 1.0).plane;
    let at = |v: &Viewport, p| {
        let e = edge_labels(&plane(p), &v.view().unwrap());
        [e.left, e.right, e.top, e.bottom].join(" ")
    };
    assert_eq!(at(&v, AXIAL), "R L A P");
    assert_eq!(at(&v, CORONAL), "R L H F");
    assert_eq!(at(&v, SAGITTAL), "A P H F");
    v.apply(Command::FlipHorizontal);
    assert_eq!(at(&v, AXIAL), "L R A P");
    v.apply(Command::Rotate(std::f64::consts::FRAC_PI_2));
    // Clockwise: what was on top is now on the right.
    assert_eq!(at(&v, AXIAL), "P A L R");
    v.apply(Command::FlipVertical);
    assert_eq!(at(&v, AXIAL), "P A R L");
    v.apply(Command::Reset);
    v.apply(Command::Rotate(std::f64::consts::FRAC_PI_6));
    assert_eq!(at(&v, AXIAL), "RP LA AR PL");
}

fn named_header() -> FrameHeader {
    FrameHeader {
        file: Arc::new(FileHeader {
            patient_name: Some("Test^Anna^Maria".into()),
            patient_id: Some("ID-77".into()),
            patient_birth_date: Some("19700102".into()),
            patient_sex: Some("F".into()),
            accession_number: Some("ACC-9".into()),
            study_date: Some("20240131".into()),
            study_time: Some("101530.5".into()),
            study_description: Some("CT chest".into()),
            series_description: Some("Lung".into()),
            series_number: Some(3),
            modality: Some("CT".into()),
            ..FileHeader::default()
        }),
        width: 100,
        height: 80,
        geometry: Some(slice([0.0, 0.0, -12.5], AXIAL, [100, 80], 1.0).plane),
        slice_thickness: Some(1.25),
        ..FrameHeader::default()
    }
}

#[test]
fn corner_text_with_and_without_identity() {
    let header = named_header();
    let mut v = Viewport::new(120, [150.0, 120.0]);
    v.set_image(image([100, 80]));
    v.apply(Command::GoTo(4));
    let input = |identity| AnnotationInput {
        header: &header,
        viewport: &v,
        identity,
    };
    let layout = AnnotationLayout::default();
    let shown = annotate(&layout, &input(Identity::Show));
    assert_eq!(
        shown.top_right,
        [
            "Test, Anna Maria",
            "ID-77",
            "1970-01-02 F",
            "ACC-9",
            "CT chest",
            "CT Se: 3 Lung"
        ]
    );
    assert_eq!(
        shown.top_left,
        [
            "Image size: 100 x 80",
            "View size: 150 x 120",
            "WL: 40 WW: 400"
        ]
    );
    assert_eq!(
        shown.bottom_left,
        [
            "Zoom: 150%",
            "Im: 5/120",
            "Thickness: 1.25 mm Location: -12.50 mm"
        ]
    );
    assert_eq!(shown.bottom_right, ["Study: 2024-01-31 10:15:30"]);
    let hidden = annotate(&layout, &input(Identity::Hide));
    assert_eq!(hidden.top_right, ["CT chest", "CT Se: 3 Lung"]);
    let all = format!("{hidden:?}");
    for secret in ["Test", "Anna", "ID-77", "1970", "ACC-9"] {
        assert!(!all.contains(secret), "{secret}");
    }
    assert_eq!(hidden.bottom_left, shown.bottom_left);
    // For other people: no date and no free text either.
    let sent = annotate(&layout, &input(Identity::HideAll));
    assert_eq!(sent.top_right, ["CT Se: 3"]);
    assert!(sent.bottom_right.is_empty());
    assert_eq!(sent.bottom_left, shown.bottom_left);
    assert_eq!(sent.top_left, shown.top_left);
}

#[test]
fn one_line_about_the_slice() {
    let mut header = named_header();
    let mut v = Viewport::new(120, [150.0, 120.0]);
    v.set_image(image([100, 80]));
    let words = |h: &FrameHeader| viewer_engine::slice_words(h, &v).join(", ");
    assert_eq!(words(&header), "1.25 mm thick, at -12.5 mm, zoom 150%");
    header.acquisition.repetition_time_ms = Some(4_833.25);
    header.acquisition.echo_time_ms = Some(102.0);
    // Only for an MR.
    assert!(!words(&header).contains("TE"));
    header.file = Arc::new(FileHeader {
        modality: Some("MR".into()),
        ..FileHeader::default()
    });
    header.slice_thickness = Some(0.0);
    assert_eq!(words(&header), "at -12.5 mm, zoom 150%, TR 4833.25, TE 102");
}

/// Reports quote the number of the file.
#[test]
fn the_number_of_the_file_is_shown_where_it_differs() {
    let mut v = Viewport::new(120, [150.0, 120.0]);
    v.set_image(image([100, 80]));
    v.apply(Command::GoTo(4));
    let shown = |instance, frame_count, frame| {
        let header = FrameHeader {
            file: Arc::new(FileHeader {
                instance_number: instance,
                frame_count,
                ..FileHeader::default()
            }),
            frame,
            ..FrameHeader::default()
        };
        let input = AnnotationInput {
            header: &header,
            viewport: &v,
            identity: Identity::Hide,
        };
        let lines = annotate(&AnnotationLayout::default(), &input).bottom_left;
        assert_eq!(lines[1], "Im: 5/120");
        lines.get(2).cloned().unwrap_or_default()
    };
    assert_eq!(shown(Some(116), 1, 0), "Instance: 116");
    assert_eq!(shown(Some(-1), 1, 0), "Instance: -1");
    assert_eq!(shown(Some(5), 1, 0), "");
    assert_eq!(shown(None, 1, 0), "");
    // A file with all frames, in the order of their positions, and one of several files.
    assert_eq!(shown(Some(1), 120, 4), "");
    assert_eq!(shown(Some(1), 120, 115), "Frame: 116");
    assert_eq!(shown(Some(3), 30, 7), "Instance: 3 Frame: 8");
}

fn loaded(pixels: Pixels, header: FrameHeader) -> LoadedFrame {
    let frame = Frame {
        width: 2,
        height: 2,
        pixels,
        inverted: false,
        geometry: header.geometry,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    LoadedFrame::new(frame, Arc::new(header))
}

#[test]
fn value_under_the_cursor() {
    let gray = Pixels::Gray(vec![1.0, -32.0, 2.5, f32::NAN].into());
    let ct = FrameHeader {
        unit: PixelUnit::Hounsfield,
        ..named_header()
    };
    let f = loaded(gray.clone(), ct);
    assert_eq!(f.range, Some([-32.0, 2.5]));
    assert!(f.fractional);
    let p = probe(&f, [1.4, -0.4]).unwrap();
    assert_eq!(p.to_string(), "X: 1 Y: 0 Value: -32 HU");
    let at = p.position.unwrap();
    assert!((at[0] - 1.4).abs() < 1e-12 && at[2] == -12.5);
    assert_eq!(
        probe(&f, [0.0, 1.0]).unwrap().to_string(),
        "X: 0 Y: 1 Value: 2.50 HU"
    );
    assert!(probe(&f, [1.0, 1.0]).is_some());
    for outside in [[-0.6, 0.0], [1.5, 0.0], [0.0, 1.6], [f64::NAN, 0.0]] {
        assert_eq!(probe(&f, outside), None);
    }
    let pet = FrameHeader {
        unit: PixelUnit::Other("Bq/ml".into()),
        suv_factor: Some(0.5),
        ..FrameHeader::default()
    };
    assert_eq!(
        probe(&loaded(gray.clone(), pet), [0.0, 0.0])
            .unwrap()
            .to_string(),
        "X: 0 Y: 0 Value: 1 Bq/ml SUV: 0.50"
    );
    let suv = FrameHeader {
        unit: PixelUnit::SuvBodyWeight,
        suv_factor: Some(1.0),
        ..FrameHeader::default()
    };
    assert_eq!(
        probe(&loaded(gray, suv), [0.0, 0.0]).unwrap().to_string(),
        "X: 0 Y: 0 Value: 1.00 SUV"
    );
    let color = Pixels::Rgba8((0..16).collect::<Vec<u8>>().into());
    let f = loaded(color, FrameHeader::default());
    assert_eq!(f.range, None);
    assert_eq!(
        probe(&f, [1.0, 1.0]).unwrap().value,
        ProbeValue::Rgb([12, 13, 14])
    );
}

#[test]
fn scale_bar_lengths() {
    let mut v = Viewport::new(1, [500.0, 500.0]);
    v.set_image(image([500, 500]));
    let bar = |v: &Viewport, mm, max| scale_bar([mm, mm], &v.view().unwrap(), max).unwrap();
    // One screen pixel is 0.5 mm.
    let b = bar(&v, 0.5, 150.0);
    assert_eq!((b.label.as_str(), b.pixels), ("5 cm", 100.0));
    assert_eq!(bar(&v, 0.5, 100.0).label, "5 cm");
    assert_eq!(bar(&v, 0.5, 99.0).label, "2 cm");
    assert_eq!(bar(&v, 0.01, 100.0).label, "1 mm");
    assert_eq!(bar(&v, 0.001, 100.0).label, "100 µm");
    v.apply(Command::SetZoom(Zoom::Scale(10.0)));
    let b = bar(&v, 0.5, 150.0);
    assert_eq!((b.label.as_str(), b.pixels), ("5 mm", 100.0));
    assert_eq!(scale_bar([0.0, 0.0], &v.view().unwrap(), 100.0), None);
}

#[test]
fn window_text_for_narrow_windows() {
    let mut v = Viewport::new(1, [100.0, 100.0]);
    let mut pet = image([10, 10]);
    pet.fractional = true;
    pet.function = VoiFunction::LinearExact;
    v.set_image(pet);
    let layout = AnnotationLayout {
        top_left: vec![vec![AnnotationField::Window]],
        top_right: Vec::new(),
        bottom_left: Vec::new(),
        bottom_right: Vec::new(),
    };
    let header = FrameHeader::default();
    let mut text = |center, width| {
        v.apply(Command::SetWindowValues(Window { center, width }));
        let input = AnnotationInput {
            header: &header,
            viewport: &v,
            identity: Identity::Show,
        };
        annotate(&layout, &input).top_left[0].clone()
    };
    assert_eq!(text(2.5, 5.0), "WL: 2.50 WW: 5.00");
    assert_eq!(text(0.25, 0.5), "WL: 0.2500 WW: 0.5000");
    assert_eq!(text(40.2, 350.7), "WL: 40 WW: 351");
}

#[test]
fn the_function_of_the_file_is_told_and_can_be_left() {
    let mut v = Viewport::new(1, [100.0, 100.0]);
    let mut breast = image([10, 10]);
    breast.function = VoiFunction::Sigmoid;
    v.set_image(breast);
    let header = FrameHeader::default();
    let text = |v: &Viewport| {
        let input = AnnotationInput {
            header: &header,
            viewport: v,
            identity: Identity::Show,
        };
        annotation_field(AnnotationField::Window, &input).unwrap()
    };
    let before = v.windowing().unwrap();
    let numbers = format!("WL: {} WW: {}", before.window.center, before.window.width);
    assert_eq!(text(&v), format!("{numbers} SIGMOID"));

    v.apply(v.with_sigmoid(false).unwrap());
    let other = format!("{numbers} linear, not SIGMOID as in the file");
    assert_eq!(text(&v), other);
    let now = v.windowing().unwrap();
    assert_eq!(
        (now.window, now.function),
        (before.window, VoiFunction::Linear)
    );
    // Also when it was lost with another window.
    v.apply(Command::SetWindow(WindowChoice::Default));
    v.apply(Command::SetWindowValues(before.window));
    assert_eq!(text(&v), other);

    v.apply(v.with_sigmoid(true).unwrap());
    assert_eq!(v.windowing(), Some(before));
    // Nothing to choose for others.
    v.set_image(image([10, 10]));
    assert!(v.with_sigmoid(true).is_none());
}
