//! Thick slabs with the tools of the bar, on the made-up studies of the MPR part.

use super::slab::Slab;
use super::{State, StudyView};
use crate::app::App;
use crate::testing::*;
use eframe::egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use std::path::Path;
use viewer_engine::{Command, SlabKind};
use viewer_types::Pixels;

fn program(folder: &Path, study: &str) -> Program {
    let mut p = with_data(
        folder,
        make_test_data::mpr::STUDIES,
        make_test_data::mpr::make,
    );
    app(&mut p).report = None;
    open(&mut p, study);
    alone(&mut p);
    p
}

fn study(p: &mut Program) -> &mut StudyView {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap()
}

/// One tile, so that the labels are there once.
fn alone(p: &mut Program) {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.set_layout(id, 1, 1);
    settle(p);
}

fn settle(p: &mut Program) {
    p.run_steps(2);
    until(p, "view", |a: &App| view(a).is_some_and(StudyView::settled));
}

fn show(p: &mut Program, description: &str) {
    let rows = study(p).series_rows().to_vec();
    let id = rows
        .iter()
        .find(|s| s.description == description)
        .unwrap()
        .id;
    let a = app(p);
    let view = view(a).unwrap().id;
    a.with_view(view, |v, s| v.show_series(0, id, s));
    settle(p);
}

fn go(p: &mut Program, image: usize) {
    study(p).apply(Command::GoTo(image - 1));
    settle(p);
}

fn set(p: &mut Program, kind: SlabKind, images: usize) {
    let slab = Some(Slab { kind, images });
    study(p).active_mut().unwrap().set_slab(slab);
    settle(p);
}

fn values(p: &mut Program) -> Vec<f32> {
    let (_, frame) = study(p).active().unwrap().shown().expect("an image");
    match &frame.frame.pixels {
        Pixels::Gray(v) => v.to_vec(),
        Pixels::Rgba8(_) => panic!("grey"),
    }
}

/// The texts on the image.
fn written(p: &mut Program) -> Vec<String> {
    let cells = study(p).active().unwrap().cells();
    let all = cells.iter().flat_map(|c| &c.written);
    all.map(|(text, _)| text.clone()).collect()
}

#[test]
fn a_slab_has_the_values_of_its_images_and_says_what_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3000");
    show(&mut p, "Straight");
    let single: Vec<Vec<f32>> = (30..36)
        .map(|i| {
            go(&mut p, i);
            values(&mut p)
        })
        .collect();
    go(&mut p, 30);
    choose(&mut p, "Thick slab", "MIP - Maximum");
    settle(&mut p);
    let chosen = study(&mut p).active().unwrap().slab();
    let usual = Slab {
        kind: SlabKind::Max,
        images: 5,
    };
    assert_eq!(chosen, Some(usual));
    for (kind, images) in [
        (SlabKind::Max, 5),
        (SlabKind::Min, 5),
        (SlabKind::Mean, 3),
        (SlabKind::Max, 6),
    ] {
        set(&mut p, kind, images);
        for (i, v) in values(&mut p).iter().enumerate() {
            let all = single[..images].iter().map(|s| f64::from(s[i]));
            let wanted = match kind {
                SlabKind::Max => all.fold(f64::MIN, f64::max),
                SlabKind::Min => all.fold(f64::MAX, f64::min),
                SlabKind::Mean => all.sum::<f64>() / images as f64,
            };
            assert_eq!(*v, wanted as f32, "{kind:?} {images} {i}");
        }
        // Which images, and no box over the image.
        let (name, mm) = (kind.name(), 2 * images);
        let wanted = format!("30-{} of 59, {name} {mm}.00 mm", 29 + images);
        let texts = written(&mut p);
        assert!(texts.contains(&wanted), "{wanted}: {texts:?}");
        assert!(!texts.iter().any(|t| t.contains("images")), "{texts:?}");
    }
    // Always, also when the annotations are switched off.
    app(&mut p).settings_mut().viewer.annotations = false;
    p.run_steps(2);
    let texts = written(&mut p);
    assert_eq!(texts, ["MIP of 6 images, 12.00 mm"]);
    app(&mut p).settings_mut().viewer.annotations = true;

    // Behind the value under the pointer, too.
    let image = p.get_by_label("Image 30 of 59").rect();
    p.hover_at(image.center());
    p.run_steps(2);
    let probe = |t: &String| t.contains("HU") && t.ends_with("(MIP of 6)");
    assert!(written(&mut p).iter().any(probe), "{:?}", written(&mut p));

    // Scrolling takes the slab along, and it ends with the series.
    wheel(&mut p, -1.0, Modifiers::NONE);
    settle(&mut p);
    assert_eq!(shown(&mut p), (31, shown(&mut p).1, true));
    p.key_press(Key::End);
    settle(&mut p);
    go(&mut p, 56);
    let text = "MIP of 4 images, 8.00 mm: the series ends, 6 asked for";
    assert!(
        written(&mut p).iter().any(|t| t == text),
        "{:?}",
        written(&mut p)
    );

    choose(&mut p, "Thick slab", "Off");
    settle(&mut p);
    go(&mut p, 31);
    assert_eq!(values(&mut p), single[1]);
    assert!(!written(&mut p).iter().any(|t| t.contains("MIP")));
}

#[test]
fn there_is_no_slab_over_missing_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3000");
    show(&mut p, "Two slices missing");
    go(&mut p, 28);
    set(&mut p, SlabKind::Mean, 5);
    let state = study(&mut p).active().unwrap().state();
    let State::Failed(reason) = state else {
        panic!("{state:?}");
    };
    assert!(reason.contains("between images 29 and 30"), "{reason}");
    assert!(study(&mut p).active().unwrap().shown().is_none());
    // Nor over the two images beside the hole alone.
    go(&mut p, 29);
    set(&mut p, SlabKind::Mean, 2);
    let state = study(&mut p).active().unwrap().state();
    assert!(
        matches!(&state, State::Failed(why) if why.contains("missing")),
        "{state:?}"
    );
    go(&mut p, 24);
    set(&mut p, SlabKind::Mean, 5);
    assert_eq!(study(&mut p).active().unwrap().state(), State::Shown);

    show(&mut p, "Tilted");
    set(&mut p, SlabKind::Mean, 5);
    let text = written(&mut p).join("\n");
    assert!(text.contains("15\u{b0} off the normal"), "{text}");
}

#[test]
fn a_slab_comes_back_and_is_printed_as_a_slab() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3000");
    show(&mut p, "Straight");
    go(&mut p, 20);
    set(&mut p, SlabKind::Min, 7);
    let saved = study(&mut p).save();
    let text = serde_json::to_string(&saved).unwrap();
    let again: super::SavedView = serde_json::from_str(&text).unwrap();
    assert_eq!(again, saved);
    let slab = again.pictures()[0].as_ref().unwrap().slab;
    assert_eq!(slab.map(|s| (s.kind, s.images)), Some((SlabKind::Min, 7)));

    let library = app(&mut p).library().unwrap().clone();
    let source = crate::films::source();
    let collect = |what| {
        let order = crate::print::collect::Order {
            study: saved.study().unwrap(),
            shown: Some(saved.clone()),
            what,
            every: 1,
            same_part: true,
            shutter: true,
            smooth: true,
            made: None,
        };
        crate::print::collect::collect(
            &library,
            &source,
            &order,
            None,
            &Default::default(),
            &mut |_, _| {},
        )
    };
    use crate::print::collect::What;
    for what in [What::Shown, What::Image] {
        let printed = collect(what).unwrap();
        let picture = &printed.pictures[0];
        let words = picture.header.done_to_it();
        assert!(words[0].starts_with("MinIP of 7 images"), "{words:?}");
        let made = picture.maker.as_ref().unwrap();
        let made = made.make(&source, &Default::default()).unwrap();
        let shown = study(&mut p).active().unwrap().shown().unwrap().1.clone();
        assert_eq!(made.range, shown.range);
        assert_eq!(made.header, shown.header);
    }
    let series = study(&mut p).active().unwrap().row.id;
    let printed = collect(What::Series(series)).unwrap();
    assert_eq!(printed.pictures.len(), 59);
    assert!(
        printed
            .notes
            .iter()
            .any(|n| n.contains("not the thick slab"))
    );
}
