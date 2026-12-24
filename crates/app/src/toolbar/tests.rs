use super::*;
use eframe::egui::{Painter, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum What {
    First,
    Pair,
    Last,
    Extra,
    Close,
}

struct Dot;

impl Symbol for Dot {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        painter.circle_filled(center, 6.0, color);
    }
}

const fn item(what: What, key: &'static str, place: Place) -> Entry<What> {
    Entry::Item(Item {
        what,
        key,
        name: key,
        place,
        rank: what as u8,
        active: false,
    })
}

const ENTRIES: [Entry<What>; 6] = [
    item(What::First, "First", Place::Usual),
    item(What::Pair, "Pair", Place::Usual),
    Entry::Space,
    item(What::Last, "Last", Place::Usual),
    item(What::Extra, "Extra", Place::Offered),
    item(What::Close, "Close", Place::Always),
];

fn names(look: &Look) -> (Vec<&'static str>, usize) {
    let (shown, space) = chosen(look, &ENTRIES);
    (shown.iter().map(|i| i.key).collect(), space)
}

fn with(items: &[&str]) -> Look {
    Look {
        items: Some(items.iter().map(|k| (*k).to_owned()).collect()),
        ..Look::default()
    }
}

#[test]
fn the_look_says_what_is_there_and_in_which_order() {
    let usual = names(&Look::default());
    assert_eq!(usual, (vec!["First", "Pair", "Last", "Close"], 2));
    let other = with(&["Extra", "space", "First"]);
    assert_eq!(names(&other), (vec!["Extra", "First", "Close"], 1));
    // What nobody can take away is there once, at the right end. The rest is forgotten.
    let odd = with(&["Close", "First", "gone", "First"]);
    assert_eq!(names(&odd), (vec!["First", "Close"], 1));
    assert_eq!(names(&with(&[])), (vec!["Close"], 0));
}

#[derive(Default)]
struct State {
    look: Look,
    clicked: Vec<What>,
}

fn window(width: f32) -> Harness<'static, State> {
    let mut h = Harness::builder().with_size([width, 500.0]).build_ui_state(
        |ui, s: &mut State| {
            theme::apply(ui.ctx());
            let clicked = &mut s.clicked;
            egui::Panel::top("top").frame(frame(true)).show(ui, |ui| {
                show(ui, "test", &mut s.look, &ENTRIES, |ui, what| match what {
                    What::Pair => {
                        let one = [(1, Dot, true, "One"), (2, Dot, false, "Two")];
                        let hit = group(ui, "A pair of tools", |ui| segments(ui, one));
                        if hit.is_some() {
                            clicked.push(what);
                        }
                    }
                    _ => {
                        let name = format!("{what:?}");
                        if button(ui, &name, Dot, false, &name).clicked() {
                            clicked.push(what);
                        }
                    }
                });
            });
        },
        State::default(),
    );
    h.run_steps(4);
    h
}

#[test]
fn names_are_part_of_the_buttons_and_the_space_takes_the_rest() {
    let mut h = window(700.0);
    let last = h.get_by_label("Last").rect();
    let close = h.get_by_label("Close").rect();
    assert!((close.right() - 684.0).abs() < 1.5, "{close:?}");
    assert!((close.left() - last.right() - 10.0).abs() < 1.5);
    let (one, two) = (h.get_by_label("One").rect(), h.get_by_label("Two").rect());
    assert!((close.top() - 11.0).abs() < 0.1, "{close:?}");
    assert!((one.right() - two.left()).abs() < 0.1 && two.right() + 100.0 < last.left());
    // In the middle of the place that its name needs.
    assert_eq!(one.size(), vec2(CELL, CELL));
    assert!(one.left() > h.get_by_label("First").rect().right() + 10.0);
    // At the name below the icon.
    let name = last.center_bottom() - vec2(0.0, 4.0);
    for pressed in [true, false] {
        h.event(egui::Event::PointerMoved(name));
        h.event(egui::Event::PointerButton {
            pos: name,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        h.run_steps(1);
    }
    h.get_by_label("Two").click();
    h.run_steps(2);
    assert_eq!(h.state().clicked, [What::Last, What::Pair]);
}

#[test]
fn what_does_not_fit_is_in_the_menu() {
    let mut h = window(190.0);
    assert!(h.query_by_label("First").is_none());
    assert!(h.get_by_label("Close").rect().right() <= 190.0);
    h.get_by_label(overflow::MORE).click();
    h.run_steps(4);
    assert!(h.query_by_label("A pair of tools").is_some());
    h.get_by_label("First").click();
    h.run_steps(2);
    assert_eq!(h.state().clicked, [What::First]);
}

#[test]
fn the_sheet_changes_the_toolbar() {
    let mut h = window(700.0);
    h.get_by_label("Close").click_secondary();
    h.run_steps(3);
    assert!(h.query_by_label(customize::TITLE).is_none());
    open_sheet(&h.ctx, "another window");
    h.run_steps(3);
    assert!(h.query_by_label("Done").is_none());
    open_sheet(&h.ctx, "test");
    h.run_steps(3);
    let height = |h: &Harness<State>| {
        let node = h.get_by_role_and_label(egui::accesskit::Role::Button, "Last");
        node.rect().height()
    };
    let before = height(&h);
    h.get_by_label("Pair").click();
    h.run_steps(2);
    let four = with(&["First", "space", "Last"]);
    assert_eq!(h.state().look, four);
    h.get_by_label("Extra").click();
    h.run_steps(2);
    h.get_by_label("Extra: Left").click();
    h.run_steps(2);
    let items = with(&["First", "space", "Extra", "Last"]);
    assert_eq!(h.state().look, items);
    h.get_by_label(customize::ICONS_ONLY).click();
    h.run_steps(2);
    assert!(h.state().look.icons_only);
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert!(h.query_by_label("Done").is_none());
    assert!(h.query_by_label("One").is_none());
    assert!(height(&h) < before);
    // As it is kept in the settings.
    let text = serde_json::to_string(&h.state().look).unwrap();
    assert_eq!(serde_json::from_str::<Look>(&text).unwrap(), h.state().look);
    open_sheet(&h.ctx, "test");
    h.run_steps(3);
    h.get_by_label("Default Set").click();
    h.run_steps(2);
    assert_eq!(h.state().look, Look::default());
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_label("Done").is_none());
}
