//! Shutters in the program, on made-up images.

use super::shutter::NONE;
use super::{SavedView, StudyView};
use crate::app::App;
use crate::print::collect::{Collected, Order, What, collect};
use crate::testing::*;
use eframe::egui;
use std::path::Path;
use viewer_engine::{COVERED, COVERED_BY_FILE, Command, ShutterShape};
use viewer_roi_tools::Tool;

fn study(p: &mut Program) -> &mut StudyView {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap()
}

fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "view", |a: &App| view(a).is_some_and(StudyView::settled));
}

fn program(folder: &Path) -> Program {
    let mut p = with_data(
        folder,
        make_test_data::shutter::STUDIES,
        make_test_data::shutter::make,
    );
    app(&mut p).report = None;
    open(&mut p, "Shutters");
    let id = study(&mut p).id;
    app(&mut p).set_layout(id, 2, 3);
    settle(&mut p);
    let shown = study(&mut p).tiles().iter();
    let shown = shown.filter_map(|t| Some(t.content()?.row.description.clone()));
    let names = [
        "Rectangle",
        "Circle",
        "Polygon",
        "All three",
        "Bitmap",
        "Without",
    ];
    assert_eq!(shown.collect::<Vec<_>>(), names);
    p
}

fn toggle(p: &mut Program, tile: usize) {
    study(p).activate(tile);
    // The ROIs know then which image is the active one.
    p.run_steps(2);
    let settings = app(p).settings_mut().viewer.clone();
    let area = egui::UiBuilder::new().max_rect(p.ctx.content_rect());
    let ui = egui::Ui::new(p.ctx.clone(), egui::Id::unique("command"), area);
    let view = study(p);
    view.toggle_shutter(&ui, &settings);
    settle(p);
}

fn printed(p: &mut Program, shown: Option<SavedView>, shutter: bool) -> Collected {
    let library = app(p).library().unwrap().clone();
    let order = Order {
        made: None,
        study: study(p).study,
        what: if shown.is_some() {
            What::Shown
        } else {
            What::AllSeries
        },
        shown,
        every: 1,
        same_part: true,
        shutter,
        smooth: true,
    };
    let source = crate::films::source();
    let done = &mut |_, _| {};
    collect(&library, &source, &order, None, &Default::default(), done).unwrap()
}

/// How many shapes the shutter of each picture has, and whether it is one of the user.
fn on_paper(all: &Collected) -> Vec<Option<(usize, bool)>> {
    let of = |p: &viewer_film::Picture| {
        let covering = p.shutter.as_ref()?;
        Some((covering.shutter.shapes.len(), covering.by_hand))
    };
    all.pictures.iter().map(of).collect()
}

#[test]
fn shutters_are_on_the_screen_and_on_paper() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    assert_eq!(study(&mut p).covered(), [vec![0, 1, 2, 3, 4], vec![]]);
    // The bits of the shutter are no overlay.
    let bitmap = study(&mut p).tiles()[4].content().unwrap();
    let (_, frame) = bitmap.shown().unwrap();
    assert!(frame.overlays.is_empty());
    let shapes = &frame.header.shutter.as_ref().unwrap().shapes;
    assert!(matches!(shapes[..], [ShutterShape::Bitmap(_)]));

    // Each of them says so, and the image without a shutter does not.
    let says = |p: &mut Program| -> Vec<usize> {
        let tiles = study(p).tiles().iter().enumerate();
        let says = |t: &super::Tile| {
            let mut cells = t.content().unwrap().cells().iter();
            cells.any(|c| c.written.iter().any(|(t, _)| t == COVERED_BY_FILE))
        };
        tiles.filter(|(_, t)| says(t)).map(|(i, _)| i).collect()
    };
    assert_eq!(says(&mut p), [0, 1, 2, 3, 4]);

    // Without an ROI there is nothing to cover.
    toggle(&mut p, 5);
    assert_eq!(study(&mut p).covered()[1], [0; 0]);
    let all = p.ctx.content_rect();
    assert!(texts(&p, all).iter().any(|t| t == NONE));

    study(&mut p).rois_mut().set_tool(Some(Tool::Rect));
    settle(&mut p);
    crate::roi::tests::until_described(&mut p);
    let rois = study(&mut p).rois_mut();
    let rect = [[60.0, 40.0], [180.0, 140.0]];
    rois.draw(5, Tool::Rect, &rect, false).unwrap();
    rois.select_on(5, 0);
    p.run_steps(3);
    let area = |p: &mut Program| {
        study(p)
            .rois()
            .labels()
            .iter()
            .flat_map(|l| l.lines.clone())
            .collect::<Vec<_>>()
    };
    let before = area(&mut p);
    assert!(before.iter().any(|l| l.contains("Mean")), "{before:?}");
    toggle(&mut p, 5);
    assert_eq!(study(&mut p).covered(), [vec![0, 1, 2, 3, 4, 5], vec![5]]);
    assert!(texts(&p, all).iter().any(|t| t == COVERED));
    assert_eq!(says(&mut p), [0, 1, 2, 3, 4]);
    // It covers, and the values stay as they are.
    assert_eq!(area(&mut p), before);

    // It stays with the view, and is on paper.
    let saved = study(&mut p).save();
    let text = serde_json::to_string(&saved).unwrap();
    assert_eq!(serde_json::from_str::<SavedView>(&text).unwrap(), saved);
    let one = Some((1, false));
    let three = Some((3, false));
    let shown = printed(&mut p, Some(saved.clone()), true);
    assert_eq!(
        on_paper(&shown),
        [one, one, one, three, one, Some((1, true))]
    );
    // The setting is for those of the files alone.
    let shown = printed(&mut p, Some(saved), false);
    let last = [None, None, None, None, None, Some((1, true))];
    assert_eq!(on_paper(&shown), last);
    let files = printed(&mut p, None, true);
    assert_eq!(on_paper(&files)[12..], [one, one, one, None, None, None]);

    // Off, and on again without the ROI.
    toggle(&mut p, 5);
    assert_eq!(study(&mut p).covered(), [vec![0, 1, 2, 3, 4], vec![]]);
    toggle(&mut p, 0);
    assert_eq!(study(&mut p).covered(), [vec![1, 2, 3, 4], vec![]]);
    assert_eq!(says(&mut p), [1, 2, 3, 4]);
    toggle(&mut p, 5);
    assert_eq!(study(&mut p).covered(), [vec![1, 2, 3, 4, 5], vec![5]]);
}

#[test]
fn small_pictures_in_the_list_are_covered_too() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = study(&mut p).study;
    let library = app(&mut p).library().unwrap().clone();
    let series = library.series(id).unwrap();
    let corner = |name: &str| {
        let row = series.iter().find(|s| s.description == name).unwrap();
        let made = library.series_thumbnail(row.id, &crate::films::thumbnail);
        let picture = made.unwrap().picture;
        // At the right, where the image is light.
        picture.rgba[(picture.width as usize - 1) * 4]
    };
    assert_eq!(corner("Rectangle"), 0);
    assert_eq!(corner("Bitmap"), 0);
    // 16448 of 65535.
    assert_eq!(corner("All three"), 64);
    assert!(corner("Without") > 150);
}

/// The shutter belongs to the pixels of the file: a new one has all values and says what is
/// missing, also when the view was turned, moved and enlarged.
#[test]
fn a_saved_image_has_no_shutter_and_says_so() {
    use dicom_dictionary_std::tags;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    study(&mut p).activate(3);
    settle(&mut p);
    let tile = study(&mut p).active_mut().unwrap();
    tile.apply(Command::Rotate(90.0));
    tile.apply(Command::SetZoom(viewer_engine::Zoom::Scale(2.0)));
    tile.move_to([4.0, 0.0, 0.0]);
    settle(&mut p);
    let before = study(&mut p).active().unwrap().shown().unwrap().1.clone();
    assert!(before.header.shutter.is_some());
    let (_, images) = super::tools_tests::saved(&mut p, false);
    let [(image, file)] = &images[..] else {
        panic!("{}", images.len());
    };
    assert!(image.header.shutter.is_none() && !image.header.shutter_fault);
    for tag in [
        tags::SHUTTER_SHAPE,
        tags::SHUTTER_LEFT_VERTICAL_EDGE,
        tags::CENTER_OF_CIRCULAR_SHUTTER,
        tags::VERTICES_OF_THE_POLYGONAL_SHUTTER,
        tags::SHUTTER_OVERLAY_GROUP,
        tags::SHUTTER_PRESENTATION_VALUE,
        tags::FRAME_DISPLAY_SHUTTER_SEQUENCE,
    ] {
        assert!(file.data_set().get(tag).is_none(), "{tag}");
    }
    let viewer_types::Pixels::Gray(values) = &image.frame.pixels else {
        panic!()
    };
    let viewer_types::Pixels::Gray(wanted) = &before.frame.pixels else {
        panic!()
    };
    assert_eq!(
        [image.frame.width, image.frame.height],
        [before.frame.width, before.frame.height]
    );
    assert!(values[..] == wanted[..]);
    let words = super::tools_tests::text(file, tags::DERIVATION_DESCRIPTION);
    assert!(
        words.contains("The shutter of the original file is not in this one."),
        "{words}"
    );
}
