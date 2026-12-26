//! Series in time: one phase, playing, all of them side by side, and linked series. Then images
//! in true size, on a monitor that is said to have pixels of a certain size. Then series that
//! scroll together by number and ratio, other series, key images, status and comments.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::tools::{content, series, widths};
use super::viewer::{Act, expect};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::viewer::{Content, Many, StudyView, SyncBy, ViewId};
use eframe::egui;
use std::collections::BTreeSet;
use viewer_engine::{Command, PartsBy, Zoom};
use viewer_library::StudyStatus;

/// As in `make_test_data`.
const PHASES: usize = 12;
const SLICES: usize = 6;
/// Millimetres of the square of the second study.
const SQUARE: f64 = 100.0;
/// What the monitor is said to have, in millimetres.
const PIXEL: f64 = 0.25;

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            place: 1,
            layout: Some((1, 1)),
            name: "heart-in-time".into(),
        }),
        Box::new(Show("cine", &["Cine"], Some(PHASES))),
        Box::new(Act {
            name: "phase-5-of-slice-3",
            begin: |stage, app, _| {
                with(stage, app, |v, s| {
                    v.apply(Command::GoTo(2));
                    v.show_phase(4, s.loader);
                })
            },
            check: |stage, app| {
                expect("slice and phase", &[place(stage, app, 0)?], &[[2, 4]])?;
                let label = content(stage, app, 0)?.phase_label().unwrap_or_default();
                expect("text", &[label.as_str()], &["Phase 5 of 12: 240 ms"])
            },
        }),
        Box::new(Pixels),
    ];
    steps.extend(widths(false));
    steps.extend([
        Box::new(Play::default()) as Box<dyn Step>,
        Box::new(Act {
            name: "all-phases-side-by-side",
            begin: |stage, app, _| {
                with(stage, app, |v, s| {
                    v.stop_all();
                    v.show_phase(4, s.loader);
                    v.toggle_all_phases(s);
                })
            },
            check: |stage, app| {
                let wanted: Vec<_> = (0..PHASES).map(|p| [2, p]).collect();
                expect("tiles", &places(stage, app)?, &wanted)
            },
        }),
        Box::new(Act {
            name: "they-scroll-together",
            begin: |stage, app, _| {
                with(stage, app, |v, _| {
                    v.apply(Command::Scroll(2));
                    v.apply(Command::SetZoom(Zoom::Scale(1.5)));
                })
            },
            check: |stage, app| {
                let wanted: Vec<_> = (0..PHASES).map(|p| [4, p]).collect();
                expect("tiles", &places(stage, app)?, &wanted)
            },
        }),
        Box::new(Pixels),
    ]);
    steps.extend(widths(false));
    steps.extend([
        Box::new(Act {
            name: "one-phase-again",
            begin: |stage, app, _| with(stage, app, |v, s| v.toggle_all_phases(s)),
            check: |stage, app| {
                let tiles = stage.view(app).map_or(0, |v| v.tiles().len());
                expect("tiles", &[tiles], &[1])?;
                expect("slice and phase", &[place(stage, app, 0)?], &[[4, 4]])
            },
        }) as Box<dyn Step>,
        Box::new(Act {
            name: "two-tiles",
            begin: |stage, app, _| {
                app.settings_mut().viewer.sync_position = true;
                with(stage, app, |v, s| v.set_layout(1, 2, s))
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Show(
            "cine-and-perfusion",
            &["Cine", "Perfusion"],
            Some(PHASES),
        )),
        Box::new(Act {
            name: "linked-phase",
            begin: |stage, app, _| {
                with(stage, app, |v, s| {
                    v.activate(0);
                    v.show_phase(7, s.loader);
                })
            },
            check: |stage, app| expect("tiles", &places(stage, app)?, &[[0, 7], [0, 7]]),
        }),
        Box::new(Act {
            name: "linked-slice-keeps-the-phase",
            begin: |stage, app, _| with(stage, app, |v, _| v.apply(Command::Scroll(3))),
            check: |stage, app| expect("tiles", &places(stage, app)?, &[[3, 7], [3, 7]]),
        }),
        Box::new(Show("phases-of-the-library", &["Named phases"], Some(4))),
        Box::new(Show("no-phases", &["Diffusion"], None)),
        Box::new(CloseStudy { then_all: false }),
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "true-size-study".into(),
        }),
        Box::new(Act {
            name: "monitor-is-measured",
            begin: |stage, app, ctx| {
                with(stage, app, |v, _| v.measure_monitor(ctx))?;
                ctx.request_repaint();
                Ok(())
            },
            check: |stage, app| {
                let open = stage.view(app).is_some_and(StudyView::is_measuring);
                expect("sheet", &[open], &[true])
            },
        }),
        Box::new(Act {
            name: "lengths-by-ruler",
            begin: |stage, app, ctx| {
                let mut typed = false;
                with(stage, app, |v, _| typed = v.type_lengths(PIXEL))?;
                ctx.request_repaint();
                typed.then_some(()).ok_or("no sheet".into())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "calibrated",
            begin: |_, _, ctx| {
                super::send_events(ctx, vec![press(egui::Key::Enter)]);
                Ok(())
            },
            check: |stage, app| {
                let open = stage.view(app).is_some_and(StudyView::is_measuring);
                expect("sheet", &[open], &[false])
            },
        }),
        Box::new(TrueSize("true-size", "Half millimetres")),
        Box::new(TrueSize("true-size-of-larger-pixels", "Millimetres")),
    ]);
    // Another width fits the image, so it is asked again each time.
    for width in widths(false) {
        steps.push(width);
        steps.push(Box::new(TrueSize("true-size-again", "Millimetres")));
    }
    steps.extend([
        Box::new(Refused(
            "size-at-the-detector",
            "At the detector",
            "at the detector",
        )) as Box<dyn Step>,
        Box::new(Refused("no-size", "Without a size", "does not say")),
        Box::new(CloseStudy { then_all: false }),
    ]);
    steps.extend(side_by_side());
    steps
}

/// Series that scroll together without a common place, other series, and what is kept of a study.
fn side_by_side() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            place: 2,
            layout: Some((1, 2)),
            name: "side-by-side".into(),
        }),
        Box::new(Until(
            "by-number",
            |v, app, _| {
                sync_by(app, v, SyncBy::Number);
                app.with_view(v, |v, _| v.apply(Command::GoTo(3)));
            },
            |v| images(v) == [3, 3],
        )),
        Box::new(Until(
            "by-ratio",
            |v, app, _| {
                sync_by(app, v, SyncBy::Ratio);
                app.with_view(v, |v, _| v.apply(Command::GoTo(11)));
            },
            |v| images(v) == [11, 5],
        )),
    ];
    steps.extend(widths(false));
    steps.extend([
        Box::new(Until(
            "next-series-in-all-tiles",
            |v, app, _| app.with_view(v, |v, s| v.show_next_series(true, s)),
            |v| images(v) == [0, 0] && counts(v) == [4, 3],
        )) as Box<dyn Step>,
        Box::new(Until(
            "one-tile",
            |v, app, _| app.set_layout(v, 1, 1),
            |v| counts(v) == [4],
        )),
        // Up from the first image.
        Box::new(Until(
            "the-series-before",
            |_, app, ctx| {
                app.settings_mut().viewer.scrolling.next_series = true;
                super::send_events(ctx, vec![press(egui::Key::ArrowUp)]);
            },
            |v| counts(v) == [6] && images(v) == [5],
        )),
        Box::new(Until(
            "key-image",
            |v, app, _| app.with_view(v, |v, s| v.toggle_key(s)),
            |v| v.key_count() == 1,
        )),
        Box::new(Until(
            "all-key-images-question",
            |v, app, _| app.with_view(v, |v, s| v.mark_many(Many::All, s)),
            StudyView::asks_about_keys,
        )),
        Box::new(Until(
            "all-key-images",
            |v, app, _| app.with_view(v, |v, s| v.answer_about_keys(true, s)),
            |v| v.key_count() == 6 && !v.asks_about_keys(),
        )),
        Box::new(Until(
            "dictated",
            |v, app, _| app.with_view(v, |v, s| v.set_status(StudyStatus::Dictated, s)),
            |v| v.study_status() == Some(StudyStatus::Dictated),
        )),
        Box::new(Until(
            "comments",
            |v, app, _| app.with_view(v, |v, s| v.edit_comments(s)),
            StudyView::edits_comments,
        )),
        Box::new(Until(
            "comments-closed",
            |_, app, ctx| {
                app.settings_mut().viewer.scrolling = Default::default();
                app.settings_mut().viewer.sync_by = SyncBy::default();
                super::send_events(ctx, vec![press(egui::Key::Escape)]);
            },
            |v| !v.edits_comments(),
        )),
    ]);
    steps.extend(arranged());
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps
}

/// Series as one, a part of one, one that is divided, and all images in small.
fn arranged() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(Until(
            "choose-series",
            |v, app, _| app.with_view(v, |v, _| v.ask_to_join()),
            StudyView::asks_to_arrange,
        )),
        Box::new(Until(
            "several-series-as-one",
            |v, app, ctx| {
                super::send_events(ctx, vec![press(egui::Key::Escape)]);
                app.with_view(v, |v, s| {
                    let all: Vec<_> = v.series_rows().iter().map(|r| r.id).collect();
                    v.show_as_one(&all[..2], s);
                });
            },
            |v| counts(v) == [18] && !v.asks_to_arrange(),
        )),
        Box::new(Until(
            "from-the-other-series",
            |v, app, _| app.with_view(v, |v, _| v.apply(Command::GoTo(14))),
            |v| images(v) == [14],
        )),
    ];
    steps.extend(widths(false));
    steps.extend([Box::new(Until(
        "matrix",
        |v, app, _| app.with_view(v, |v, _| v.toggle_matrix()),
        StudyView::shows_matrix,
    )) as Box<dyn Step>]);
    steps.extend(widths(false));
    steps.extend([
        Box::new(Until(
            "parts-by-stack",
            |v, app, _| {
                app.with_view(v, |v, s| {
                    v.toggle_matrix();
                    v.split(PartsBy::Stack, s);
                });
            },
            |v| v.parts_found() == Some(Ok(2)) && !v.shows_matrix(),
        )) as Box<dyn Step>,
        Box::new(Until(
            "parts-side-by-side",
            |v, app, _| app.with_view(v, |v, s| v.open_all_parts(s)),
            |v| counts(v) == [12, 6],
        )),
        Box::new(Until(
            "whole-series-again",
            |v, app, _| app.with_view(v, |v, s| v.show_whole_series(s)),
            |v| counts(v) == [12, 6],
        )),
        Box::new(Until(
            "choose-images",
            |v, app, _| app.with_view(v, |v, _| v.ask_for_part()),
            StudyView::asks_to_arrange,
        )),
        Box::new(Until(
            "part-of-a-series",
            |v, app, ctx| {
                super::send_events(ctx, vec![press(egui::Key::Escape)]);
                app.with_view(v, |v, s| v.show_part([2, 11, 3], s));
            },
            |v| counts(v) == [4, 6] && !v.asks_to_arrange(),
        )),
    ]);
    steps
}

fn sync_by(app: &mut App, view: ViewId, by: SyncBy) {
    let mut settings = app.settings_mut().viewer.clone();
    app.with_view(view, |v, _| v.sync_by(by, &mut settings));
    app.settings_mut().viewer = settings;
}

fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The number of the image that each tile really shows, from 0.
fn images(view: &StudyView) -> Vec<usize> {
    let tiles = view.tiles().iter().filter_map(|t| t.content());
    tiles.filter_map(|c| Some(c.shown()?.0)).collect()
}

fn counts(view: &StudyView) -> Vec<usize> {
    let tiles = view.tiles().iter().filter_map(|t| t.content());
    tiles.map(|c| c.viewport.frame_count()).collect()
}

/// Does something in the study and waits for what comes of it.
struct Until(
    &'static str,
    fn(ViewId, &mut App, &egui::Context),
    fn(&StudyView) -> bool,
);

impl Step for Until {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        (self.1)(stage.view.ok_or("no open study")?, app, ctx);
        ctx.request_repaint();
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app) && stage.view(app).is_some_and(self.2))
    }
}

fn with(
    stage: &Stage,
    app: &mut App,
    work: impl FnOnce(&mut StudyView, crate::tasks::Services),
) -> Result<(), String> {
    let id = stage.view.ok_or("no open study")?;
    app.with_view(id, work);
    Ok(())
}

/// Slice and phase of the image that is really on the screen, by its header, from 0.
fn place(stage: &Stage, app: &App, tile: usize) -> Result<[usize; 2], String> {
    let header = &content(stage, app, tile)?
        .shown()
        .ok_or("no image")?
        .1
        .header;
    let plane = header.geometry.ok_or("no place")?;
    let slice = plane.origin[2] / 8.0 - 1.0;
    let of = &header.acquisition;
    let phase = match of.temporal_position_identifier {
        Some(number) => number as f64 - 1.0,
        None => of.trigger_time_ms.ok_or("no time")? / 60.0,
    };
    Ok([slice, phase].map(|v| v.round() as usize))
}

fn places(stage: &Stage, app: &App) -> Result<Vec<[usize; 2]>, String> {
    let tiles = stage.view(app).map_or(0, |v| v.tiles().len());
    (0..tiles).map(|i| place(stage, app, i)).collect()
}

/// Shows series side by side until it is known whether they have phases.
struct Show(&'static str, &'static [&'static str], Option<usize>);

impl Step for Show {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        for (tile, name) in self.1.iter().enumerate() {
            let id = series(stage, app, name)?;
            with(stage, app, |v, s| v.show_series(tile, id, s))?;
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let mut tiles = 0..self.1.len();
        let known = |i| content(stage, app, i).is_ok_and(Content::is_looked_through);
        Ok(tiles.all(known) && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        for i in 0..self.1.len() {
            let content = content(stage, app, i)?;
            expect("phases", &[content.phase_count()], &[self.2])?;
            let images = if self.2.is_some() { SLICES } else { 2 * SLICES };
            expect("images", &[content.viewport.frame_count()], &[images])?;
        }
        Ok(())
    }
}

/// All phases come on the screen while they play, and the slice stays.
#[derive(Default)]
struct Play {
    seen: BTreeSet<usize>,
}

impl Step for Play {
    fn name(&self) -> String {
        "phases-play".into()
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        with(stage, app, |v, _| v.toggle_phases(ctx, 10.0))
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let [slice, phase] = place(stage, app, 0)?;
        expect("slice", &[slice], &[2])?;
        self.seen.insert(phase);
        if !content(stage, app, 0)?.plays_phases() {
            return Err("it has stopped".into());
        }
        Ok(self.seen.len() == PHASES)
    }
}

/// The square of 10 cm has the right number of pixels on the screen.
struct TrueSize(&'static str, &'static str);

impl Step for TrueSize {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let id = series(stage, app, self.1)?;
        with(stage, app, |v, s| v.show_series(0, id, s))
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) {
            return Ok(false);
        }
        if content(stage, app, 0)?.true_size_text().is_some() {
            return Ok(true);
        }
        with(stage, app, |v, _| v.ask_true_size())?;
        Ok(false)
    }

    fn check(&mut self, _: &mut Stage, _: &mut App, pictures: &[Picture]) -> Result<(), String> {
        let root = pictures.iter().find(|p| p.0 == egui::ViewportId::ROOT);
        let image = &root.ok_or("no picture")?.1;
        // Above the middle, where the letters are. The longest bright run is the square.
        let [width, height] = image.resolution();
        let row = &image.pixels()[(height / 2 - 60) * width..][..width];
        let runs = row.split(|c| c.r() < 200).map(<[_]>::len);
        let wide = runs.max().unwrap_or(0) as f64;
        let wanted = SQUARE / PIXEL;
        if (wide - wanted).abs() > 3.0 {
            return Err(format!("10 cm have {wide} pixels instead of {wanted}"));
        }
        Ok(())
    }
}

/// Images that have no true size keep the one they had.
struct Refused(&'static str, &'static str, &'static str);

impl Step for Refused {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let id = series(stage, app, self.1)?;
        with(stage, app, |v, s| {
            v.show_series(0, id, s);
            v.apply(Command::SetZoom(Zoom::Fit));
            v.ask_true_size();
        })
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let content = content(stage, app, 0)?;
        expect("text", &[content.true_size_text()], &[None])?;
        let why = stage.view(app).and_then(StudyView::no_true_size);
        if !why.is_some_and(|w| w.contains(self.2)) {
            return Err(format!("the reason is {why:?}"));
        }
        let fits = content.viewport.state().zoom == Zoom::Fit;
        expect("fits", &[fits], &[true])
    }
}
