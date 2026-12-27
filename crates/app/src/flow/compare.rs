//! Two studies side by side that follow each other. The heights of all images are known, see
//! `examples/make_test_data/compare.rs`.

use super::base::{Dock, OpenStudy, Pixels, TearOff};
use super::tools::Width;
use super::viewer::{Act, expect};
use super::{Stage, Step};
use crate::app::App;
use crate::viewer::{Content, StudyView, ViewId, ViewRequest};
use eframe::egui::Context;
use viewer_engine::{Command, Zoom};
use viewer_library::{SeriesId, StudyId};

/// Position of a place in the study with other coordinates minus that in the first one, in mm.
const OFFSET: f64 = -690.0;

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "now".into(),
        }),
        Box::new(Others("other-studies-in-the-list", |_, _| Ok(()), None)),
        width(1000.0),
        width(2752.0),
        width(1600.0),
        Box::new(Others("other-study-unfolded", unfold, Some(2))),
        width(1000.0),
        width(2752.0),
        width(1600.0),
        Box::new(Act {
            name: "series-of-it-beside",
            begin: |stage, app, _| {
                let view = stage.view.ok_or("no open study")?;
                let (study, series) = sagittal(app)?;
                app.view_request(view, ViewRequest::SeriesBeside(study, series));
                Ok(())
            },
            check: |stage, app| {
                let (study, series) = sagittal(app)?;
                let [now, before] = both(stage, app)?;
                let other = before.active().map(|c| (before.study, c.row.id));
                expect("in its own view", &[other], &[Some((study, series))])?;
                let mixed = now.tiles().iter().any(|t| t.series() == Some(series));
                expect("among the others", &[mixed], &[false])
            },
        }),
        width(1000.0),
        Box::new(Width(None, false, 0)),
        Box::new(Act {
            name: "alone-again",
            begin: |stage, app, _| {
                let earlier = other(stage, app)?;
                app.close_view(earlier);
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "earlier-study-beside",
            begin: |stage, app, _| {
                go(stage, app, 0, Command::GoTo(3))?;
                beside(stage, app, "Same coordinates")?;
                let earlier = other(stage, app)?;
                app.set_layout(earlier, 1, 2);
                Ok(())
            },
            check: |stage, app| {
                says(stage, app, ["Linked by position"; 2])?;
                // It goes there at once.
                heights(stage, app, [15.0, 15.0], 0.001)?;
                // Both are in sight.
                let shown = |v: &StudyView| v.active().is_some_and(|c| c.shown().is_some());
                let both = both(stage, app)?.map(shown);
                expect("shown", &both, &[true, true])
            },
        }),
        Box::new(Act {
            name: "scroll-by-position",
            begin: |stage, app, _| go(stage, app, 0, Command::GoTo(12)),
            check: |stage, app| {
                heights(stage, app, [60.0, 60.0], 0.001)?;
                let tiles = both(stage, app)?[1].record();
                let lines: Vec<_> = tiles.iter().map(|t| t.lines).collect();
                expect("lines", &lines, &[0, 1])
            },
        }),
        Box::new(Act {
            name: "scroll-the-earlier-one",
            begin: |stage, app, _| go(stage, app, 1, Command::GoTo(26)),
            check: |stage, app| heights(stage, app, [75.0, 75.0], 0.001),
        }),
        Box::new(Pixels),
        Box::new(Act {
            name: "other-coordinates",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                let earlier = other(stage, app)?;
                app.close_view(earlier);
                beside(stage, app, "Other coordinates")?;
                go(stage, app, 0, Command::GoTo(9))
            },
            check: |stage, app| {
                // Not by position, although nothing else speaks against it. It begins at the same
                // share of the series: image 19 of 60 beside 10 of 30, 3 mm apart.
                heights(stage, app, [45.0, 54.0 + OFFSET], 0.001)?;
                let text = "Not linked: the series have different or unknown frames of reference";
                says(stage, app, [text; 2])
            },
        }),
        Box::new(Act {
            name: "match-by-hand",
            begin: |stage, app, _| {
                go(stage, app, 1, Command::GoTo(15))?;
                let view = stage.view.ok_or("no open study")?;
                let (pair, views) = app.pair_mut(view).ok_or("no pair")?;
                pair.match_shown(views)
            },
            check: |stage, app| {
                heights(stage, app, [45.0, 45.0 + OFFSET], 0.001)?;
                says(stage, app, MATCHED)
            },
        }),
        Box::new(Act {
            name: "scroll-by-distance",
            begin: |stage, app, _| go(stage, app, 0, Command::GoTo(24)),
            // Slices are 3 mm apart there.
            check: |stage, app| {
                heights(stage, app, [120.0, 120.0 + OFFSET], 1.5)?;
                says(stage, app, MATCHED)
            },
        }),
        Box::new(Act {
            name: "zoom-by-real-size",
            begin: |stage, app, _| {
                app.settings_mut().viewer.pair_zoom = true;
                go(stage, app, 0, Command::GoTo(15))?;
                go(stage, app, 0, Command::SetZoom(Zoom::Scale(4.0)))?;
                go(stage, app, 0, Command::Pan { dx: 60.0, dy: 40.0 })
            },
            check: |stage, app| {
                heights(stage, app, [75.0, 75.0 + OFFSET], 0.001)?;
                let sizes = both(stage, app)?.map(scale);
                let [Some(a), Some(b)] = sizes else {
                    return Err("no image".into());
                };
                if (a - 0.5).abs() > 1e-9 || (a - b).abs() > 1e-9 {
                    return Err(format!("{a} and {b} mm per pixel"));
                }
                Ok(())
            },
        }),
        Box::new(Pixels),
        Box::new(Act {
            name: "the-other-study",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                stage.view = Some(other(stage, app)?);
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(TearOff(1)),
        Box::new(Act {
            name: "scroll-in-the-own-window",
            begin: |stage, app, _| go(stage, app, 1, Command::GoTo(35)),
            check: |stage, app| {
                heights(stage, app, [105.0, 105.0 + OFFSET], 0.001)?;
                says(stage, app, MATCHED)
            },
        }),
        Box::new(Act {
            name: "scroll-in-the-main-window",
            begin: |stage, app, _| go(stage, app, 0, Command::GoTo(3)),
            check: |stage, app| {
                heights(stage, app, [15.0, 15.0 + OFFSET], 1.5)?;
                app.settings_mut().viewer.pair_zoom = false;
                Ok(())
            },
        }),
        Box::new(Dock(1)),
        Box::new(Act {
            name: "without-positions",
            begin: |stage, app, _| {
                replace(stage, app, "Without positions")?;
                go(stage, app, 0, Command::GoTo(20))
            },
            check: |stage, app| {
                let text = "Not linked: the image has no position in patient space";
                says(stage, app, [text; 2])?;
                let images = both(stage, app)?[1].record();
                expect("image", &[images[0].image], &[1])
            },
        }),
        Box::new(Act {
            name: "another-patient-asks",
            begin: |stage, app, _| replace(stage, app, "Sagittal only"),
            check: |stage, app| {
                let both = both(stage, app)?.map(StudyView::pair_status);
                expect("status", &both, &[None, None])
            },
        }),
        Box::new(Act {
            name: "another-patient-linked",
            begin: |stage, app, _| {
                let view = stage.view.ok_or("no open study")?;
                app.pair_mut(view).ok_or("no pair")?.0.accept();
                go(stage, app, 0, Command::GoTo(5))
            },
            check: |stage, app| {
                let text = "Not linked: the planes are not parallel";
                says(stage, app, [text; 2])
            },
        }),
        Box::new(Act {
            name: "one-study-again",
            begin: |stage, app, _| {
                let earlier = other(stage, app)?;
                app.close_view(earlier);
                go(stage, app, 0, Command::GoTo(29))
            },
            check: |stage, app| {
                let view = stage.view.ok_or("no open study")?;
                match app.pair_of(view) {
                    Some(_) => Err("the pair is still there".into()),
                    None => Ok(()),
                }
            },
        }),
    ]
}

fn width(points: f32) -> Box<dyn Step> {
    Box::new(Width(Some(points), false, 0))
}

/// Waits for the list of the other studies, and for the series of one of them.
struct Others(
    &'static str,
    fn(&Stage, &mut App) -> Result<(), String>,
    Option<usize>,
);

impl Step for Others {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &Context) -> Result<(), String> {
        (self.1)(stage, app)
    }

    fn done(&mut self, stage: &mut Stage, app: &mut App, _: &Context) -> Result<bool, String> {
        let others = stage.view(app).and_then(StudyView::others_shown);
        let Some(others) = others.filter(|_| stage.settled(app)) else {
            return Ok(false);
        };
        expect("other studies", &[others.len()], &[5])?;
        Ok(self.2.is_none() || others.iter().any(|o| o.1 == self.2))
    }
}

fn study_called(app: &App, name: &str) -> Result<StudyId, String> {
    let mut rows = (0..app.browser.total().unwrap_or(0)).filter_map(|i| app.browser.row(i));
    let row = rows.find(|r| r.description == name);
    row.map(|r| r.id).ok_or_else(|| "no such study".into())
}

fn unfold(stage: &Stage, app: &mut App) -> Result<(), String> {
    let view = stage.view.ok_or("no open study")?;
    let study = study_called(app, "Same coordinates")?;
    app.with_view(view, |v, services| v.unfold_other(study, services));
    Ok(())
}

/// The study with the same coordinates, and its second series.
fn sagittal(app: &App) -> Result<(StudyId, SeriesId), String> {
    let study = study_called(app, "Same coordinates")?;
    let library = app.library().ok_or("no library")?;
    let series = library.series(study).map_err(|e| e.to_string())?;
    let series = series.get(1).ok_or("no second series")?;
    Ok((study, series.id))
}

const MATCHED: [&str; 2] = [
    "Matched by hand, offset +690.0 mm",
    "Matched by hand, offset -690.0 mm",
];

/// Opens a study of the list beside the one of the steps.
fn beside(stage: &Stage, app: &mut App, name: &str) -> Result<(), String> {
    let view = stage.view.ok_or("no open study")?;
    let study = study_called(app, name)?;
    let earlier = app.open_beside(view, study).ok_or("it did not open")?;
    app.set_layout(earlier, 1, 1);
    Ok(())
}

/// The first study stays, and the other one goes.
fn replace(stage: &mut Stage, app: &mut App, name: &str) -> Result<(), String> {
    let [now, earlier] = views(stage, app)?;
    stage.view = Some(now);
    app.close_view(earlier);
    beside(stage, app, name)
}

fn views(stage: &Stage, app: &App) -> Result<[ViewId; 2], String> {
    let view = stage.view.ok_or("no open study")?;
    Ok(app.pair_of(view).ok_or("no pair")?.views)
}

/// The one that is compared with that of the steps.
fn other(stage: &Stage, app: &App) -> Result<ViewId, String> {
    let view = stage.view.ok_or("no open study")?;
    Ok(app.pair_of(view).ok_or("no pair")?.other(view))
}

fn both<'a>(stage: &Stage, app: &'a App) -> Result<[&'a StudyView; 2], String> {
    match views(stage, app)?.map(|v| app.view(v)) {
        [Some(a), Some(b)] => Ok([a, b]),
        _ => Err("a study is not open".into()),
    }
}

/// In the first tile of the study at this side of the pair, or of the only study.
fn go(stage: &Stage, app: &mut App, side: usize, command: Command) -> Result<(), String> {
    let view = match views(stage, app) {
        Ok(views) => views[side],
        Err(_) => stage.view.ok_or("no open study")?,
    };
    let view = app.view_mut(view).ok_or("no open study")?;
    view.activate(0);
    view.apply(command);
    Ok(())
}

/// Position of the image that is really on the screen, along the body.
fn height(view: &StudyView) -> Option<f64> {
    let content = view.active()?;
    let shown = content.shown()?.0;
    Some(content.geometry().slice(shown)?.plane.origin[2])
}

fn heights(stage: &Stage, app: &App, wanted: [f64; 2], off: f64) -> Result<(), String> {
    let found = both(stage, app)?.map(|v| height(v).unwrap_or(f64::NAN));
    let near = (0..2).all(|i| (found[i] - wanted[i]).abs() <= off);
    let line = format!("at {found:?} mm, {wanted:?} mm wanted, {off} mm allowed");
    println!("   {line}");
    if near { Ok(()) } else { Err(line) }
}

/// Millimetres per screen pixel.
fn scale(view: &StudyView) -> Option<f64> {
    let content: &Content = view.active()?;
    let mm = content.header()?.pixel_spacing?[0];
    Some(mm / content.viewport.view()?.zoom)
}

/// What the bars of both studies say.
fn says(stage: &Stage, app: &App, wanted: [&str; 2]) -> Result<(), String> {
    let found = both(stage, app)?.map(|v| v.pair_status().unwrap_or_default());
    expect("the bars say", &found, &wanted)
}
