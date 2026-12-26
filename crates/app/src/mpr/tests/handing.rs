//! Planes that are printed or put into an e-mail, without a printer and without a message.

use super::*;
use crate::made::To;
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
    assert!(lines[0].starts_with("30.0"), "{lines:?}");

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
