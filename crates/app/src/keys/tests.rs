use super::*;
use crate::feature::{FeatureTab, Kind, Request};
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::collections::HashSet;

fn chord(text: &str) -> Chord {
    Chord::parse(text).unwrap()
}

fn of_id(id: &str) -> &'static Action {
    action(id).unwrap_or_else(|| panic!("{id}"))
}

fn read(text: &str) -> Settings {
    serde_json::from_str(text).unwrap()
}

#[test]
fn keys_are_written_and_read() {
    for key in Key::ALL {
        for modifiers in [
            Modifiers::NONE,
            Modifiers::COMMAND | Modifiers::SHIFT,
            Modifiers::ALT,
        ] {
            let chord = Chord::new(modifiers, *key);
            assert_eq!(Chord::parse(&chord.saved()), Some(chord), "{key:?}");
            assert_eq!(Chord::parse(&chord.to_string()), Some(chord), "{key:?}");
        }
    }
    assert_eq!(chord("ctrl+shift+e").saved(), "Ctrl+Shift+E");
    assert_eq!(chord("Ctrl++").key, Key::Plus);
    for wrong in ["", "Ctrl+", "Hyper+E", "drag", "Ctrl + Alt + drag"] {
        assert_eq!(Chord::parse(wrong), None, "{wrong}");
    }
}

#[test]
fn every_function_is_there_once_and_no_usual_keys_collide() {
    let mut ids = HashSet::new();
    let usual = Settings::default();
    for a in actions() {
        assert!(ids.insert(a.id), "{}", a.id);
        assert!(GROUPS.contains(&a.group), "{}", a.group);
        for chord in &a.usual {
            let other = usual.taken_by(a, *chord);
            assert_eq!(other.map(|o| o.id), None, "{} {chord}", a.id);
            assert!(a.fixed || refusal(a, *chord).is_none(), "{} {chord}", a.id);
        }
    }
}

#[test]
fn a_key_belongs_to_one_function() {
    let mut s = Settings::default();
    let (invert, fit) = (of_id("invert"), of_id("fit"));
    assert_eq!(s.taken_by(invert, chord("F")).unwrap().id, "fit");
    s.give(invert, chord("F"), Some(chord("I")));
    assert_eq!(s.keys(invert), [chord("F")]);
    assert_eq!(s.keys(fit), []);
    // MPR has its own.
    assert_eq!(s.keys(of_id("mpr.fit")), [chord("F")]);
    // What is changed only is in the file, and comes back.
    let text = serde_json::to_string(&s).unwrap();
    assert_eq!(text, r#"{"fit":[],"invert":["F"]}"#);
    assert_eq!(read(&text), s);
    // The usual key is with the other function, until that one gives it back.
    s.as_usual(fit);
    assert_eq!(s.keys(fit), []);
    s.as_usual(invert);
    s.as_usual(fit);
    assert_eq!(s, Settings::default());
    // A function for all windows meets those of each.
    let png = of_id("png");
    s.give(png, chord("Ctrl+Z"), None);
    for id in ["undo", "mpr.undo", "cpr.undo", "3d.undo"] {
        assert_eq!(s.keys(of_id(id)), [], "{id}");
    }
    s.all_as_usual();
    assert!(!s.any_changed());
    // A fixed one is never taken away.
    s.give(invert, chord("Escape"), None);
    s.give(png, chord("Ctrl+A"), None);
    assert_eq!(s.keys(png), []);
    assert_eq!(s.keys(of_id("back")), [chord("Escape")]);
}

/// `DefaultsOsiriX.m`, "HOTKEYS", in the order of the file. What this program has no function
/// for is left out.
#[test]
fn the_keys_of_horos_come_with_one_button() {
    let wanted = [
        ("0", "window.full"),
        ("1", "window.1"),
        ("9", "window.9"),
        ("v", "flip.vertical"),
        ("h", "flip.horizontal"),
        ("w", "mouse.window"),
        ("m", "mouse.move"),
        ("z", "mouse.zoom"),
        ("i", "mouse.rotate"),
        ("l", "roi.length"),
        ("a", "roi.angle"),
        ("e", "roi.oval"),
        ("t", "roi.text"),
        ("q", "roi.arrow"),
        ("o", "roi.open_polygon"),
        ("c", "roi.closed_polygon"),
        ("d", "roi.pencil"),
        ("p", "roi.point"),
        ("b", "roi.brush"),
        ("r", "roi.repulsor"),
        ("s", "roi.select"),
        (",", "status.none"),
        (".", "status.unread"),
        ("/", "status.reviewed"),
        ("\\", "status.dictated"),
    ];
    let mut s = Settings::default();
    s.give(of_id("invert"), chord("L"), None);
    s.give(of_id("png"), chord("F9"), None);
    s.as_in_horos();
    let map = Keymap::new(&s);
    for (key, id) in wanted {
        let found = map.resolve(Scope::Viewer, Modifiers::NONE, chord(key).key);
        assert_eq!(found.map(|a| a.id), Some(id), "{key}");
    }
    // "~" is this key with Shift.
    let tilde = map.resolve(Scope::Viewer, Modifiers::SHIFT, Key::Backtick);
    assert_eq!(tilde.map(|a| a.id), Some("window.file"));
    // Nothing has lost its key, and none is there twice.
    for a in actions() {
        for chord in s.keys(a) {
            assert_eq!(s.taken_by(a, chord).map(|o| o.id), None, "{} {chord}", a.id);
        }
        assert!(a.usual.is_empty() || !s.keys(a).is_empty(), "{}", a.id);
    }
    // Other windows are as before.
    assert_eq!(s.keys(of_id("png")), [chord("F9")]);
    assert_eq!(s.keys(of_id("mpr.length")), [chord("L")]);
    // As it is in the file.
    assert_eq!(read(&serde_json::to_string(&s).unwrap()), s);
}

#[test]
fn a_file_with_nonsense_gives_the_usual_keys() {
    for text in ["7", "[]", "null", r#""x""#] {
        assert_eq!(read(text), Settings::default(), "{text}");
    }
    let s = read(
        r#"{"invert": 5, "fit": ["Hyper+Q", 3], "png": ["B"], "reset": ["Escape"],
            "search": [], "later": {"a": 1}, "back": ["B"], "smooth": ["Ctrl+B", "Hyper+B"]}"#,
    );
    for id in ["invert", "fit", "reset", "back", "png"] {
        let a = of_id(id);
        assert_eq!(s.keys(a), a.usual, "{id}");
    }
    // Nothing at all is a choice, and a good key among bad ones counts.
    assert_eq!(s.keys(of_id("search")), []);
    assert_eq!(s.keys(of_id("smooth")), [chord("Ctrl+B")]);
    // What a later version has written stays.
    assert!(serde_json::to_string(&s).unwrap().contains("later"));
}

#[test]
fn the_most_exact_keys_win() {
    let find = |s: &Settings, scope, m, key| Keymap::new(s).resolve(scope, m, key).map(|a| a.id);
    let mut s = Settings::default();
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    assert_eq!(find(&s, Scope::Viewer, shift, Key::Z), Some("redo"));
    assert_eq!(
        find(&s, Scope::Viewer, Modifiers::COMMAND, Key::Z),
        Some("undo")
    );
    assert_eq!(find(&s, Scope::Viewer, Modifiers::COMMAND, Key::F), None);
    // As before, shift alone does not matter.
    assert_eq!(
        find(&s, Scope::Viewer, Modifiers::SHIFT, Key::F),
        Some("fit")
    );
    s.give(of_id("actual"), chord("Shift+F"), None);
    assert_eq!(
        find(&s, Scope::Viewer, Modifiers::SHIFT, Key::F),
        Some("actual")
    );
    assert_eq!(
        find(&s, Scope::Viewer, Modifiers::NONE, Key::F),
        Some("fit")
    );
    assert_eq!(find(&s, Scope::List, Modifiers::NONE, Key::F), None);
}

#[test]
fn texts_name_the_keys_of_today() {
    let mut s = Settings::default();
    use_settings(&s);
    drawing(Scope::Viewer, || {
        assert_eq!(told("Invert (I)"), "Invert (I)")
    });
    s.give(of_id("invert"), chord("Shift+N"), Some(chord("I")));
    assert_eq!(for_search(), "Ctrl K");
    s.set(of_id("search"), &[chord("F3")]);
    s.set(of_id("fit"), &[]);
    s.give(of_id("cine"), chord("B"), Some(chord("Space")));
    use_settings(&s);
    drawing(Scope::Viewer, || {
        assert_eq!(told("Invert (I)"), "Invert (Shift+N)");
        assert_eq!(told("Fit (F)"), "Fit");
        assert_eq!(told("Play (space bar)"), "Play (B)");
        assert_eq!(told("Reset (R)"), "Reset (R)");
        assert_eq!(
            told("Rotate (Ctrl + Alt + drag)"),
            "Rotate (Ctrl + Alt + drag)"
        );
    });
    drawing(Scope::Mpr, || assert_eq!(told("Invert (I)"), "Invert (I)"));
    assert_eq!(for_search(), "F3");
    use_settings(&Settings::default());
}

/// Entries of menus are found by their words, so these have to be right.
#[test]
fn functions_of_menus_exist() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    open(&mut p, "EX-0001");
    let all = app(&mut p).functions();
    for (id, menus, name) in FUNCTIONS {
        let found = all
            .iter()
            .any(|f| f.name == name && f.menus.iter().eq(menus.iter()));
        let names: Vec<_> = all.iter().map(|f| (&f.menus, &f.name)).collect();
        assert!(found, "{id}: {name} in {names:?}");
    }
}

#[test]
fn a_new_key_is_pressed_on_the_page_and_works() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    open(&mut p, "EX-0001");
    let inverted = |p: &mut Program| {
        let content = view(app(p)).unwrap().active().unwrap();
        content.viewport.state().invert
    };
    let page = Request::Show(FeatureTab(Kind::Arrange, crate::arrange::KEYS));
    app(&mut p).request(page.clone());
    p.run_steps(4);
    let click = |p: &mut Program, name: &str| {
        p.get_by_label(name).scroll_to_me();
        p.run_steps(4);
        p.get_by_label(name).click();
        p.run_steps(4);
    };
    // Not without Ctrl, as this one works while text is typed.
    click(&mut p, "Add a key for Everywhere, Export to PNG\u{2026}");
    p.key_press(Key::B);
    p.run_steps(3);
    assert!(p.query_by_label_contains("so it needs Ctrl").is_some());
    p.key_press(Key::Escape);
    p.run_steps(3);

    // Ctrl+W closes the page otherwise.
    click(&mut p, "View, Invert: I");
    p.key_press_modifiers(Modifiers::COMMAND, Key::W);
    p.run_steps(3);
    assert!(
        p.query_by_label_contains("is for \u{201c}Close Window\u{201d}")
            .is_some()
    );
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    click(&mut p, "View, Invert: I");
    p.key_press(Key::F);
    p.run_steps(3);
    p.get_by_label("Take It").click();
    p.run_steps(3);
    assert!(p.query_by_label("View, Invert: F").is_some());
    assert!(p.query_by_label("View, Fit: F").is_none());

    until(&mut p, "saved", |a| Feature::settled(&a.features.arrange));
    let id = view(app(&mut p)).unwrap().id;
    let study = app(&mut p).view(id).unwrap().study;
    app(&mut p).open(study, None);
    p.run_steps(4);
    p.key_press(Key::I);
    p.run_steps(3);
    assert!(!inverted(&mut p));
    p.key_press(Key::F);
    p.run_steps(3);
    assert!(inverted(&mut p));
    use_settings(&Settings::default());
    until(&mut p, "file", |a| {
        crate::settings::Settings::load(a.folder())
            .keys
            .any_changed()
    });
}

use crate::feature::Feature;
