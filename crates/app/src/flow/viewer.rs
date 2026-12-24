//! Steps for what the viewer can do beyond the base. Data: `examples/make_test_data/viewer.rs`.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::browser::Narrow;
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::timing::Action;
use crate::viewer::{Content, StudyView, TileRecord};
use eframe::egui;
use std::time::{Duration, Instant};
use viewer_engine::{Clut, Command, color_table};

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 1,
            layout: Some((1, 2)),
            name: "two-series".into(),
        }),
        Box::new(Act {
            name: "scroll-one-of-two",
            begin: |stage, app, _| {
                app.settings_mut().viewer.sync_position = false;
                scroll(stage, app, 0, Command::Scroll(3))
            },
            check: |stage, app| {
                app.settings_mut().viewer.sync_position = true;
                images(stage, app, &[4, 1])
            },
        }),
        Box::new(Act {
            name: "scroll-both",
            begin: |stage, app, _| scroll(stage, app, 1, Command::Scroll(5)),
            check: |stage, app| images(stage, app, &[6, 6]),
        }),
        Box::new(Pixels),
        Box::new(CloseStudy { then_all: false }),
        Box::new(OpenStudy {
            place: 0,
            layout: Some((2, 2)),
            name: "planes".into(),
        }),
        Box::new(Act {
            name: "reference-lines",
            begin: |stage, app, _| {
                app.settings_mut().viewer.reference_ends = true;
                scroll(stage, app, 0, Command::GoTo(7))
            },
            check: |stage, app| {
                app.settings_mut().viewer.reference_ends = false;
                let tiles = tiles(stage, app)?;
                let lines: Vec<_> = tiles.iter().map(|t| t.lines).collect();
                expect("lines", &lines, &[0, 3, 3, 0])?;
                let refused = |t: &TileRecord| t.refused.is_some();
                let refused: Vec<_> = tiles.iter().map(refused).collect();
                expect("refusals", &refused, &[false, true, true, true])
            },
        }),
        Box::new(Loops::default()),
        Box::new(Act {
            name: "six-images-in-a-tile",
            begin: |stage, app, _| {
                scroll(stage, app, 0, Command::GoTo(4))?;
                stage.view_mut(app)?.set_images(2, 3);
                Ok(())
            },
            check: |stage, app| {
                let shown = stage.view(app).ok_or("no open study")?.expected()?;
                let first: Vec<_> = shown.iter().filter(|e| e.tile == 1).collect();
                let numbers: Vec<_> = first.iter().map(|e| e.image).collect();
                expect("images side by side", &numbers, &[5, 6, 7, 8, 9, 10])
            },
        }),
        Box::new(Act {
            name: "one-tile-alone",
            begin: |stage, app, _| {
                stage.view_mut(app)?.set_images(1, 1);
                scroll(stage, app, 1, Command::GoTo(3))?;
                stage.view_mut(app)?.toggle_enlarged();
                Ok(())
            },
            check: |stage, app| {
                images(stage, app, &[0, 4, 0, 0])?;
                stage.view_mut(app)?.toggle_enlarged();
                Ok(())
            },
        }),
        Box::new(Act {
            name: "key-image",
            begin: |stage, app, ctx| {
                scroll(stage, app, 3, Command::GoTo(6))?;
                press(ctx, egui::Key::K);
                Ok(())
            },
            check: |stage, app| {
                let content = stage.view(app).and_then(StudyView::active);
                if !content.is_some_and(Content::is_key) {
                    return Err("the image has no mark".into());
                }
                Ok(())
            },
        }),
        Box::new(Act {
            name: "colours-and-overlay",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                for (tile, name) in [(0, "HotIron"), (1, "Viridis"), (3, "Jet")] {
                    view.activate(tile);
                    view.apply(Command::SetClut(Clut::Named(name.into())));
                }
                // The overlay has to follow all of it.
                view.apply(Command::FlipHorizontal);
                view.apply(Command::Rotate(0.35));
                view.apply(Command::Pan { dx: 30.0, dy: 20.0 });
                Ok(())
            },
            check: |stage, app| {
                let view = stage.view(app).ok_or("no open study")?;
                let content = view.active().ok_or("no open series")?;
                let shows = content.cells().iter().all(|c| c.shows_overlay());
                shows.then_some(()).ok_or("no overlay is shown".into())
            },
        }),
        Box::new(ColorPixels),
        Box::new(Act {
            name: "keys-and-mouse",
            begin: |_, app, ctx| {
                app.settings_mut().viewer.annotations = true;
                press(ctx, egui::Key::F1);
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "list-closed",
            begin: |_, _, ctx| {
                press(ctx, egui::Key::F1);
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        // The tools have to fit.
        Box::new(Narrow(700.0)),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1400.0)),
        // Where the screen has room for it.
        Box::new(Narrow(1920.0)),
        Box::new(CloseStudy { then_all: false }),
    ]
}

/// One thing that is done to the open study.
pub struct Act {
    pub name: &'static str,
    pub begin: fn(&mut Stage, &mut App, &egui::Context) -> Result<(), String>,
    pub check: fn(&mut Stage, &mut App) -> Result<(), String>,
}

impl Step for Act {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        (self.begin)(stage, app, ctx)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        // Also the study that this one is compared with.
        Ok(stage.settled(app) && app.views_settled())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        (self.check)(stage, app)
    }
}

/// Four series play side by side.
#[derive(Default)]
struct Loops {
    started: Option<Instant>,
    /// The last two looks. The image was chosen at the start of a frame, which may be the one
    /// before the last.
    before: [Option<Instant>; 2],
    /// Largest difference from the image that belongs to the time, in images, without what
    /// these two frames explain.
    off: f64,
    rates: Vec<f64>,
}

impl Loops {
    const RATE: f64 = 30.0;
    const LENGTH: Duration = Duration::from_secs(5);
}

impl Step for Loops {
    fn name(&self) -> String {
        "cine-2x2".into()
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let view = stage.view_mut(app)?;
        view.apply_to_all(&Command::GoTo(0));
        view.play_all(ctx, Self::RATE);
        self.started = Some(Instant::now());
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let started = self.started.ok_or("not started")?;
        let elapsed = started.elapsed().as_secs_f64();
        let lag = self.before[0].unwrap_or(started).elapsed().as_secs_f64();
        self.before = [self.before[1], Some(Instant::now())];
        let state = stage.state(app).ok_or("no open series")?;
        let count = stage.images(app) as f64;
        let wanted = (elapsed * Self::RATE) % count;
        let off = (state.frame as f64 - wanted).abs();
        let off = off.min(count - off) - lag * Self::RATE;
        self.off = self.off.max(off);
        self.rates = tiles(stage, app)?.iter().filter_map(|t| t.rate).collect();
        let rates: Vec<_> = self.rates.iter().map(|r| format!("{r:.1}")).collect();
        stage.note = Some(format!(
            "{} images/s wanted, {} shown, at most {:.1} images off the clock",
            Self::RATE,
            rates.join(", "),
            self.off
        ));
        Ok(elapsed >= Self::LENGTH.as_secs_f64())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        stage.view_mut(app)?.stop_all();
        if self.rates.len() != 4 {
            return Err("not all tiles play".into());
        }
        // The rate depends on the computer, the image for a moment does not.
        if self.off > 3.0 {
            return Err(format!("{:.1} images away from the clock", self.off));
        }
        Ok(())
    }
}

/// Colours and overlays on the screen against the reference. A value between two entries of a
/// table may take either of them, because the graphics card calculates with 32 bits and the
/// reference with 64, and entries can be 4 of 255 apart. Everything else is as strict as
/// [`Pixels`].
struct ColorPixels;

impl Step for ColorPixels {
    fn name(&self) -> String {
        "colour-pixels".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        Pixels.begin(stage, app, ctx)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        Pixels.done(stage, app, ctx)
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        pictures: &[Picture],
    ) -> Result<(), String> {
        super::base::only_images(app, false);
        let root = pictures.iter().find(|p| p.0 == egui::ViewportId::ROOT);
        let picture = &root.ok_or("no picture of the main window")?.1;
        let scale = picture.width() as f64 / f64::from(app.width_in_points().max(1.0));
        let border = (5.0 * scale).ceil() as usize;
        let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|c| a[c].abs_diff(b[c]) <= 1);
        let view = stage.view(app).ok_or("no open study")?;
        for area in view.expected()? {
            let content = view.tiles()[area.tile - 1].content();
            let table = match content.map(|c| &c.viewport.state().clut) {
                Some(Clut::Named(name)) => color_table(name),
                _ => None,
            };
            let table: Vec<_> = table.iter().flat_map(|t| t.iter()).collect();
            let table: Vec<_> = table.iter().map(|e| [e[0], e[1], e[2]]).collect();
            let [left, top, width, height] = area.place.map(|v| v as usize);
            let (mut compared, mut neighbours, mut wrong) = (0, 0, 0);
            for y in border..height.saturating_sub(border) {
                for x in border..width.saturating_sub(border) {
                    let shown = picture.pixels()[(top + y) * picture.width() + left + x];
                    let shown = [shown.r(), shown.g(), shown.b()];
                    let wanted = area.pixels[y * width + x].map(|w| (w * 255.0).round() as u8);
                    compared += 1;
                    if near(shown, wanted) {
                        continue;
                    }
                    let pair = |e: &[[u8; 3]]| {
                        [shown, wanted] == [e[0], e[1]] || [wanted, shown] == [e[0], e[1]]
                    };
                    if table.windows(2).any(pair) {
                        neighbours += 1;
                    } else {
                        wrong += 1;
                    }
                }
            }
            let line = format!(
                "tile {}: {compared} pixels, {neighbours} took the next entry, {wrong} differ",
                area.tile
            );
            eprintln!("   {line}");
            if wrong > 0 || neighbours * 1000 > compared {
                return Err(line);
            }
        }
        Ok(())
    }
}

/// As if somebody did, for what needs more than the view.
fn press(ctx: &egui::Context, key: egui::Key) {
    let event = egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    ctx.input_mut(|i| i.events.push(event));
}

fn scroll(stage: &Stage, app: &mut App, tile: usize, command: Command) -> Result<(), String> {
    let view = stage.view_mut(app)?;
    view.activate(tile);
    view.apply(command);
    Ok(())
}

fn tiles(stage: &Stage, app: &App) -> Result<Vec<TileRecord>, String> {
    Ok(stage.view(app).ok_or("no open study")?.record())
}

/// Which images the tiles really show, from 1.
fn images(stage: &Stage, app: &App, wanted: &[usize]) -> Result<(), String> {
    let tiles = tiles(stage, app)?;
    let shown: Vec<_> = tiles.iter().map(|t| t.shown.unwrap_or(0)).collect();
    expect("images", &shown, wanted)
}

pub fn expect<T: PartialEq + std::fmt::Debug>(
    what: &str,
    found: &[T],
    wanted: &[T],
) -> Result<(), String> {
    if found == wanted {
        Ok(())
    } else {
        Err(format!("{what}: {found:?} instead of {wanted:?}"))
    }
}
