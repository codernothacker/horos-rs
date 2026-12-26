//! The viewer with the mouse: every step sends what a hand does, with the buttons, the wheel and
//! the keys that are held, and looks at what came of it. Data:
//! `examples/make_test_data/viewer.rs`.

use super::base::OpenStudy;
use super::measure::widths;
use super::{Stage, Step};
use crate::app::App;
use crate::timing::Action;
use crate::viewer::{Content, StudyView, Tile};
use eframe::egui::{
    self, Event, Key, Modifiers, MouseWheelUnit, PointerButton as Button, Pos2, Vec2, pos2, vec2,
};
use viewer_engine::ViewTransform;
use viewer_roi::{Point, Shape};

/// What happens in one frame. It begins with the keys that are held.
pub struct Moment(Vec<Event>);

impl Moment {
    pub fn send(self, ctx: &egui::Context) {
        super::send_events(ctx, self.0);
    }
}

/// The way of a hand.
#[derive(Default)]
pub struct Way(Vec<Moment>);

impl Way {
    /// One after the other. Nothing is held any more at the end.
    pub fn moments(mut self) -> std::vec::IntoIter<Moment> {
        self.at(Modifiers::NONE, Vec::new());
        self.0.into_iter()
    }

    fn at(&mut self, keys: Modifiers, mut events: Vec<Event>) {
        events.insert(0, Event::ModifiersChanged(keys));
        self.0.push(Moment(events));
    }

    pub fn press(&mut self, pos: Pos2, button: Button, keys: Modifiers, pressed: bool) {
        let event = Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: keys,
        };
        self.at(keys, vec![Event::PointerMoved(pos), event]);
    }

    pub fn move_to(&mut self, pos: Pos2, keys: Modifiers) {
        self.at(keys, vec![Event::PointerMoved(pos)]);
    }

    pub fn drag(&mut self, from: Pos2, to: Pos2, button: Button, keys: Modifiers) {
        self.move_to(from, keys);
        self.press(from, button, keys, true);
        for part in [0.25, 0.5, 0.75, 1.0] {
            self.move_to(from + (to - from) * part, keys);
        }
        self.press(to, button, keys, false);
    }

    pub fn click(&mut self, at: Pos2, button: Button) {
        self.move_to(at, Modifiers::NONE);
        self.press(at, button, Modifiers::NONE, true);
        self.press(at, button, Modifiers::NONE, false);
    }

    /// In one frame, as slow machines would make two clicks of it.
    pub fn double_click(&mut self, at: Pos2) {
        self.move_to(at, Modifiers::NONE);
        let click = |pressed| Event::PointerButton {
            pos: at,
            button: Button::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let events = [true, false, true, false].map(click);
        self.at(Modifiers::NONE, events.into());
    }

    pub fn wheel(&mut self, at: Pos2, notches: i32, keys: Modifiers) {
        self.move_to(at, keys);
        for _ in 0..notches.abs() {
            let turn = Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, notches.signum() as f32),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: keys,
            };
            self.at(keys, vec![turn]);
        }
    }

    pub fn key(&mut self, key: Key, keys: Modifiers) {
        for pressed in [true, false] {
            let event = Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: keys,
            };
            self.at(keys, vec![event]);
        }
    }
}

type Go = fn(&Stage, &App, &mut Way) -> Result<(), String>;
type Check = fn(&Seen, &Seen) -> Result<(), String>;

/// What the steps look at.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// Of each tile: the image, from 0, centre and width of the window, and the place.
    images: Vec<usize>,
    windows: Vec<[f64; 2]>,
    views: Vec<ViewTransform>,
    alone: bool,
    menu: bool,
    rois: Vec<Shape>,
}

impl Seen {
    fn of(view: &StudyView, ctx: &egui::Context) -> Self {
        let contents = || view.tiles().iter().filter_map(Tile::content);
        let window = |c: &Content| c.viewport.windowing().map(|w| w.window);
        Self {
            images: contents().map(|c| c.viewport.state().frame).collect(),
            windows: contents()
                .filter_map(window)
                .map(|w| [w.center, w.width])
                .collect(),
            views: contents().filter_map(|c| c.viewport.view()).collect(),
            alone: view.is_enlarged(),
            menu: egui::Popup::is_any_open(ctx),
            rois: view
                .rois()
                .on_image(0)
                .iter()
                .map(|r| r.shape.clone())
                .collect(),
        }
    }
}

struct Hand {
    name: &'static str,
    go: Go,
    check: Check,
    way: std::vec::IntoIter<Moment>,
    /// Clicks of the step before are no part of a double click of this one.
    from: f64,
    /// Frames after the last one of the way.
    rest: u32,
    before: Seen,
    after: Seen,
}

fn hand(name: &'static str, go: Go, check: Check) -> Box<dyn Step> {
    Box::new(Hand {
        name,
        go,
        check,
        way: Vec::new().into_iter(),
        from: 0.0,
        rest: 0,
        before: Seen::default(),
        after: Seen::default(),
    })
}

impl Step for Hand {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn counts_inputs(&self) -> bool {
        true
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let view = stage.view(app).ok_or("no open study")?;
        self.before = Seen::of(view, ctx);
        let mut way = Way::default();
        (self.go)(stage, app, &mut way)?;
        self.way = way.moments();
        self.rest = 0;
        self.from = ctx.input(|i| i.time) + APART;
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        ctx.request_repaint();
        if ctx.input(|i| i.time) < self.from {
            return Ok(false);
        }
        if let Some(now) = self.way.next() {
            stage.input();
            now.send(ctx);
            return Ok(false);
        }
        self.rest += 1;
        let ready = self.rest > 3 && stage.settled(app) && app.views_settled();
        if ready {
            let view = stage.view(app).ok_or("no open study")?;
            self.after = Seen::of(view, ctx);
        }
        Ok(ready)
    }

    fn check(&mut self, _: &mut Stage, _: &mut App, _: &[super::Picture]) -> Result<(), String> {
        (self.check)(&self.before, &self.after)
    }
}

/// Where a pixel of the image in the first tile is on the screen.
fn at(stage: &Stage, app: &App, [x, y]: [f64; 2]) -> Result<Pos2, String> {
    let view = stage.view(app).ok_or("no open study")?;
    let at = view.rois().to_screen(0, Point::new(x, y));
    at.ok_or_else(|| "no image in the first tile".into())
}

/// Drags on the first image, between two of its pixels.
fn drag(
    stage: &Stage,
    app: &App,
    way: &mut Way,
    points: [[f64; 2]; 2],
    (button, keys): (Button, Modifiers),
) -> Result<(), String> {
    let [from, to] = points;
    way.drag(at(stage, app, from)?, at(stage, app, to)?, button, keys);
    Ok(())
}

fn want(holds: bool, what: &str, before: &Seen, after: &Seen) -> Result<(), String> {
    match holds {
        true => Ok(()),
        false => Err(format!("{what}: {before:?} became {after:?}")),
    }
}

fn center(v: &ViewTransform) -> Vec2 {
    pos2(v.center[0] as f32, v.center[1] as f32).to_vec2()
}

/// Both images have moved by the same way, and nothing else of the first one has changed. The
/// second one takes its size, too, and with it the exact place.
fn both_moved(a: &Seen, b: &Seen) -> bool {
    let by = |i: usize| center(&b.views[i]) - center(&a.views[i]);
    by(0).length() > 3.0
        && (by(0) - by(1)).length() < 0.5
        && a.windows == b.windows
        && a.images == b.images
        && [0, 1]
            .iter()
            .all(|i| (b.views[*i].zoom - a.views[0].zoom).abs() < 1e-9)
}

fn lengths(seen: &Seen) -> Vec<[Point; 2]> {
    let ends = seen.rois.iter().filter_map(|s| match s {
        Shape::Length { a, b } => Some([*a, *b]),
        _ => None,
    });
    ends.collect()
}

fn painted(seen: &Seen) -> usize {
    let mut all = seen.rois.iter();
    let mask = all.find_map(|s| match s {
        Shape::Brush(mask) => Some(mask.count()),
        _ => None,
    });
    mask.unwrap_or(0)
}

fn near(a: Point, b: [f64; 2]) -> bool {
    // A step of the pointer is less than a pixel of the image here.
    (a.x - b[0]).abs() < 1.0 && (a.y - b[1]).abs() < 1.0
}

/// Longer than a double or triple click, in seconds.
const APART: f64 = 0.8;

const LEFT: (Button, Modifiers) = (Button::Primary, Modifiers::NONE);

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps = viewer_steps();
    steps.extend(roi_steps());
    widths(&mut steps);
    steps
}

/// Without a tool for ROIs.
fn viewer_steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 1,
            layout: Some((1, 2)),
            name: "two-series".into(),
        }),
        hand(
            "wheel",
            |stage, app, way| {
                way.wheel(at(stage, app, [60.0, 60.0])?, -3, Modifiers::NONE);
                Ok(())
            },
            |a, b| {
                let on = |i: usize| b.images[i] == a.images[i] + 3;
                want(on(0) && on(1), "three images on in both", a, b)
            },
        ),
        hand(
            "wheel-back",
            |stage, app, way| {
                way.wheel(at(stage, app, [60.0, 60.0])?, 1, Modifiers::NONE);
                Ok(())
            },
            |a, b| want(b.images[0] + 1 == a.images[0], "one image back", a, b),
        ),
        hand(
            "window",
            |stage, app, way| drag(stage, app, way, [[50.0, 50.0], [80.0, 64.0]], LEFT),
            |a, b| {
                let changed = a.windows[0] != b.windows[0] && b.windows[0] == b.windows[1];
                want(changed && a.views == b.views, "one window for both", a, b)
            },
        ),
        hand(
            "ctrl-moves",
            |stage, app, way| {
                let with = (Button::Primary, Modifiers::COMMAND);
                drag(stage, app, way, [[50.0, 50.0], [70.0, 60.0]], with)
            },
            |a, b| want(both_moved(a, b), "both images moved", a, b),
        ),
        hand(
            "right-button-zooms",
            |stage, app, way| {
                let with = (Button::Secondary, Modifiers::NONE);
                drag(stage, app, way, [[60.0, 80.0], [60.0, 60.0]], with)
            },
            |a, b| {
                let zoom = |s: &Seen, i: usize| s.views[i].zoom;
                let larger = zoom(b, 0) > zoom(a, 0) * 1.05;
                let same = (zoom(b, 0) - zoom(b, 1)).abs() < 1e-6 && !b.menu;
                want(larger && same, "both are larger, without a menu", a, b)
            },
        ),
        hand(
            "double-click",
            |stage, app, way| {
                way.double_click(at(stage, app, [60.0, 60.0])?);
                Ok(())
            },
            |a, b| want(!a.alone && b.alone, "one tile alone", a, b),
        ),
        hand(
            "double-click-again",
            |stage, app, way| {
                way.double_click(at(stage, app, [60.0, 60.0])?);
                Ok(())
            },
            |a, b| want(a.alone && !b.alone, "all tiles again", a, b),
        ),
        hand(
            "menu-on-an-image",
            |stage, app, way| {
                way.click(at(stage, app, [40.0, 40.0])?, Button::Secondary);
                Ok(())
            },
            |a, b| want(b.menu && a.views == b.views, "a menu", a, b),
        ),
        hand(
            "menu-closes",
            |_, _, way| {
                way.key(Key::Escape, Modifiers::NONE);
                Ok(())
            },
            |a, b| want(!b.menu, "no menu", a, b),
        ),
        hand(
            "fit",
            |_, _, way| {
                way.key(Key::F, Modifiers::NONE);
                Ok(())
            },
            |a, b| {
                let whole = b.views[0].zoom < a.views[0].zoom;
                want(whole, "the whole image", a, b)
            },
        ),
    ]
}

/// One tool draws, corrects what is there, and lets the image be moved.
fn roi_steps() -> Vec<Box<dyn Step>> {
    vec![
        hand(
            "length",
            |stage, app, way| {
                way.key(Key::L, Modifiers::NONE);
                drag(stage, app, way, [[30.0, 60.0], [70.0, 60.0]], LEFT)
            },
            |a, b| {
                let all = lengths(b);
                let drawn =
                    matches!(all[..], [[p, q]] if near(p, [30.0, 60.0]) && near(q, [70.0, 60.0]));
                want(drawn, "one length", a, b)
            },
        ),
        hand(
            "its-end-is-moved",
            |stage, app, way| drag(stage, app, way, [[70.0, 60.0], [80.0, 75.0]], LEFT),
            |a, b| {
                let all = lengths(b);
                let moved =
                    matches!(all[..], [[p, q]] if near(p, [30.0, 60.0]) && near(q, [80.0, 75.0]));
                want(moved, "the same length with another end", a, b)
            },
        ),
        hand(
            "shift-draws-another",
            |stage, app, way| {
                let with = (Button::Primary, Modifiers::SHIFT);
                drag(stage, app, way, [[80.0, 75.0], [80.0, 95.0]], with)
            },
            |a, b| {
                let first = lengths(a);
                let all = lengths(b);
                want(
                    all.len() == 2 && all[0] == first[0],
                    "a second length",
                    a,
                    b,
                )
            },
        ),
        hand(
            "ctrl-moves-with-a-tool",
            |stage, app, way| {
                let with = (Button::Primary, Modifiers::COMMAND);
                drag(stage, app, way, [[40.0, 30.0], [48.0, 36.0]], with)
            },
            |a, b| {
                let moved = both_moved(a, b) && a.rois == b.rois;
                want(moved, "both images moved, and no ROI", a, b)
            },
        ),
        hand(
            "alt-windows-with-a-tool",
            |stage, app, way| {
                let with = (Button::Primary, Modifiers::ALT);
                drag(stage, app, way, [[40.0, 30.0], [60.0, 30.0]], with)
            },
            |a, b| {
                let changed = a.windows[0] != b.windows[0] && a.rois == b.rois;
                want(changed && a.views == b.views, "another window", a, b)
            },
        ),
        hand(
            "menu-on-an-roi",
            |stage, app, way| {
                way.click(at(stage, app, [55.0, 67.5])?, Button::Secondary);
                Ok(())
            },
            |a, b| want(b.menu && a.rois == b.rois, "a menu", a, b),
        ),
        hand(
            "brush",
            |stage, app, way| {
                way.key(Key::Escape, Modifiers::NONE);
                way.key(Key::B, Modifiers::NONE);
                drag(stage, app, way, [[30.0, 90.0], [50.0, 90.0]], LEFT)
            },
            |a, b| want(!b.menu && painted(b) > 40, "something painted", a, b),
        ),
        hand(
            "ctrl-erases-on-paint",
            |stage, app, way| {
                let with = (Button::Primary, Modifiers::COMMAND);
                drag(stage, app, way, [[40.0, 90.0], [42.0, 90.0]], with)
            },
            |a, b| {
                let less = painted(b) < painted(a) && painted(b) > 0;
                want(less && a.views == b.views, "less paint", a, b)
            },
        ),
    ]
}
