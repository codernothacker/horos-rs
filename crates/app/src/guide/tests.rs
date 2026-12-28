use super::chapters::{LIST, MPR, PAGE, VIEWER, VOLUME};
use super::*;
use crate::keys;
use crate::viewer::MouseTool;
use eframe::egui::{Rect, pos2, vec2};
use std::collections::BTreeSet;

fn facts(image: usize, center: f64) -> Facts {
    Facts {
        front: At::Viewer,
        ready: true,
        view: Some(View {
            image,
            window: [center, 400.0],
            zoom: 1.0,
            tiles: 1,
            ..View::default()
        }),
        ..Facts::default()
    }
}

/// With a file of its own, so that nothing of the computer's user is read or written.
fn guide(file: PathBuf) -> Guide {
    Guide {
        practice: Some("studies".into()),
        file: Some(file),
        ..Guide::default()
    }
}

#[test]
fn a_step_is_done_by_doing_it() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("viewer-tour.json");
    let ctx = Context::default();
    let mut g = guide(file.clone());
    let view = chapters::chapter("view");
    g.show(view);
    assert_eq!(g.logic(&Facts::default(), &ctx), [Wish::Go(At::Viewer)]);
    assert!(!g.is_waiting());
    g.logic(&facts(10, 40.0), &ctx);
    assert!(g.is_waiting());
    // Four images are not enough, and a button that is still down is no end.
    g.logic(&facts(14, 40.0), &ctx);
    assert_eq!(g.place(), Some(("view", 0, false)));
    let works = Facts {
        works: true,
        ..facts(3, 40.0)
    };
    g.logic(&works, &ctx);
    assert_eq!(g.place(), Some(("view", 0, false)));
    g.logic(&facts(3, 40.0), &ctx);
    assert_eq!(g.place(), Some(("view", 0, true)));
    // It says so for a moment, and goes on by itself.
    g.done = Instant::now().checked_sub(PRAISE);
    g.logic(&facts(3, 40.0), &ctx);
    assert_eq!(g.place(), Some(("view", 1, false)));

    // Stopped here, it goes on here, also after a new start of the program.
    g.pause();
    assert_eq!(g.place(), None);
    let mut later = guide(file.clone());
    later.progress = Progress::load(&file);
    later.show(view);
    assert_eq!(later.place(), Some(("view", 1, false)));
    later.back();
    assert_eq!(later.place(), Some(("view", 0, false)));
    for _ in 0..CHAPTERS[1].steps.len() {
        later.next();
    }
    assert_eq!(later.stage, Stage::End(1));
    let saved = Progress::load(&file).chapters["view"];
    assert_eq!(
        saved,
        Reached {
            step: 0,
            done: true
        }
    );
}

#[test]
fn it_is_offered_once() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("viewer-tour.json");
    let start = || Guide {
        file: Some(file.clone()),
        progress: Progress::load(&file),
        ..Guide::default()
    };
    let mut first = start();
    first.offer(false);
    assert_eq!(first.stage, Stage::Hidden);
    first.offer(true);
    assert_eq!(first.stage, Stage::Offer);
    let mut second = start();
    second.offer(true);
    assert_eq!(second.stage, Stage::Hidden);
    // Nor after the tour was found in the menu, while the program was still busy.
    assert!(
        Guide::for_practice("studies".into(), "all", true)
            .progress
            .offered
    );
    // Without a file, as in a script, it would come each time.
    let mut script = Guide::for_user(true);
    script.offer(true);
    assert_eq!(script.stage, Stage::Hidden);
}

#[test]
fn a_damaged_or_older_file_does_no_harm() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("viewer-tour.json");
    std::fs::write(&file, "{\"off").unwrap();
    assert_eq!(Progress::load(&file), Progress::default());
    // A chapter that had more steps, and one that is gone.
    let text = r#"{"offered":true,"chapters":{"view":{"step":99},"gone":{"step":1}}}"#;
    std::fs::write(&file, text).unwrap();
    let mut g = guide(file.clone());
    g.progress = Progress::load(&file);
    g.show(chapters::chapter("view"));
    assert_eq!(g.place(), Some(("view", 0, false)));
}

#[test]
fn chapters_are_short_and_whole() {
    let ids: BTreeSet<&str> = CHAPTERS.iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), CHAPTERS.len());
    for chapter in CHAPTERS {
        assert!((2..=4).contains(&chapter.minutes), "{}", chapter.name);
        assert!((3..=8).contains(&chapter.steps.len()), "{}", chapter.name);
        for step in chapter.steps {
            let long = step.text.chars().count();
            assert!(long <= 240, "{}: {long} letters", step.title);
            for id in step.hints.iter().flat_map(|h| h.keys) {
                assert!(keys::action(id).is_some(), "no function {id}");
            }
            let known = [
                LIST,
                PAGE,
                VIEWER,
                MPR,
                VOLUME,
                chapters::KEYS,
                chapters::IMAGES,
            ];
            if let Some(target) = step.target {
                assert!(known.contains(&target.bar), "{target:?}");
            }
        }
    }
}

#[test]
fn keys_and_buttons_are_those_of_the_user() {
    let usual = Buttons {
        left: MouseTool::Window,
        right: MouseTool::Zoom,
    };
    let other = Buttons {
        left: MouseTool::Scroll,
        right: MouseTool::Window,
    };
    let text = |buttons| words::fill("{Window} over it. {Zoom} up.", buttons);
    assert_eq!(
        text(usual),
        "Drag with the left mouse button over it. Drag with the right mouse button up."
    );
    assert_eq!(
        text(other),
        "Drag with the right mouse button over it. Hold Shift and drag up."
    );
    // No card has a name that nobody fills in.
    for step in CHAPTERS.iter().flat_map(|c| c.steps) {
        assert!(!words::fill(step.text, usual).contains(['{', '}']));
    }

    let reset = &CHAPTERS[1].steps[5].hints[0];
    keys::use_settings(&keys::Settings::default());
    assert_eq!(reset.told().as_deref(), Some("Faster: press R."));
    let mut horos = keys::Settings::default();
    horos.as_in_horos();
    keys::use_settings(&horos);
    let now = keys::of("reset");
    assert_eq!(reset.told(), Some(format!("Faster: press {now}.")));
    assert_ne!(now, "R");
    keys::use_settings(&keys::Settings::default());
    // Two tiles have no key at first, so nothing is said about one.
    let none = words::Hint {
        text: "Press {}.",
        keys: &["layout.2"],
    };
    assert_eq!(none.told(), None);
}

#[test]
fn a_control_is_marked_by_its_name() {
    let ctx = Context::default();
    let target = chapters::Target {
        bar: "bar",
        key: "one",
    };
    let run = |target, scroll: f32| {
        marks::begin(target);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.set_clip_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0)));
            let at = |x: f32| Rect::from_min_size(pos2(x, scroll), vec2(20.0, 20.0));
            seen(ui, "bar", "one", at(10.0));
            seen(ui, "bar", "two", at(40.0));
            seen(ui, "other", "one", at(70.0));
        });
        // Nobody draws it.
        output.textures_delta.clear();
        marks::now()
    };
    let found = run(Some(target), 0.0).best().unwrap();
    assert_eq!(found.rect.left(), 10.0);
    assert_eq!(run(None, 0.0).best(), None);
    // What is scrolled away cannot be used.
    assert_eq!(run(Some(target), 200.0).best(), None);
}

/// The first thing that a new user reads has room in every window.
#[test]
fn the_card_is_as_high_as_its_text() {
    let ctx = Context::default();
    ctx.set_fonts(crate::look::fonts());
    ctx.enable_accesskit();
    let buttons = Buttons {
        left: MouseTool::Window,
        right: MouseTool::Zoom,
    };
    let folder = tempfile::tempdir().unwrap();
    let mut g = guide(folder.path().join("viewer-tour.json"));
    for stage in [Stage::Offer, Stage::End(0), Stage::End(4)] {
        for width in [500.0, 700.0, 856.0, 1000.0, 2752.0] {
            g.stage = stage;
            let mut text = None;
            // Panels know their size after the first one.
            for _ in 0..2 {
                let input = eframe::egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 700.0))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    g.card(ui, buttons);
                });
                output.textures_delta.clear();
                let nodes = output.platform_output.accesskit_update.unwrap().nodes;
                let said = nodes.iter().find(|(_, n)| {
                    let name = n.label().or_else(|| n.value());
                    name.is_some_and(|n| n.starts_with("Tour: "))
                });
                text = said.and_then(|(_, n)| n.bounds());
            }
            let (text, card) = (text.unwrap(), card_place().unwrap());
            assert!(
                text.y1 as f32 <= card.bottom() - 9.0,
                "{width}: {text:?} in {card:?}"
            );
        }
    }
}
