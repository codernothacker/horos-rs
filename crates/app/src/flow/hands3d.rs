//! 3D and MPR with the mouse and the keys, as somebody at the computer does it: every step sends
//! events to the window and looks at what they did. Data: `examples/make_test_data/space.rs`.

use super::base::OpenStudy;
use super::fly::Size;
use super::volume3d::{FULL_LIMIT, Pick, Steps, scene};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureTab, Kind, Request};
use crate::mpr::Drag;
use crate::volume3d::{Mode, Panel, Scene, Tool};
use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Vec2, vec2};
use std::collections::VecDeque;
use std::time::Duration;
use viewer_mpr::View;
use viewer_render::ViewFrom;
use viewer_types::{Vec3, Window as Levels, dot};

const TAB: u32 = 1;
const BALL_A: Vec3 = [-35.0, -20.0, 36.0];
const BALL_B: Vec3 = [32.0, 25.0, 96.0];

/// What happens in each frame.
type Frames = Vec<Vec<Event>>;

/// Its full picture is waited for everywhere, in a window of 1000 points.
const FULL_PICTURE: &str = "first-look";

/// The processor needs minutes for each full rendering, and what the hand did can be seen in a
/// draft, which says that it is one. A graphics card finishes every picture.
fn is_enough(stage: &Stage, app: &mut App) -> bool {
    let software = app.features.volume3d.gfx.as_ref();
    if !software.is_some_and(|g| g.is_software()) {
        return stage.settled(app);
    }
    stage.answered(app) && scene(app, TAB).is_ok_and(|s| !s.is_picking())
}

/// [`Size`] with the same patience.
struct Wide(Size);

impl Step for Wide {
    fn resizes(&self) -> bool {
        true
    }

    fn name(&self) -> String {
        self.0.name()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        self.0.limit()
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        self.0.begin(stage, app, ctx)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        Ok(self.0.done(stage, app, ctx)? || self.0.is_there(app) && is_enough(stage, app))
    }
}

struct Hand {
    name: &'static str,
    act: fn(&mut Stage, &mut App, &egui::Context) -> Result<Frames, String>,
    check: fn(&mut Stage, &mut App) -> Result<(), String>,
    left: VecDeque<Vec<Event>>,
}

fn hand(
    name: &'static str,
    act: fn(&mut Stage, &mut App, &egui::Context) -> Result<Frames, String>,
    check: fn(&mut Stage, &mut App) -> Result<(), String>,
) -> Box<dyn Step> {
    Box::new(Hand {
        name,
        act,
        check,
        left: VecDeque::new(),
    })
}

impl Step for Hand {
    fn name(&self) -> String {
        self.name.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        self.left = (self.act)(stage, app, ctx)?.into();
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        if let Some(events) = self.left.pop_front() {
            super::send_events(ctx, events);
            return Ok(false);
        }
        let small = scene(app, TAB).is_ok_and(|s| s.small.is_busy());
        let shown = match self.name {
            FULL_PICTURE => stage.settled(app),
            _ => is_enough(stage, app),
        };
        Ok(shown && !small)
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        (self.check)(stage, app)
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn click(at: Pos2) -> Frames {
    vec![
        vec![Event::PointerMoved(at)],
        vec![button(at, true)],
        vec![button(at, false)],
    ]
}

/// Along these points.
fn drag(way: &[Pos2]) -> Frames {
    let (Some(first), Some(last)) = (way.first(), way.last()) else {
        return Vec::new();
    };
    let mut frames = vec![
        vec![Event::PointerMoved(*first)],
        vec![button(*first, true)],
    ];
    frames.extend(way.iter().map(|p| vec![Event::PointerMoved(*p)]));
    frames.push(vec![button(*last, false)]);
    frames
}

fn key(key: Key, modifiers: Modifiers) -> Frames {
    let press = |pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    vec![vec![press(true)], vec![press(false)], Vec::new()]
}

fn wheel(at: Pos2, steps: f32) -> Frames {
    vec![
        vec![Event::PointerMoved(at)],
        vec![Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, steps),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }],
        Vec::new(),
    ]
}

/// Where a point of the patient is in the window.
fn at(scene: &Scene, ctx: &egui::Context, point: Vec3) -> Result<Pos2, String> {
    let pixel = scene.seen().pixel_of(scene.seen_size(), point);
    let pixel = pixel.map_err(|e| e.to_string())?;
    let [x, y] = pixel.ok_or("it is behind the eye")?;
    let [left, top, ..] = scene.place.map(f64::from);
    let scale = ctx.pixels_per_point();
    Ok(Pos2::new((left + x) as f32, (top + y) as f32) / scale)
}

fn middle(scene: &Scene, ctx: &egui::Context) -> Pos2 {
    let [left, top, width, height] = scene.place.map(|n| n as f32);
    Pos2::new(left + width / 2.0, top + height / 2.0) / ctx.pixels_per_point()
}

fn is(right: bool, what: &str) -> Result<(), String> {
    right.then_some(()).ok_or_else(|| what.into())
}

fn window(app: &mut App, name: &str) -> Result<(), String> {
    let found = scene(app, TAB)?.look.window;
    let wanted = Levels {
        center: 300.0,
        width: 900.0,
    };
    is(found == wanted, &format!("{name}: {found:?}"))
}

/// A rectangle around a ball, drawn with the scissor.
fn around(app: &mut App, ctx: &egui::Context, ball: Vec3) -> Result<Frames, String> {
    let scene = scene(app, TAB)?;
    let middle = at(scene, ctx, ball)?;
    let mm = at(scene, ctx, [ball[0] + 16.0, ball[1], ball[2]])?.x - middle.x;
    let corners = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
        [-1.0, -0.9],
    ];
    let way = corners.map(|[x, y]| middle + Vec2::new(x, y) * mm);
    let mut frames = key(Key::S, Modifiers::NONE);
    frames.extend(drag(&way));
    Ok(frames)
}

fn planes(app: &mut App) -> Result<&mut crate::mpr::Scene, String> {
    let window = app.features.mpr.window_mut(1);
    window.and_then(|w| w.scene_mut()).ok_or("no planes".into())
}

/// Opens a tab with the first series of the study.
struct Open(&'static str, Kind, fn(crate::feature::Planes) -> Command);

impl Step for Open {
    fn name(&self) -> String {
        self.0.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let content = stage.view(app).and_then(|v| v.active());
        let planes = content.ok_or("no images")?.planes(None);
        // The study is behind it then, where nothing of it is drawn any more.
        stage.view = None;
        stage.tab = Some(FeatureTab(self.1, TAB));
        app.request(Request::To(self.1, (self.2)(planes)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(app.feature_window(FeatureTab(self.1, TAB)) == Some(false) && stage.settled(app))
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        match self.1 {
            Kind::Volume3d => window(app, "the window of the images"),
            _ => {
                let found = planes(app)?.base.look.window;
                is(found.width == 900.0, &format!("{found:?}"))
            }
        }
    }
}

pub fn steps() -> Steps {
    let size = |wide| -> Box<dyn Step> { Box::new(Wide(Size(wide))) };
    vec![
        size(1000.0),
        Box::new(Pick("EX-4600")),
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "images".into(),
        }),
        hand(
            "window-of-the-images",
            |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.apply(viewer_engine::Command::SetWindowValues(Levels {
                    center: 300.0,
                    width: 900.0,
                }));
                Ok(Vec::new())
            },
            |_, _| Ok(()),
        ),
        Box::new(Open("mip-as-the-images", Kind::Volume3d, |p| {
            Command::OpenVolume(p, false)
        })),
        hand(
            FULL_PICTURE,
            |_, app, _| {
                let s = scene(app, TAB)?;
                s.begin_afresh();
                s.mode = Mode::Volume;
                Ok(Vec::new())
            },
            |_, app| {
                let s = scene(app, TAB)?;
                // That of the images reaches far below the soft tissues.
                is(s.curve.window().center != 300.0, "not the first look")?;
                let cube = s.cube_at.get().ok_or("no cube")?;
                is(cube.top() > 40.0, "the cube is on the name")
            },
        ),
        size(1600.0),
        hand(
            "presets-with-pictures",
            |_, _, ctx| {
                // The button is to the left of the middle of the dock.
                let mut frames = click(ctx.content_rect().center_bottom() + vec2(-216.0, -52.0));
                frames.extend(vec![Vec::new(); 6]);
                Ok(frames)
            },
            |_, app| {
                let panel = scene(app, TAB)?.panel;
                is(panel == Some(Panel::Presets), "the presets are not open")?;
                let there = scene(app, TAB)?.small.shown().iter().flatten().count();
                is(there >= 30, &format!("{there} small pictures"))
            },
        ),
        hand(
            "presets-away",
            |_, _, ctx| {
                // The cross in the corner of the panel.
                let mut frames = click(ctx.content_rect().left_top() + vec2(267.0, 60.0));
                frames.push(Vec::new());
                Ok(frames)
            },
            |_, app| is(scene(app, TAB)?.panel.is_none(), "the panel is still open"),
        ),
        hand(
            "wheel-turns",
            |_, app, ctx| Ok(wheel(middle(scene(app, TAB)?, ctx), 7.0)),
            |_, app| {
                let turned = scene(app, TAB)?.camera().direction[1].acos().to_degrees();
                is((turned - 35.0).abs() < 0.1, &format!("{turned} degrees"))
            },
        ),
        hand(
            "side-of-the-cube",
            |_, app, _| {
                let place = scene(app, TAB)?.cube_at.get().ok_or("no cube")?;
                // The front has turned to the left, and the left side is right of it.
                Ok(click(
                    place.center() + vec2(0.45 * place.width() / 2.0, 0.0),
                ))
            },
            |_, app| {
                let s = scene(app, TAB)?;
                let [wanted, _] = ViewFrom::Left.axes();
                is(
                    dot(s.camera().direction, wanted) > 0.999,
                    "not from the left",
                )
            },
        ),
        // A step of its own: the rectangle of the next one is measured on the picture that is shown.
        hand(
            "front-again",
            |_, app, _| {
                scene(app, TAB)?.look_from(ViewFrom::Anterior);
                Ok(Vec::new())
            },
            |_, app| {
                let [wanted, _] = ViewFrom::Anterior.axes();
                let seen = scene(app, TAB)?.seen().direction;
                is(dot(seen, wanted) > 0.999, "not from the front")
            },
        ),
        hand(
            "scissor-inside",
            |_, app, ctx| {
                let mut frames = around(app, ctx, BALL_A)?;
                frames.extend(key(Key::Delete, Modifiers::NONE));
                Ok(frames)
            },
            |_, app| {
                let s = scene(app, TAB)?;
                is(s.cuts.hides() && s.outline.is_none(), "nothing is hidden")
            },
        ),
        hand(
            "scissor-shows-again",
            |_, app, ctx| {
                let mut frames = around(app, ctx, BALL_A)?;
                frames.extend(key(Key::Tab, Modifiers::NONE));
                Ok(frames)
            },
            |_, app| {
                let s = scene(app, TAB)?;
                is(s.outline.is_none(), "the outline is still there")
            },
        ),
        hand(
            "scissor-outside",
            |_, app, ctx| {
                let mut frames = around(app, ctx, BALL_B)?;
                frames.extend(key(Key::Enter, Modifiers::NONE));
                Ok(frames)
            },
            |_, app| is(scene(app, TAB)?.cuts.hides(), "nothing is hidden"),
        ),
        size(1000.0),
        size(2752.0),
        size(1600.0),
        hand(
            "begun-afresh",
            |_, _, _| Ok(key(Key::R, Modifiers::COMMAND | Modifiers::SHIFT)),
            |_, app| {
                let s = scene(app, TAB)?;
                is(!s.cuts.hides() && s.zoom() == 1.0, "it is not as at first")?;
                s.mode = Mode::Volume;
                s.tool = Tool::Turn;
                Ok(())
            },
        ),
        // A step of its own: a click while the picture changes says so and finds nothing.
        hand(
            "balls-alone",
            |_, app, _| {
                scene(app, TAB)?.curve.set_window(Levels {
                    center: 400.0,
                    width: 20.0,
                });
                Ok(Vec::new())
            },
            |_, _| Ok(()),
        ),
        hand(
            "click-moves-the-images",
            |_, app, ctx| Ok(click(at(scene(app, TAB)?, ctx, BALL_B)?)),
            |stage, app| {
                stage.note = scene(app, TAB)?.marked_text();
                let found = stage.note.as_ref().is_some_and(|n| n.contains(" HU"));
                is(found, &format!("nothing was found: {:?}", stage.note))
            },
        ),
        Box::new(OpenStudy {
            place: 0,
            layout: None,
            name: "images-have-moved".into(),
        }),
        hand(
            "image-of-the-click",
            |_, _, _| Ok(Vec::new()),
            |stage, app| {
                // The image at 96 mm; the first is at 2 mm, and the others follow every 2 mm.
                let found = stage.state(app).ok_or("no images")?.frame;
                is(found == 47, &format!("image {found}"))
            },
        ),
        Box::new(Open("mpr-as-the-images", Kind::Mpr, Command::OpenPlanes)),
        hand(
            "view-turned-in-its-plane",
            |_, app, ctx| {
                let s = planes(app)?;
                s.tool = Drag::Turn;
                let place = s.places.iter().find(|p| p.0 == View::Axial);
                let [left, top, ..] = place.ok_or("no axial view")?.1.map(|n| n as f32);
                let [x, y] = s.planes.get().middle(View::Axial).map(|v| v as f32);
                let middle = Pos2::new(left + x, top + y) / ctx.pixels_per_point();
                let way = |degrees: f32| {
                    let (sin, cos) = degrees.to_radians().sin_cos();
                    middle + vec2(cos, sin) * 110.0
                };
                Ok(drag(&[way(40.0), way(50.0), way(60.0), way(70.0)]))
            },
            |_, app| {
                let s = planes(app)?;
                let turned = s.planes.output(View::Axial).plane.row_dir[1];
                let turned = turned.abs().asin().to_degrees();
                s.tool = Drag::Levels;
                is((turned - 30.0).abs() < 1.0, &format!("{turned} degrees"))
            },
        ),
        hand(
            "space-hides-the-axes",
            |_, _, _| Ok(key(Key::Space, Modifiers::NONE)),
            |_, app| is(planes(app)?.axis == [false; 3], "the axes are there"),
        ),
        size(1000.0),
        size(2752.0),
        size(1600.0),
    ]
}
