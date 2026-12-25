//! Groups, locks, what cannot be selected, and ROIs between slices.

use crate::common::*;
use viewer_roi::{GENERATED, Point, Roi, Shape, Spacing};
use viewer_roi_tools::edit::{self, Slice};
use viewer_roi_tools::*;

fn square(x: f64, y: f64) -> Roi {
    let (a, b) = (pt(x, y), pt(x + 10.0, y + 10.0));
    Roi::new(Shape::Rect { a, b })
}

/// Three squares on an image: at 10, 40 and 70.
fn three() -> (Document, Vec<RoiId>, Editor, ImageInfo) {
    let mut doc = Document::default();
    let ids = doc.load(KEY, [10.0, 40.0, 70.0].map(|x| square(x, 10.0)));
    (
        doc,
        ids,
        Editor::default(),
        image(1, 100, 100, Spacing::PIXELS),
    )
}

fn send(editor: &mut Editor, doc: &mut Document, image: &ImageInfo, event: Event) -> Outcome {
    let scale = [4.0; 2];
    editor.handle(doc, View { image, scale }, event)
}

fn click(e: &mut Editor, doc: &mut Document, image: &ImageInfo, x: f64, shift: bool) {
    let modifiers = Modifiers {
        shift,
        ..Default::default()
    };
    let p = Pointer {
        at: pt(x, 15.0),
        modifiers,
    };
    send(e, doc, image, Event::Down(p));
    send(e, doc, image, Event::Up(p));
}

fn selected(editor: &Editor) -> Vec<RoiId> {
    editor.selection().iter().copied().collect()
}

#[test]
fn a_group_is_selected_moved_and_deleted_as_one() {
    let (mut doc, ids, mut e, image) = three();
    let before = state(&doc);
    assert_eq!(edit::group(&mut doc, &ids[..1]), Err(Refusal::OneAlone));
    edit::group(&mut doc, &ids[..2]).unwrap();
    let (e, doc) = (&mut e, &mut doc);
    click(e, doc, &image, 15.0, false);
    assert_eq!(selected(e), ids[..2]);
    click(e, doc, &image, 75.0, true);
    assert_eq!(selected(e), ids);
    click(e, doc, &image, 45.0, true);
    assert_eq!(selected(e), ids[2..]);

    click(e, doc, &image, 15.0, false);
    let p = |x| Pointer {
        at: pt(x, 15.0),
        modifiers: Modifiers::default(),
    };
    for event in [
        Event::Down(p(45.0)),
        Event::Move(p(50.0)),
        Event::Up(p(50.0)),
    ] {
        send(e, doc, &image, event);
    }
    let left = |doc: &Document, i: usize| match doc.get(ids[i]).unwrap().shape {
        Shape::Rect { a, .. } => a.x,
        _ => panic!(),
    };
    assert_eq!([0, 1, 2].map(|i| left(doc, i)), [15.0, 45.0, 70.0]);
    // A frame around one of them.
    e.select([]);
    let p = |x, y| Pointer {
        at: pt(x, y),
        modifiers: Modifiers::default(),
    };
    send(e, doc, &image, Event::Down(p(5.0, 5.0)));
    send(e, doc, &image, Event::Up(p(30.0, 30.0)));
    assert_eq!(selected(e), ids[..2]);

    // Chosen in the list, only one is selected, but it goes with its group.
    e.select([ids[0]]);
    send(e, doc, &image, Event::Delete);
    let there: Vec<_> = doc.rois(KEY).map(|r| r.0).collect();
    assert_eq!(there, ids[2..]);
    while doc.undo() {}
    assert_eq!(state(doc), before);
}

#[test]
fn groups_join_dissolve_and_are_copied() {
    let (mut doc, ids, _, image) = three();
    let more = doc.load(ImageKey(2), [square(1.0, 1.0), square(30.0, 1.0)]);
    let group = |doc: &Document, id: RoiId| doc.get(id).unwrap().group;
    edit::group(&mut doc, &ids[..2]).unwrap();
    // On another image it is another group, and one ROI alone is none.
    edit::group(&mut doc, &[more[0], more[1], ids[2]]).unwrap();
    assert_eq!(group(&doc, ids[2]), None);
    assert_ne!(group(&doc, more[0]), group(&doc, ids[0]));
    // One more into the group.
    edit::group(&mut doc, &ids[1..]).unwrap();
    assert!(ids.iter().all(|i| group(&doc, *i) == group(&doc, ids[0])));

    let copied = Clipboard::copy(&doc, &image, &ids).unwrap();
    let pasted = copied.paste(&mut doc, &[image], Placement::SamePixels);
    let new: Vec<_> = pasted.placed.iter().map(|p| group(&doc, p.id)).collect();
    assert!(new[0].is_some() && new.iter().all(|g| *g == new[0]));
    assert_ne!(new[0], group(&doc, ids[0]));

    // One of them is enough to dissolve all, also those that cannot be selected.
    edit::set_selectable(&mut doc, &ids[..1], false).unwrap();
    edit::ungroup(&mut doc, &ids[1..2]).unwrap();
    assert!(ids.iter().all(|i| group(&doc, *i).is_none()));
    assert!(group(&doc, more[0]).is_some());
}

#[test]
fn locked_and_not_selectable() {
    let (mut doc, ids, mut e, image) = three();
    edit::set_locked(&mut doc, &ids[..1], true).unwrap();
    assert_eq!(
        edit::translate(&mut doc, &ids, 1.0, 0.0),
        Err(Refusal::Locked)
    );
    edit::set_locked(&mut doc, &ids[..1], false).unwrap();
    edit::translate(&mut doc, &ids, 1.0, 0.0).unwrap();

    edit::group(&mut doc, &ids[..2]).unwrap();
    edit::set_selectable(&mut doc, &ids[1..2], false).unwrap();
    click(&mut e, &mut doc, &image, 45.0, false);
    assert!(selected(&e).is_empty());
    click(&mut e, &mut doc, &image, 15.0, false);
    assert_eq!(selected(&e), ids[..1]);
    edit::set_selectable(&mut doc, &ids, true).unwrap();
    click(&mut e, &mut doc, &image, 45.0, false);
    assert_eq!(selected(&e), ids[..2]);
}

fn named(roi: Roi, name: &str) -> Roi {
    Roi {
        name: name.into(),
        ..roi
    }
}

fn slices(n: u64) -> Vec<Slice> {
    let slice = |i| Slice {
        image: ImageKey(i),
        position: 3.0 * i as f64,
    };
    (0..n).map(slice).collect()
}

const SIZE: [u32; 2] = [200, 200];

#[test]
fn missing_rois_come_and_go() {
    let mut doc = Document::default();
    let first = doc.load(ImageKey(0), [named(square(10.0, 10.0), "a")])[0];
    doc.load(ImageKey(4), [named(square(50.0, 10.0), "a")]);
    doc.load(ImageKey(2), [named(square(0.0, 90.0), "b")]);
    let start = state(&doc);
    let made = edit::generate_missing(&mut doc, &slices(6), "a", SIZE).unwrap();
    assert_eq!(made.added.len(), 3);
    let left = |doc: &Document, image: u64| {
        let mut all = doc.rois(ImageKey(image));
        let (_, roi) = all.find(|(_, r)| r.name == "a").unwrap();
        match roi.shape {
            Shape::Rect { a, .. } => (a.x, roi.comments.clone()),
            _ => panic!(),
        }
    };
    assert_eq!(left(&doc, 1), (20.0, GENERATED.to_owned()));
    assert_eq!(left(&doc, 3), (40.0, GENERATED.to_owned()));

    // The user corrects one. It is his now, the others follow it.
    let on = |doc: &Document, image: u64| {
        let mut all = doc.rois(ImageKey(image)).filter(|(_, r)| r.name == "a");
        all.next().unwrap().0
    };
    let corrected = on(&doc, 2);
    edit::translate(&mut doc, &[corrected], 20.0, 0.0).unwrap();
    assert_eq!(left(&doc, 2), (50.0, String::new()));
    // And one is locked, so it stays.
    let locked = on(&doc, 1);
    edit::set_locked(&mut doc, &[locked], true).unwrap();
    let made = edit::generate_missing(&mut doc, &slices(6), "a", SIZE).unwrap();
    assert_eq!(made.added.len(), 1);
    assert_eq!((left(&doc, 1).0, left(&doc, 3).0), (20.0, 50.0));

    let images: Vec<_> = slices(6).iter().map(|s| s.image).collect();
    let generated = |doc: &Document, name| edit::generated(doc, &images, name).len();
    assert_eq!(
        (generated(&doc, Some("a")), generated(&doc, Some("b"))),
        (1, 0)
    );
    let all = edit::generated(&doc, &images, None);
    edit::remove(&mut doc, &all).unwrap();
    assert_eq!(generated(&doc, None), 0);
    assert!(doc.get(first).is_some() && doc.get(corrected).is_some());
    while doc.undo() {}
    assert_eq!(state(&doc), start);
}

#[test]
fn when_nothing_can_be_generated() {
    let mut doc = Document::default();
    let line = Shape::Length {
        a: Point::new(1.0, 1.0),
        b: Point::new(9.0, 9.0),
    };
    doc.load(
        ImageKey(0),
        [
            named(Roi::new(line.clone()), "l"),
            named(square(1.0, 1.0), "a"),
        ],
    );
    doc.load(ImageKey(2), [named(Roi::new(line), "l")]);
    doc.load(ImageKey(1), [named(square(1.0, 1.0), "a")]);
    let mut make = |name| edit::generate_missing(&mut doc, &slices(3), name, SIZE);
    assert_eq!(make("l"), Err(Refusal::NoArea));
    assert_eq!(make("a"), Err(Refusal::NothingMissing));
    assert_eq!(make("nobody"), Err(Refusal::NoArea));
}
