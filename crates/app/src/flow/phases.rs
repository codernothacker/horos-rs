//! Series in time: one phase, playing, all of them side by side, and linked series.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::tools::{content, series, widths};
use super::viewer::{Act, expect};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::viewer::{Content, StudyView};
use eframe::egui;
use std::collections::BTreeSet;
use viewer_engine::{Command, Zoom};

/// As in `make_test_data`.
const PHASES: usize = 12;
const SLICES: usize = 6;

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            place: 0,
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
    ]);
    steps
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
        let tiles = 0..self.1.len();
        let known = |i| content(stage, app, i).is_ok_and(Content::is_looked_through);
        Ok(tiles.map(known).all(|k| k) && stage.settled(app))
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
