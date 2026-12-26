//! Planes that are printed or put into an e-mail, without a printer and without a message.

use super::super::save::{Content, Order, Stopped};
use super::*;
use crate::made::{Made, To};
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::Duration;
use viewer_engine::{CancelToken, Identity};
use viewer_film::Scale;
use viewer_types::Pixels;

const EMPTY: &str = "a page";

fn printed(p: &mut Program) -> &mut crate::print::page::PrintPage {
    let pages = &mut app(p).features.print.pages;
    pages.values_mut().last().expect(EMPTY)
}

fn collected(p: &mut Program) -> crate::print::Collected {
    let library = app(p).library().unwrap().clone();
    let made = printed(p).made.clone().expect("of the window");
    made.collect(&library, &CancelToken::default()).unwrap()
}

#[test]
fn a_fused_plane_is_printed_in_its_colours_and_true_size() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = fuse(&mut p, "PET");
    let s = scene(&mut p, tab);
    s.apply(Move::MoveCrosshair { to: data::HOT });
    let [x, y, z] = data::HOT;
    s.keep_measure(View::Axial, vec![[x - 15.0, y, z], [x + 15.0, y, z]]);
    // Nothing to do with this plane.
    s.keep_measure(View::Axial, vec![[x, y, z - 40.0], [x + 9.0, y, z - 40.0]]);
    s.active = View::Axial;
    // The hot spot is in the middle of the colours and not white.
    let over = s.over.as_mut().unwrap();
    let value = over.fusion.read(data::HOT).overlay.unwrap().value;
    let window = &mut over.layer.look.window;
    (window.center, window.width) = (value, value * 2.0);
    let study = s.saving.study.unwrap();
    let flat = seen_flat(s);
    until(&mut p, "both are kept", settled);
    let library = app(&mut p).library().unwrap().clone();
    let before = library.series(study).unwrap().len();

    app(&mut p).request(Request::To(Kind::Mpr, Command::HandOn(tab, To::Paper)));
    until(&mut p, "the pages", |a| {
        let pages = &a.features.print.pages;
        pages.values().last().is_some_and(|p| p.settled())
    });
    let page = printed(&mut p);
    assert_eq!(page.trouble(), None);
    assert_eq!(page.pages(), 1);
    page.form.true_size = true;
    p.run_steps(2);
    until(&mut p, "true size", |a| {
        a.features.print.pages.values().all(|p| p.settled())
    });
    let film = printed(&mut p).film().unwrap().clone();
    assert_eq!(film.scales(0).collect::<Vec<_>>(), [Scale::True]);
    p.run_steps(2);
    p.get_by_label_contains("Computed images");
    assert!(p.query_by_label("All series").is_none());

    let all = collected(&mut p);
    let [picture] = all.pictures.as_slice() else {
        panic!("{} pictures", all.pictures.len());
    };
    let header = &picture.header;
    let plane = header.geometry.expect("a place");
    assert!((plane.origin[2] - z).abs() < 1e-6);
    let spacing = header.pixel_spacing.unwrap();
    assert!((spacing[0] - flat.col_spacing).abs() < 1e-9);
    let words = &header.joined.as_ref().unwrap().words;
    assert!(words.starts_with("Computed: MPR axial"), "{words}");
    assert!(words.contains("PT series on top of CT series"), "{words}");
    assert!(words.contains("WL"), "{words}");

    // The hot spot has the colour of the table.
    let frame = picture.maker.as_ref().unwrap();
    let frame = frame.make(
        &viewer_engine::DicomSource::default(),
        &CancelToken::default(),
    );
    let frame = frame.unwrap().frame;
    let Pixels::Rgba8(rgba) = &frame.pixels else {
        panic!("no colours");
    };
    let colour = |at: Vec3| {
        let (c, r, away) = plane.patient_to_pixel(at);
        assert!(away.abs() < 1e-6);
        let i = (r.round() as usize * frame.width as usize + c.round() as usize) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    let hot = colour(data::HOT);
    assert!(hot[0] > hot[2], "{hot:?}");

    // The length lies on the image where it was made, 30 mm long. The other one is far away.
    let [drawing] = &*all.drawings[0] else {
        panic!("{} measurements", all.drawings[0].len());
    };
    let marks = drawing.marks(false).unwrap();
    let viewer_film::Mark::Line { points, dashed, .. } = &marks[0] else {
        panic!("no line");
    };
    let long = (points[1][0] - points[0][0]) * plane.col_spacing;
    assert!((long - 30.0).abs() < 1e-6 && !dashed, "{long}");
    let viewer_film::Mark::Label { lines, .. } = &marks[1] else {
        panic!("no text");
    };
    assert!(lines[0].starts_with("3.00 cm"), "{lines:?}");

    // Nothing of it is in the library, and nothing comes back after a new start.
    assert_eq!(library.series(study).unwrap().len(), before);
    let saved = crate::feature::Feature::save(&app(&mut p).features.print);
    assert_eq!(saved.as_array().unwrap().len(), 0);
}

fn seen_flat(s: &Scene) -> viewer_types::PlaneGeometry {
    let order = s.one_plane(View::Axial).unwrap();
    let super::super::save::Content::Flat(all, _) = order.content else {
        panic!("it is flat");
    };
    all[0].plane
}

#[test]
fn planes_go_into_an_email_without_a_word_that_somebody_typed() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = fuse(&mut p, "PET");
    let s = scene(&mut p, tab);
    // What the window writes, as somebody may have typed it.
    s.base.name = "CT Example^Typed".into();
    s.over.as_mut().unwrap().layer.name = "PT Example^Typed".into();
    let made = s.picture_of(&View::ALL).unwrap();
    app(&mut p).with_features(|_, cx| crate::made::hand_on(made, To::Mail, cx.services));
    until(&mut p, "the pictures", |a| {
        let pages = &a.features.movie.pages;
        pages.values().last().is_some_and(|p| p.settled())
    });
    let page = app(&mut p).features.movie.pages.values().last().unwrap();
    assert!(page.for_mail && !page.form.patient);
    assert_eq!((page.trouble(), page.count()), (None, 3));
    let film = page.film().unwrap();
    assert_eq!(film.layout().identity, Identity::HideAll);
    p.run_steps(2);
    p.get_by_label("Into an e-mail…").click();
    p.run_steps(2);
    until(&mut p, "written", |a| {
        let mut pages = a.features.mail.pages.values();
        a.features.movie.pages.is_empty() && pages.any(|m| m.prepared.is_some())
    });
    let page = app(&mut p).features.mail.pages.values().last().unwrap();
    let made = page.prepared.clone().unwrap().unwrap();
    assert!(!made.identified);
    assert_eq!(made.files.len(), 3);

    // What stands on them.
    let s = scene(&mut p, tab);
    let made = s.picture_of(&View::ALL).unwrap();
    let library = app(&mut p).library().unwrap().clone();
    let all = made.collect(&library, &CancelToken::default()).unwrap();
    for picture in &all.pictures {
        let words = &picture.header.joined.as_ref().unwrap().words;
        assert!(!words.contains("Example"), "{words}");
    }
    let last = *app(&mut p).features.mail.pages.keys().last().unwrap();
    app(&mut p).request(Request::Close(FeatureTab(Kind::Mail, last)));
    p.run_steps(3);
}

/// A picture that this makes, whatever the window shows.
fn made_by(
    s: &Scene,
    make: impl Fn(&Stopped) -> Result<([u32; 2], Vec<f32>), String> + Send + 'static,
) -> Made {
    let mut order = s.one_plane(View::Axial).unwrap();
    order.content = Content::Bent(Box::new(make));
    Made::of_planes("Test".into(), vec![(order, Vec::new())])
}

const GREY: ([u32; 2], [f32; 16]) = ([4, 4], [0.0; 16]);

#[test]
fn pictures_that_a_page_gave_up_are_there_for_the_next_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let base = series(&mut p, 3001, "CT");
    let tab = start(&mut p, Command::OpenSeries(base));
    until(&mut p, "the series", settled);
    let library = app(&mut p).library().unwrap().clone();

    // The page closes while they are made, and the work hears of it.
    let first = CancelToken::default();
    let closes = first.clone();
    let made = made_by(scene(&mut p, tab), move |stopped| {
        closes.cancel();
        match stopped() {
            true => Err("it was cancelled".into()),
            false => Ok((GREY.0, GREY.1.to_vec())),
        }
    });
    assert!(made.collect(&library, &first).is_err());
    let again = made.collect(&library, &CancelToken::default()).unwrap();
    assert_eq!(again.pictures.len(), 1);

    // Something that passes, such as a file that another program has.
    let faults = Mutex::new(1);
    let made = made_by(scene(&mut p, tab), move |_| {
        let mut faults = faults.lock().unwrap();
        if *faults > 0 {
            *faults -= 1;
            return Err("the file is in use".into());
        }
        Ok((GREY.0, GREY.1.to_vec()))
    });
    let collect = || made.collect(&library, &CancelToken::default());
    assert_eq!(collect().unwrap_err(), "the file is in use");
    assert_eq!(collect().unwrap().pictures.len(), 1);
}

#[test]
fn a_page_that_waits_for_another_one_can_end() {
    const LONG: Duration = Duration::from_secs(60);
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let base = series(&mut p, 3001, "CT");
    let tab = start(&mut p, Command::OpenSeries(base));
    until(&mut p, "the series", settled);
    let library = app(&mut p).library().unwrap().clone();
    let (begun, has_begun) = channel();
    let (go, may_go) = channel::<()>();
    let made = made_by(scene(&mut p, tab), move |_| {
        begun.send(()).unwrap();
        may_go.recv_timeout(LONG).map_err(|e| e.to_string())?;
        Ok((GREY.0, GREY.1.to_vec()))
    });
    let (made, library) = (&made, &library);
    std::thread::scope(|scope| {
        let collect = |cancel: CancelToken| {
            let (sender, result) = channel();
            scope.spawn(move || {
                let all = made.collect(library, &cancel);
                sender.send(all.map(|c| c.pictures.len())).unwrap();
            });
            result
        };
        let first = collect(CancelToken::default());
        has_begun.recv_timeout(LONG).unwrap();
        let (closes, stays) = (CancelToken::default(), CancelToken::default());
        let [second, third] = [&closes, &stays].map(|c| collect(c.clone()));
        closes.cancel();
        let ended = second.recv_timeout(LONG);
        go.send(()).unwrap();
        assert!(ended.expect("it ends before the others").is_err());
        // Made once for both.
        assert_eq!(first.recv_timeout(LONG).unwrap(), Ok(1));
        assert_eq!(third.recv_timeout(LONG).unwrap(), Ok(1));
        assert!(has_begun.try_recv().is_err());
    });
}

/// The window lets nobody lay such a series over. The pictures ask the files once more, all of
/// them in the same place.
#[test]
fn no_picture_is_made_of_two_patients() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = fuse(&mut p, "PET");
    let other = series(&mut p, 3000, "Straight");
    let library = app(&mut p).library().unwrap().clone();
    let fused = |p: &mut Program| -> Order {
        let mut order = scene(p, tab).one_plane(View::Axial).unwrap();
        assert!(order.on_top.is_some());
        order.on_top = Some(other);
        order
    };
    let made = Made::of_planes("Test".into(), vec![(fused(&mut p), Vec::new())]);
    let why = made.collect(&library, &CancelToken::default()).unwrap_err();
    assert!(why.contains("the files name two patients"), "{why}");
    let order = fused(&mut p);
    app(&mut p).with_features(|f, cx| {
        let window = f.mpr.window_mut(tab).unwrap();
        let saving = &mut window.scene_mut().unwrap().saving;
        saving.start(order, cx.services);
    });
    until(&mut p, "an answer", |a| {
        let scene = a.features.mpr.window(tab).and_then(|w| w.scene());
        scene.is_some_and(|s| s.saving.said.is_some())
    });
    let said = scene(&mut p, tab).saving.said.clone().unwrap().unwrap_err();
    assert!(said.contains(&why), "{said}");
    // Also when only the series on top is seen, as the names are those of the other one.
    scene(&mut p, tab).show = super::super::scene::Show::Over;
    let order = scene(&mut p, tab).one_plane(View::Axial).unwrap();
    assert!(order.layers.len() == 1 && order.on_top.is_some());
}

/// Every line that the window has drawn, as points of the window.
fn lines_in_window(p: &Program) -> Vec<Vec<Pos2>> {
    use eframe::egui::{Shape, epaint::PathShape};
    let shapes = p.output().shapes.iter();
    let line = |s: &eframe::egui::epaint::ClippedShape| match &s.shape {
        Shape::Path(PathShape { points, .. }) => Some(points.clone()),
        Shape::LineSegment { points, .. } => Some(points.to_vec()),
        _ => None,
    };
    shapes.filter_map(line).collect()
}

/// Each kind on paper has the line and the words that it has in the window, and what somebody
/// has typed only with the name of the patient.
#[test]
fn every_kind_of_measurement_is_printed_as_the_window_shows_it() {
    use viewer_film::{Ends, Mark};
    use viewer_library::SpaceShape as S;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let s = scene(&mut p, tab);
    let [x, y, z] = data::HOT;
    s.apply(Move::MoveCrosshair { to: data::HOT });
    let at = |points: &[[f64; 2]]| -> Vec<Vec3> {
        points.iter().map(|[a, b]| [x + a, y + b, z]).collect()
    };
    let corners = [[-9.0, -6.0], [9.0, -6.0], [9.0, 6.0], [-9.0, 6.0]];
    let round: Vec<[f64; 2]> = (0..40)
        .map(|i| f64::from(i) * std::f64::consts::TAU / 40.0)
        .map(|a| [30.0 + 7.0 * a.cos(), -30.0 + 7.0 * a.sin()])
        .collect();
    let kinds: [(&[[f64; 2]], Option<S>); 10] = [
        (&[[-30.0, -20.0], [-10.0, -20.0]], None),
        (&[[-30.0, 20.0], [-30.0, 5.0], [-15.0, 5.0]], None),
        (&[[2.0, 3.0]], None),
        (&corners, Some(S::Rectangle)),
        (&corners, Some(S::Oval)),
        (
            &[[20.0, 20.0], [35.0, 20.0], [35.0, 30.0]],
            Some(S::OpenPolygon),
        ),
        (
            &[[-35.0, 30.0], [-20.0, 30.0], [-20.0, 45.0]],
            Some(S::ClosedPolygon),
        ),
        (&round, Some(S::Pencil)),
        (&[[10.0, -40.0], [25.0, -45.0]], Some(S::Arrow)),
        (&[[-40.0, -40.0]], Some(S::Text)),
    ];
    for (points, shape) in kinds {
        s.keep_shape(View::Axial, at(points), shape);
    }
    // Three have a name that somebody has typed; an arrow and a text have nothing else.
    let mut all = s.measured();
    all[3].name = "Typed one".into();
    all[8].name = "Typed arrow".into();
    all[9].name = "Typed text".into();
    let store = Arc::clone(&s.measures.store.as_ref().unwrap().1);
    store.change(&super::super::measure::Change::new(&[], &all));
    // More of them than the window reads in one frame: paper has all values at once.
    let printed = |s: &Scene| -> Vec<Vec<Mark>> {
        let plane = seen_flat(s);
        let drawings = s.drawings(View::Axial, &plane);
        assert!(drawings[9].is_text && drawings[9].marks(false).is_none());
        let marks = drawings.iter().map(|d| d.marks(true).unwrap());
        marks.collect()
    };
    let first = printed(s);
    p.run_steps(8);
    let lines = lines_in_window(&p);
    let seen = p.query_all_by_label_contains("Axial").next().is_some();
    assert!(seen);
    let texts = testing::texts(&p, p.ctx.content_rect());
    let s = scene(&mut p, tab);
    let marks = printed(s);
    assert_eq!(marks, first, "the same values as later in the window");
    let (paper, view) = (seen_flat(s), s.planes.output(View::Axial).plane);
    let on_screen = |pixel: &[f64; 2]| {
        let (c, r, _) = view.patient_to_pixel(paper.pixel_to_patient(pixel[0], pixel[1]));
        super::at(s, View::Axial, [c, r])
    };
    for (marks, (points, shape)) in marks.iter().zip(kinds) {
        let Some(Mark::Label { lines: words, .. }) = marks.last() else {
            panic!("no words: {shape:?}");
        };
        for word in words {
            assert!(texts.contains(word), "{shape:?}: {word} in {texts:?}");
        }
        match &marks[0] {
            Mark::Ring { .. } => assert_eq!(points.len(), 1),
            Mark::Line {
                points: drawn,
                ends,
                dashed,
                ..
            } => {
                assert!(!dashed);
                assert_eq!(*ends == Ends::Arrow, shape == Some(S::Arrow));
                let mut drawn: Vec<Pos2> = drawn.iter().map(on_screen).collect();
                if shape == Some(S::Arrow) {
                    // The end with the arrow is the head, which is the first point.
                    drawn.reverse();
                }
                let same = |l: &Vec<Pos2>| {
                    l.len() == drawn.len()
                        && l.iter().zip(&drawn).all(|(a, b)| a.distance(*b) < 0.1)
                };
                assert!(lines.iter().any(same), "{shape:?}");
            }
            other => panic!("{other:?}"),
        }
    }
    let label = |marks: &[Mark]| match marks.last() {
        Some(Mark::Label { lines, .. }) => lines.join("|"),
        _ => String::new(),
    };
    assert!(label(&marks[3]).starts_with("Typed one|Area 2.160 cm"));
    assert!(label(&marks[4]).starts_with("Area 1.696 cm"));
    assert_eq!(label(&marks[9]), "Typed text");
    let drawings = s.drawings(View::Axial, &paper);
    let without = drawings[3].marks(false).unwrap();
    assert!(label(&without).starts_with("Area 2.160 cm"));
    // The arrow stays without its words.
    assert_eq!(drawings[8].marks(false).unwrap().len(), 1);

    // One slice further they are marked, on paper too.
    s.apply(Move::Scroll {
        view: View::Axial,
        steps: 1.0,
    });
    let beside = printed(s);
    assert_eq!(beside.len(), 10);
    for marks in &beside {
        assert!(label(marks).ends_with("Beside this plane"));
        assert!(!matches!(marks[0], Mark::Line { dashed: false, .. }));
    }
}
