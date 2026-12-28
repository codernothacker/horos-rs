//! The interactive tour: every step of every chapter is done as a hand does it, with the mouse,
//! the wheel and keys, and the tour has to notice it by itself. The program is the one for the
//! tour, with the studies that it makes. Data: some files that it must refuse to open.

use super::hand::{Moment, Way};
use super::{Stage, Step};
use crate::app::App;
use crate::feature::Kind;
use crate::guide::{self, At, CHAPTERS};
use crate::viewer::{StudyView, Tile};
use eframe::egui::{
    self, Event, FullOutput, Key, Modifiers, PointerButton as Button, Pos2, Rect, ViewportCommand,
    ViewportId, accesskit, vec2,
};
use std::collections::VecDeque;
use std::time::Duration;
use viewer_mpr::View;
use viewer_roi::Shape;

/// 3D on a software adapter, and the studies have to be made first.
const LIMIT: Duration = Duration::from_secs(150);

type Place = fn(&App, f32) -> Option<Way>;

#[derive(Clone, Copy)]
enum Act {
    /// The button or entry with this name, or with one that begins like that.
    Click(&'static str),
    Double(&'static str),
    /// Waits until it is there.
    See(&'static str),
    /// The same, on the ring.
    Ring,
    Type(&'static str),
    Key(Key, Modifiers),
    /// Alt alone.
    Alt,
    /// Something on an image. It gets pixels in a point.
    On(Place),
}
use Act::{Alt, Click, Double, On, Ring, See, Type};

const NONE: Modifiers = Modifiers::NONE;

/// What is on the screen, as a screen reader hears it.
#[derive(Default)]
struct Names(Vec<(String, Rect, bool)>);

impl egui::Plugin for Names {
    fn debug_name(&self) -> &'static str {
        "names for the flow"
    }

    /// Alt alone counts only in a window that has the focus, which another program may have.
    fn input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        input.focused = true;
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut FullOutput) {
        if ctx.viewport_id() != ViewportId::ROOT {
            return;
        }
        if let Some(update) = &output.platform_output.accesskit_update {
            let of = |(_, node): &(accesskit::NodeId, accesskit::Node)| {
                let b = node.bounds()?;
                let rect = Rect::from_min_max(
                    egui::pos2(b.x0 as f32, b.y0 as f32),
                    egui::pos2(b.x1 as f32, b.y1 as f32),
                );
                let live = node.live() == Some(accesskit::Live::Polite);
                let name = node.label().or_else(|| node.value())?;
                Some((name.to_owned(), rect, live))
            };
            self.0 = update.nodes.iter().filter_map(of).collect();
        }
    }
}

/// The names of the last frame. Asks for them, as nobody else may listen here.
fn names(ctx: &egui::Context) -> Vec<(String, Rect, bool)> {
    ctx.add_plugin(Names::default());
    ctx.enable_accesskit();
    ctx.with_plugin(|n: &mut Names| n.0.clone())
        .unwrap_or_default()
}

fn find(ctx: &egui::Context, name: &str) -> Option<Pos2> {
    let screen = ctx.content_rect();
    let all: Vec<_> = names(ctx)
        .into_iter()
        .filter(|n| !n.2 && screen.contains(n.1.center()) && n.1.is_positive())
        .collect();
    // What was opened last is the last.
    let exact = all.iter().rev().find(|n| n.0 == name);
    let found = exact.or_else(|| all.iter().rev().find(|n| n.0.starts_with(name)));
    found.map(|n| n.1.center())
}

fn click(at: Pos2) -> Way {
    let mut way = Way::default();
    way.click(at, Button::Primary);
    way
}

fn drag(from: Pos2, to: Pos2, button: Button, keys: Modifiers) -> Way {
    let mut way = Way::default();
    way.drag(from, to, button, keys);
    way
}

/// The first image of the study in front, of the one with a tool if there are two, or else what
/// has the ring.
fn middle(app: &App) -> Option<Pos2> {
    let views = app.open_views().into_iter().filter(|v| app.is_in_front(*v));
    let mut views: Vec<_> = views.filter_map(|v| app.view(v)).collect();
    views.sort_by_key(|v| v.rois().tool().is_none());
    let image = views.iter().find_map(|v| v.rois().image_rect(0));
    Some(image.or_else(guide::ring_place)?.center())
}

fn on_image(app: &App, by: [f32; 4], button: Button, keys: Modifiers) -> Option<Way> {
    let at = middle(app)?;
    let (from, to) = (vec2(by[0], by[1]), vec2(by[2], by[3]));
    Some(drag(at + from, at + to, button, keys))
}

fn scroll(app: &App, notches: i32) -> Option<Way> {
    let mut way = Way::default();
    way.wheel(middle(app)? - vec2(60.0, 0.0), notches, NONE);
    Some(way)
}

fn shape_on_screen(app: &App, find: fn(&Shape) -> Option<viewer_roi::Point>) -> Option<Pos2> {
    let mut views = app.open_views().into_iter().filter_map(|v| app.view(v));
    let view = views.find(|v| app.is_in_front(v.id))?;
    let mut rois = view.rois().on_image(0).into_iter();
    let at = rois.find_map(|r| find(&r.shape))?;
    view.rois().to_screen(0, at)
}

/// Where the lines cross in the axial view, and the place of the view, in points.
fn cross(app: &App, scale: f32) -> Option<(Pos2, Rect)> {
    let mpr = &app.features.mpr;
    let scene = mpr.window(mpr.last())?.scene()?;
    let (_, [x, y, w, h]) = *scene.places.iter().find(|p| p.0 == View::Axial)?;
    let [x, y, w, h] = [x, y, w, h].map(|v| v as f32 / scale);
    let place = Rect::from_min_size(egui::pos2(x, y), vec2(w, h));
    let [column, row] = scene.planes.output(View::Axial).crosshair;
    let at = place.min + vec2(column as f32, row as f32) / scale;
    Some((at, place))
}

/// What a hand does in each step, in the order of the chapters.
fn script(chapter: &str) -> Vec<Vec<Act>> {
    const LEFT: Button = Button::Primary;
    match chapter {
        "list" => vec![
            vec![Ring, Click("Import Folder")],
            vec![Click("Close")],
            vec![Ring, Type("prac")],
            vec![Click("Table")],
            vec![Double("Practice")],
        ],
        "view" => vec![
            vec![On(|app, _| scroll(app, -6))],
            vec![On(|app, _| {
                on_image(app, [0.0, 0.0, 80.0, 40.0], LEFT, NONE)
            })],
            vec![Ring, Click("Bone")],
            vec![On(|app, _| {
                on_image(app, [0.0, 0.0, 0.0, -60.0], Button::Secondary, NONE)
            })],
            vec![On(|app, _| {
                on_image(app, [0.0, 0.0, 50.0, 30.0], LEFT, Modifiers::CTRL)
            })],
            vec![Ring, Click("Reset")],
            vec![Ring, Click("Layout 1 x 2")],
            vec![On(|app, _| {
                let mut way = Way::default();
                way.double_click(middle(app)? - vec2(100.0, 40.0));
                Some(way)
            })],
        ],
        "measure" => vec![
            vec![Ring],
            vec![On(|app, _| {
                on_image(app, [-50.0, -20.0, 30.0, 20.0], LEFT, NONE)
            })],
            vec![On(|app, _| {
                let end = shape_on_screen(app, |s| match s {
                    Shape::Length { b, .. } => Some(*b),
                    _ => None,
                })?;
                Some(drag(end, end + vec2(40.0, 30.0), LEFT, NONE))
            })],
            vec![
                Ring,
                On(|app, _| on_image(app, [20.0, -70.0, 70.0, -30.0], LEFT, NONE)),
            ],
            vec![
                On(|app, _| {
                    let edge = shape_on_screen(app, |s| match s {
                        Shape::Oval { center, rx, .. } => {
                            Some(viewer_roi::Point::new(center.x + rx, center.y))
                        }
                        _ => None,
                    })?;
                    Some(click(edge))
                }),
                Act::Key(Key::Delete, NONE),
            ],
            vec![Ring],
        ],
        "mpr" => vec![
            vec![Ring, Click("3D MPR")],
            vec![On(|app, scale| {
                let mut way = Way::default();
                way.wheel(cross(app, scale)?.0 + vec2(30.0, 30.0), -10, NONE);
                Some(way)
            })],
            vec![On(|app, scale| {
                let (at, _) = cross(app, scale)?;
                Some(drag(at, at + vec2(40.0, 30.0), LEFT, NONE))
            })],
            vec![On(|app, scale| {
                let (at, place) = cross(app, scale)?;
                let from = at - vec2((at.x - place.left()) * 0.6, 0.0);
                Some(drag(from, from + vec2(0.0, 40.0), LEFT, NONE))
            })],
            vec![
                Ring,
                Click("Thickness in mm"),
                Type("12"),
                Act::Key(Key::Enter, NONE),
            ],
            vec![Ring],
        ],
        "volume" => vec![
            vec![Ring, Click("3D Volume Rendering")],
            vec![On(|app, _| {
                on_image(app, [0.0, 0.0, 90.0, 20.0], LEFT, NONE)
            })],
            vec![Ring, Click("Left")],
            vec![Ring, Click("Vessels and bone")],
            vec![Ring, Click("MIP")],
        ],
        "compare" => vec![
            vec![Ring],
            vec![On(|app, _| scroll(app, -8))],
            vec![
                Ring,
                On(|app, _| on_image(app, [0.0, 0.0, 40.0, 20.0], LEFT, NONE)),
            ],
        ],
        "keep" => {
            let search = |word| {
                vec![
                    Act::Key(Key::K, Modifiers::COMMAND),
                    Type(word),
                    Act::Key(Key::Enter, NONE),
                ]
            };
            vec![vec![Ring], search("jpeg"), search("print")]
        }
        "horos" => vec![
            vec![Alt],
            vec![Act::Key(Key::K, Modifiers::COMMAND)],
            vec![Click("Keys as in Horos\u{2026}"), Click("Keys as in Horos")],
        ],
        _ => Vec::new(),
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(Begin),
        press("offer", |app| app.guide.offer_now(), &["?Take the tour"]),
        press("not-now", |_| {}, &["Not now"]),
        press("menu-help", |_| {}, &["Alt", "Help", "?Tour: MPR"]),
        press("menu-closed", |_| {}, &["Esc", "Alt"]),
    ];
    for (c, chapter) in CHAPTERS.iter().enumerate() {
        let script = script(chapter.id);
        assert_eq!(script.len(), chapter.steps.len(), "{}", chapter.id);
        if c == 0 {
            let all = |app: &mut App| app.guide.show(None);
            steps.push(press("chapters", all, &["?Study list"]));
            steps.push(press("chapter-chosen", |_| {}, &["Study list"]));
        } else {
            steps.push(press("chapter-ended", |_| {}, &["?Next chapter"]));
            steps.push(press("next-chapter", |_| {}, &["Next chapter"]));
        }
        for (s, acts) in script.into_iter().enumerate() {
            steps.push(Box::new(Look(c, s)));
            if (chapter.id, s) == ("view", 0) {
                steps.push(press("escape", |_| {}, &["Esc", "Go on"]));
                steps.push(press("skip-and-back", |_| {}, &["Skip", "Back"]));
                steps.push(Box::new(Look(c, s)));
            }
            // Where a control can lose its place.
            if matches!(
                (chapter.id, s),
                ("list", 0) | ("view", 2) | ("mpr", 4) | ("volume", 3) | ("compare", 1)
            ) {
                for sized in SIZES {
                    steps.push(Box::new(sized));
                    steps.push(Box::new(Look(c, s)));
                }
            }
            steps.push(Box::new(Do::new(c, s, acts)));
        }
    }
    steps.push(Box::new(Kept));
    steps
}

/// The window at three widths, and at 200 %, where a screen has room for few points.
#[derive(Clone, Copy)]
struct Sized {
    points: [f32; 2],
    zoom: f32,
    asked: bool,
}

const fn sized(points: [f32; 2], zoom: f32) -> Sized {
    Sized {
        points,
        zoom,
        asked: false,
    }
}

const SIZES: [Sized; 4] = [
    // Smaller than life, so that a usual screen has room.
    sized([1600.0, 940.0], 1.0),
    sized([2752.0, 1390.0], 0.67),
    sized([800.0, 450.0], 2.0),
    sized([1000.0, 640.0], 1.0),
];

impl Step for Sized {
    fn resizes(&self) -> bool {
        true
    }

    fn name(&self) -> String {
        match self.zoom {
            2.0 => "scale-200".into(),
            _ => format!("width-{:.0}", self.points[0]),
        }
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        ctx.set_zoom_factor(self.zoom);
        ctx.request_repaint();
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        if (ctx.zoom_factor() - self.zoom).abs() > 1e-3 {
            return Ok(false);
        }
        // The size counts in points of the scale that is already in use, so it comes after that.
        if !std::mem::replace(&mut self.asked, true) {
            let size = ViewportCommand::InnerSize(self.points.into());
            ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
        }
        let width = app.width_in_points();
        stage.note = Some(format!("{width:.0} points wide"));
        Ok((width - self.points[0]).abs() < 60.0 && stage.settled(app))
    }
}

/// The program has started with the list of the chapters, and has made its study.
struct Begin;

impl Step for Begin {
    fn name(&self) -> String {
        "practice".into()
    }

    fn limit(&self) -> Duration {
        LIMIT
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let size = ViewportCommand::InnerSize(vec2(1000.0, 700.0));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
        names(ctx);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(app.browser.total() == Some(1) && app.browser.settled())
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &[super::Picture],
    ) -> Result<(), String> {
        if app.report.is_some() {
            return Err("a report about an import that nobody has asked for".into());
        }
        // The files from the command line are none of the tour.
        app.import(vec!["other-study".into()]);
        if !app
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("Only practice"))
        {
            return Err(format!("other files are not refused: {:?}", app.notice));
        }
        stage.note = app.notice.take();
        Ok(())
    }
}

/// Buttons of the card, one after the other.
struct Press {
    name: &'static str,
    first: fn(&mut App),
    buttons: &'static [&'static str],
    left: VecDeque<&'static str>,
    hand: Hand,
}

fn press(name: &'static str, first: fn(&mut App), buttons: &[&'static str]) -> Box<dyn Step> {
    Box::new(Press {
        name,
        first,
        buttons: buttons.to_vec().leak(),
        left: VecDeque::new(),
        hand: Hand::default(),
    })
}

impl Step for Press {
    fn name(&self) -> String {
        self.name.into()
    }

    fn limit(&self) -> Duration {
        LIMIT
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.first)(app);
        self.left = self.buttons.iter().copied().collect();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        let Some(name) = self.left.front().copied() else {
            return Ok(self.hand.rests(ctx));
        };
        let act = match name {
            "Esc" => Act::Key(Key::Escape, NONE),
            "Alt" => Alt,
            see if see.starts_with('?') => See(&see[1..]),
            name => Click(name),
        };
        if self.hand.does(act, app, ctx) {
            self.left.pop_front();
            if self.name == "escape" && name == "Esc" && !app.guide.is_paused() {
                return Err("Esc has not stopped the tour".into());
            }
        }
        Ok(false)
    }
}

/// Does one thing after the other, with some frames between them.
#[derive(Default)]
struct Hand {
    way: VecDeque<Moment>,
    /// It has begun with the present thing.
    begun: bool,
    /// Frames since the last event.
    rest: u32,
}

impl Hand {
    fn rests(&mut self, ctx: &egui::Context) -> bool {
        self.rest += 1;
        // While it waits for a control, it leaves the computer to others.
        let pause = if self.rest > 30 { 30 } else { 0 };
        ctx.request_repaint_after(Duration::from_millis(pause));
        self.rest > 8
    }

    /// Whether it is done. Waits while the control is not there.
    fn does(&mut self, act: Act, app: &App, ctx: &egui::Context) -> bool {
        names(ctx);
        if let Some(moment) = self.way.pop_front() {
            self.rest = 0;
            moment.send(ctx);
            ctx.request_repaint();
            return false;
        }
        if !self.rests(ctx) {
            return false;
        }
        if std::mem::take(&mut self.begun) {
            return true;
        }
        let key = |key, keys| {
            let mut way = Way::default();
            way.key(key, keys);
            way
        };
        let way = match act {
            Click(name) => find(ctx, name).map(click),
            See(name) => find(ctx, name).map(|_| Way::default()),
            Double(name) => find(ctx, name).map(|at| {
                let mut way = Way::default();
                way.double_click(at);
                way
            }),
            Ring => guide::ring_place().map(|r| click(r.center())),
            Act::Key(k, keys) => Some(key(k, keys)),
            On(place) => place(app, ctx.pixels_per_point()),
            Type(text) => {
                super::send_events(ctx, vec![Event::Text(text.into())]);
                Some(Way::default())
            }
            Alt => {
                let mut way = Way::default();
                way.move_to(Pos2::ZERO, Modifiers::ALT);
                Some(way)
            }
        };
        if let Some(way) = way {
            self.way = way.moments().collect();
            self.begun = true;
            self.rest = 0;
        }
        false
    }
}

/// A picture of the card before anything is done: the control has its ring, and the card lies
/// over nothing.
struct Look(usize, usize);

impl Step for Look {
    fn name(&self) -> String {
        format!("{}-{}", CHAPTERS[self.0].id, self.1 + 1)
    }

    fn limit(&self) -> Duration {
        LIMIT
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        names(ctx);
        let there = app.guide.place() == Some((CHAPTERS[self.0].id, self.1, false));
        let mut views = app.open_views().into_iter();
        let mut settled = app.browser.settled()
            && views.all(|v| !app.is_in_front(v) || app.view(v).is_none_or(StudyView::settled));
        let at = CHAPTERS[self.0].steps[self.1].at;
        for (needs, kind) in [(At::Mpr, Kind::Mpr), (At::Volume, Kind::Volume3d)] {
            settled &= at != needs || app.features.get(kind).settled();
        }
        Ok(there && app.guide.is_waiting() && settled && stage.elapsed().as_secs_f64() > 0.6)
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        _: &mut App,
        _: &[super::Picture],
    ) -> Result<(), String> {
        let step = &CHAPTERS[self.0].steps[self.1];
        let card = guide::card_place().ok_or("there is no card")?;
        let ring = guide::ring_place();
        stage.note = Some(format!("card {card:?}, ring {ring:?}"));
        match ring {
            Some(ring) if ring.intersect(card).is_positive() => {
                Err("the card lies over what it is about".into())
            }
            None if step.target.is_some() => Err("what the step is about has no ring".into()),
            _ => Ok(()),
        }
    }
}

/// Does what the card says, until the tour has noticed it.
struct Do {
    chapter: usize,
    step: usize,
    all: Vec<Act>,
    left: VecDeque<Act>,
    hand: Hand,
}

impl Do {
    fn new(chapter: usize, step: usize, all: Vec<Act>) -> Self {
        Self {
            chapter,
            step,
            all,
            left: VecDeque::new(),
            hand: Hand::default(),
        }
    }
}

impl Step for Do {
    fn name(&self) -> String {
        format!("{}-{}-done", CHAPTERS[self.chapter].id, self.step + 1)
    }

    fn limit(&self) -> Duration {
        LIMIT
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<(), String> {
        self.left = self.all.iter().copied().collect();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        ctx.request_repaint();
        let here = (CHAPTERS[self.chapter].id, self.step);
        if let Some(act) = self.left.front().copied() {
            if self.hand.does(act, app, ctx) {
                self.left.pop_front();
            }
            return Ok(false);
        }
        Ok(app.guide.place() != Some((here.0, here.1, false)))
    }
}

/// At the end: only the two studies are there, and nothing was asked of another computer.
struct Kept;

impl Step for Kept {
    fn name(&self) -> String {
        "end".into()
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        app.request(crate::feature::Request::Show(crate::feature::FeatureTab(
            Kind::Pacs,
            crate::pacs::SETTINGS,
        )));
        let refused = app
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("main program"));
        let library = app.library().ok_or("no library")?;
        let studies = library.studies(&Default::default());
        let count = studies.map_err(|e| e.to_string())?.rows.len();
        let views = app.open_views().into_iter().filter_map(|v| app.view(v));
        let tiles = views.flat_map(|v| v.tiles()).filter_map(Tile::content);
        match (refused, count) {
            (true, 2) => Ok(tiles.count() > 0),
            other => Err(format!("refused and studies: {other:?}")),
        }
    }
}
